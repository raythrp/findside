import Foundation

public struct EngineError: LocalizedError, Sendable {
    public let message: String

    public init(_ message: String) {
        self.message = message
    }

    public var errorDescription: String? { message }
}

public struct Engine: Sendable {
    public let cliURL: URL

    public init(cliURL: URL? = nil) throws {
        if let cliURL {
            self.cliURL = cliURL
        } else if let located = Engine.locateCLI() {
            self.cliURL = located
        } else {
            throw EngineError(
                "Could not find the findside engine. Build the bundle with `make bundle`, "
                    + "or set FINDSIDE_CLI to the binary path."
            )
        }
    }

    public static func locateCLI() -> URL? {
        let environment = ProcessInfo.processInfo.environment
        if let explicit = environment["FINDSIDE_CLI"] {
            let url = URL(fileURLWithPath: explicit)
            if FileManager.default.isExecutableFile(atPath: url.path) {
                return url
            }
        }

        let bundled = Bundle.main.bundleURL
            .appendingPathComponent("Contents/MacOS/findside-engine")
        if FileManager.default.isExecutableFile(atPath: bundled.path) {
            return bundled
        }

        // Bundles built before the rename (and `swift run` development).
        let bundledCLI = Bundle.main.bundleURL
            .appendingPathComponent("Contents/MacOS/findside")
        if FileManager.default.isExecutableFile(atPath: bundledCLI.path) {
            return bundledCLI
        }

        // `swift run` from the repository root is useful during development.
        let current = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
        for profile in ["debug", "release"] {
            let candidate = current
                .appendingPathComponent("target")
                .appendingPathComponent(profile)
                .appendingPathComponent("findside")
            if FileManager.default.isExecutableFile(atPath: candidate.path) {
                return candidate
            }
        }
        return nil
    }

    public func search(
        _ query: String,
        limit: Int,
        excludePatterns: [String] = []
    ) async throws -> SearchResponse {
        var arguments = ["search", query, "--limit", String(limit), "--prefix-last", "--json"]
        arguments += excludeArguments(excludePatterns)
        let result = try await run(arguments)
        try ensureSuccess(result)
        guard !result.stdout.isEmpty else {
            throw EngineError("The engine returned no search results.")
        }
        do {
            return try JSONDecoder().decode(SearchResponse.self, from: result.stdout)
        } catch {
            throw EngineError("Could not read search results: \(error.localizedDescription)")
        }
    }

    public func status(excludePatterns: [String] = []) async throws -> StatusResponse {
        var arguments = ["status", "--json", "--problems", "--limit", "500"]
        arguments += excludeArguments(excludePatterns)
        let result = try await run(arguments)
        try ensureSuccess(result)
        guard !result.stdout.isEmpty else {
            throw EngineError("The engine returned no index status.")
        }
        do {
            return try JSONDecoder().decode(StatusResponse.self, from: result.stdout)
        } catch {
            throw EngineError("Could not read index status: \(error.localizedDescription)")
        }
    }

    /// Reset app + delete all local index data. Requires explicit confirmation.
    public func resetApp() async throws {
        let result = try await run(["reset", "--yes"])
        try ensureSuccess(result)
    }

    /// Pre-scan selected folders for an onboarding time estimate.
    public func estimateOnboarding(
        urls: [URL],
        excludePatterns: [String] = []
    ) async throws -> OnboardingEstimate {
        guard !urls.isEmpty else { throw EngineError("No folders selected.") }
        var arguments = ["estimate", "--json"]
        for url in urls { arguments += ["--folder", url.path] }
        arguments += excludeArguments(excludePatterns)
        let result = try await run(arguments)
        try ensureSuccess(result)
        return try JSONDecoder().decode(OnboardingEstimate.self, from: result.stdout)
    }

    /// Permanently remove a folder from the local index and free storage.
    public func removeFolder(url: URL) async throws -> RemovedFolderResult {
        let result = try await run(["remove-folder", "--folder", url.path, "--json"])
        try ensureSuccess(result)
        guard !result.stdout.isEmpty else {
            throw EngineError("The engine returned no removal result.")
        }
        do {
            return try JSONDecoder().decode(RemovedFolderResult.self, from: result.stdout)
        } catch {
            throw EngineError("Could not read removal result: \(error.localizedDescription)")
        }
    }

