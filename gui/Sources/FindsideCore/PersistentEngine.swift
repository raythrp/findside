import Foundation

/// Splits raw stdout bytes into complete lines. The readability handler can be
/// called off the main thread, so the buffer is guarded by a lock.
private final class LinePump {
    private var buffer = Data()
    private let lock = NSLock()
    private let continuation: AsyncStream<String>.Continuation

    init(_ continuation: AsyncStream<String>.Continuation) {
        self.continuation = continuation
    }

    func push(_ data: Data) {
        lock.lock()
        defer { lock.unlock() }

        if data.isEmpty {
            continuation.finish()
            return
        }
        buffer.append(data)
        while let newline = buffer.firstRange(of: Data([10])) {
            let lineData = buffer.subdata(in: buffer.startIndex..<newline.lowerBound)
            buffer.removeSubrange(buffer.startIndex..<newline.upperBound)
            if let line = String(data: lineData, encoding: .utf8), !line.isEmpty {
                continuation.yield(line)
            }
        }
    }
}

/// Persistent `findside-engine serve` client. NDJSON JSON-RPC over stdio. No FFI.
///
/// One process serves search, status, and every folder's indexing run.
/// Requests are correlated by numeric id; indexing progress arrives as
/// event lines with the same id and is delivered through an async stream.
public actor PersistentEngine {
    public let cliURL: URL

    private let process = Process()
    private let inputPipe = Pipe()
    private let outputPipe = Pipe()
    private let errorPipe = Pipe()

    private var nextID = 1

    private var pendingResults: [Int: CheckedContinuation<Data, Error>] = [:]
    private var eventStreams: [Int: AsyncThrowingStream<IndexEvent, Error>.Continuation] = [:]
    private var cancelledIDs: Set<Int> = []
    private var doneEmitted: Set<Int> = []
    private var stopped = false

    public init(cliURL: URL, dbPath: String? = nil, environment: [String: String] = [:]) throws {
        self.cliURL = cliURL
        let (stream, continuation) = AsyncStream.makeStream(of: String.self)
        let pump = LinePump(continuation)

        process.executableURL = cliURL
        process.arguments = dbPath.map { ["--db", $0, "serve"] } ?? ["serve"]
        process.standardInput = inputPipe
        process.standardOutput = outputPipe
        process.standardError = errorPipe

        var env = ProcessInfo.processInfo.environment
        env.merge(environment) { _, new in new }
        process.environment = env

        let readingHandle = outputPipe.fileHandleForReading
        readingHandle.readabilityHandler = { handle in pump.push(handle.availableData) }

        // Drain stderr so a chatty engine can never block on a full pipe,
        // retaining a bounded local diagnostic tail for user-reviewed reports.
        let errorHandle = errorPipe.fileHandleForReading
        errorHandle.readabilityHandler = { handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
                return
            }
            DiagnosticLog.shared.append(String(decoding: data, as: UTF8.self))
        }

        do {
            try process.run()
        } catch {
            DiagnosticLog.shared.appendLine("Could not launch findside-engine: \(error.localizedDescription)")
            throw error
        }

        Task { [weak self] in
            var iterator = stream.makeAsyncIterator()
            while let line = await iterator.next() {
                await self?.route(line: line)
            }
            await self?.handleEOF()
        }
    }

    // MARK: - Search / status / remove

    public func search(
        _ query: String,
        limit: Int,
        prefixLast: Bool = true,
        excludePatterns: [String] = [],
        scanBudgetMultiplier: Int = 1
    ) async throws -> SearchResponse {
        let data = try await request(
            method: "search",
            params: [
                "query": query,
                "limit": limit,
                "prefixLast": prefixLast,
                "excludePatterns": excludePatterns,
                "scanBudgetMultiplier": max(1, scanBudgetMultiplier),
            ]
        )
        return try JSONDecoder().decode(SearchResponse.self, from: data)
    }

    public func status(excludePatterns: [String] = []) async throws -> StatusResponse {
        let data = try await request(
            method: "status",
            params: ["excludePatterns": excludePatterns]
        )
        return try JSONDecoder().decode(StatusResponse.self, from: data)
    }

    public func removeFolder(url: URL) async throws -> RemovedFolderResult {
        let data = try await request(method: "removeFolder", params: ["folder": url.path])
        return try JSONDecoder().decode(RemovedFolderResult.self, from: data)
    }

    /// Fire-and-forget add: the daemon acknowledges immediately and indexes in
    /// the background. Use `indexFolder` for progress.
    public func addFolder(
        url: URL,
        allowNetwork: Bool = false,
        skipProblems: Bool = true,
        excludePatterns: [String] = []
    ) async throws {
        _ = try await request(
            method: "addFolder",
            params: [
                "folder": url.path,
                "allowNetwork": allowNetwork,
                "skipProblems": skipProblems,
                "excludePatterns": excludePatterns,
            ]
        )
    }

    public func cancelIndex(folder: URL) async {
        _ = try? await request(
            method: "cancelIndex",
            params: ["folder": folder.standardizedFileURL.path],
            timeout: 10
        )
    }

    public func ping() async -> Bool {
        (try? await request(method: "ping", timeout: 5)) != nil
    }

    public func shutdown() async {
        _ = try? await request(method: "shutdown", timeout: 5)
    }

    // MARK: - RPC

    public func request(
        method: String,
        params: [String: Any] = [:],
        timeout: TimeInterval = 30
    ) async throws -> Data {
        if stopped {
            throw EngineError("The findside daemon is not running.")
        }

        let id = nextID
        nextID += 1

        return try await withCheckedThrowingContinuation { continuation in
            pendingResults[id] = continuation

            if timeout > 0 {
                Task { [weak self] in
                    try? await Task.sleep(for: .seconds(timeout))
                    await self?.expire(id)
                }
            }

            do {
                try write(id: id, method: method, params: params)
            } catch {
                pendingResults[id] = nil
                continuation.resume(throwing: error)
            }
        }
    }

    private func expire(_ id: Int) {
        guard let continuation = pendingResults.removeValue(forKey: id) else { return }
        continuation.resume(throwing: EngineError("The findside daemon did not respond in time."))
    }

    private func write(id: Int, method: String, params: [String: Any]) throws {
        let request: [String: Any] = ["id": id, "method": method, "params": params]
        var out = try JSONSerialization.data(withJSONObject: request)
        out.append(10)
        try inputPipe.fileHandleForWriting.write(contentsOf: out)
    }

    // MARK: - Index streaming

    public func indexFolder(
        folder: URL,
        allowNetwork: Bool = false,
        skipProblems: Bool = false,
        force: Bool = false,
        excludePatterns: [String] = [],
        retry: ProblemRetry? = nil
    ) -> AsyncThrowingStream<IndexEvent, Error> {
        // Allocate before returning so cancellation can target this request
        // even if it happens before the stream starts.
        let id = nextID
        nextID += 1
        let standardized = folder.standardizedFileURL

        return AsyncThrowingStream { continuation in
            // Only a cancelled stream (pause/remove/app teardown) stops the
            // daemon. Normal completion must not cancel a later resume.
            continuation.onTermination = { [weak self] termination in
                guard case .cancelled = termination, let self else { return }
                Task {
                    await self.cancelIndexStream(id: id, folder: standardized)
                }
            }

            Task {
                await self.beginIndexFolder(
                    id: id,
                    folder: standardized,
                    allowNetwork: allowNetwork,
                    skipProblems: skipProblems,
                    force: force,
                    excludePatterns: excludePatterns,
                    retry: retry,
                    continuation: continuation
                )
            }
        }
    }

    private func beginIndexFolder(
        id: Int,
        folder: URL,
        allowNetwork: Bool,
        skipProblems: Bool,
        force: Bool,
        excludePatterns: [String],
        retry: ProblemRetry?,
        continuation: AsyncThrowingStream<IndexEvent, Error>.Continuation
    ) async {
        guard !stopped else {
            continuation.finish(throwing: EngineError("The findside daemon is not running."))
            return
        }

        // A cancelled stream can reach us before this request is registered.
        if cancelledIDs.remove(id) != nil {
            continuation.finish()
            return
        }

        eventStreams[id] = continuation
        let params: [String: Any] = [
            "folder": folder.path,
            "allowNetwork": allowNetwork,
            "skipProblems": skipProblems,
            "force": force,
            "excludePatterns": excludePatterns,
            "retryProblems": retry?.rawValue ?? "none",
        ]
        do {
            try write(id: id, method: "indexFolder", params: params)
        } catch {
            eventStreams[id] = nil
            continuation.finish(throwing: error)
        }
    }

    private func cancelIndexStream(id: Int, folder: URL) async {
        if eventStreams.removeValue(forKey: id) == nil {
            cancelledIDs.insert(id)
        }
        _ = try? await request(
            method: "cancelIndex",
            params: ["id": id, "folder": folder.path],
            timeout: 10
        )
    }

    // MARK: - Routing

    private func route(line: String) {
        guard let data = line.data(using: .utf8),
            let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
            let id = object["id"] as? Int
        else { return }

        if let kind = object["event"] as? String, let continuation = eventStreams[id] {
            var eventObject = (object["data"] as? [String: Any]) ?? [:]
            eventObject["event"] = kind
            if kind == "done" { doneEmitted.insert(id) }
            if let eventData = try? JSONSerialization.data(withJSONObject: eventObject),
                let event = try? JSONDecoder().decode(IndexEvent.self, from: eventData)
            {
                continuation.yield(event)
            }
            return
        }

        if let error = object["error"] as? String {
            if let pending = pendingResults.removeValue(forKey: id) {
                pending.resume(throwing: EngineError(error))
            }
            if let events = eventStreams.removeValue(forKey: id) {
                doneEmitted.remove(id)
                events.finish(throwing: EngineError(error))
            }
            return
        }

        guard let result = object["result"] else { return }

        if let events = eventStreams.removeValue(forKey: id) {
            // Older daemons only sent the summary as `result`. Synthesize the
            // matching `done` event so the GUI always receives its summary.
            if !doneEmitted.contains(id),
                let summary = result as? [String: Any], summary["indexed"] != nil
            {
                var eventObject = summary
                eventObject["event"] = "done"
                if let eventData = try? JSONSerialization.data(withJSONObject: eventObject),
                    let event = try? JSONDecoder().decode(IndexEvent.self, from: eventData)
                {
                    events.yield(event)
                }
            }
            doneEmitted.remove(id)
            events.finish()
        }

        if let pending = pendingResults.removeValue(forKey: id) {
            let resultData: Data
            if JSONSerialization.isValidJSONObject(result) {
                resultData = (try? JSONSerialization.data(withJSONObject: result)) ?? Data("null".utf8)
            } else {
                resultData = (try? JSONSerialization.data(
                    withJSONObject: result,
                    options: .fragmentsAllowed
                )) ?? Data("null".utf8)
            }
            pending.resume(returning: resultData)
        }
    }

    /// The child exited or closed stdout. Fail every waiter rather than leaving
    /// continuations suspended forever.
    private func handleEOF() {
        guard !stopped else { return }
        stopped = true

        let pending = pendingResults
        pendingResults.removeAll()
        for (_, continuation) in pending {
            continuation.resume(throwing: EngineError("The findside daemon stopped unexpectedly."))
        }

        let streams = eventStreams
        eventStreams.removeAll()
        cancelledIDs.removeAll()
        doneEmitted.removeAll()
        for (_, continuation) in streams {
            continuation.finish(throwing: EngineError("The findside daemon stopped unexpectedly."))
        }
    }

    public func terminate() {
        stopped = true
        process.terminate()
    }

    deinit {
        process.terminate()
    }
}