    public func index(
        folder: URL,
        allowNetwork: Bool,
        skipProblems: Bool = false,
        excludePatterns: [String] = [],
        retry: ProblemRetry? = nil
    ) -> AsyncThrowingStream<IndexEvent, Error> {
        let cliURL = self.cliURL
        let global = globalArguments
        var arguments = global + ["index", "--folder", folder.path, "--json"]
        if allowNetwork {
            arguments.append("--allow-network")
        }
        if skipProblems, retry == nil {
            arguments.append("--skip-problems")
        }
        if let retry {
            let flag = switch retry {
            case .all: "--only-problems"
            case .failed: "--only-failed"
            case .skipped: "--only-skipped"
            }
            arguments.append(flag)
        }
        arguments += excludeArguments(excludePatterns)

        return AsyncThrowingStream { continuation in
            let process = Process()
            let stdoutPipe = Pipe()
            let stderrPipe = Pipe()

            process.executableURL = cliURL
            process.arguments = arguments
            process.standardOutput = stdoutPipe
            process.standardError = stderrPipe
            process.standardInput = FileHandle.nullDevice

            let stdoutHandle = stdoutPipe.fileHandleForReading
            let stderrHandle = stderrPipe.fileHandleForReading
            let stderrTask = Task.detached { stderrHandle.readDataToEndOfFile() }

            let readTask = Task.detached {
                do {
                    try process.run()
                    for try await line in stdoutHandle.bytes.lines {
                        if Task.isCancelled { break }
                        guard let data = line.data(using: .utf8),
                            let event = try? JSONDecoder().decode(IndexEvent.self, from: data)
                        else {
                            continue
                        }
                        continuation.yield(event)
                    }
                    process.waitUntilExit()
                    let stderr = await stderrTask.value
                    if process.terminationStatus != 0 {
                        let message = String(data: stderr, encoding: .utf8)?
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                        continuation.finish(
                            throwing: EngineError(
                                message?.isEmpty == false
                                    ? message!
                                    : "Indexing stopped with exit code \(process.terminationStatus)."
                            )
                        )
                    } else {
                        continuation.finish()
                    }
                } catch {
                    continuation.finish(throwing: error)
                }
            }

            continuation.onTermination = { _ in
                process.terminate()
                readTask.cancel()
                stderrTask.cancel()
            }
        }
    }

    private func excludeArguments(_ patterns: [String]) -> [String] {
        patterns.flatMap { ["--exclude", $0] }
    }

    private var globalArguments: [String] {
        if let db = ProcessInfo.processInfo.environment["FINDSIDE_DB"] {
            return ["--db", db]
        }
        return []
    }

    private struct CommandResult: Sendable {
        let stdout: Data
        let stderr: Data
        let status: Int32
    }

    private func run(_ arguments: [String]) async throws -> CommandResult {
        let cliURL = self.cliURL
        let arguments = globalArguments + arguments
        return try await Task.detached(priority: .userInitiated) {
            let process = Process()
            let stdoutPipe = Pipe()
            let stderrPipe = Pipe()

            process.executableURL = cliURL
            process.arguments = arguments
            process.standardOutput = stdoutPipe
            process.standardError = stderrPipe
            process.standardInput = FileHandle.nullDevice

            try process.run()
            let stdout = stdoutPipe.fileHandleForReading.readDataToEndOfFile()
            let stderr = stderrPipe.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return CommandResult(
                stdout: stdout,
                stderr: stderr,
                status: process.terminationStatus
            )
        }.value
    }

    private func ensureSuccess(_ result: CommandResult) throws {
        guard result.status == 0 else {
            let stderr = String(data: result.stderr, encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let stdout = String(data: result.stdout, encoding: .utf8)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let message = stderr?.isEmpty == false ? stderr! : stdout
            throw EngineError(message?.isEmpty == false ? message! : "findside failed.")
        }
    }
}
