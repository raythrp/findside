import Foundation
import XCTest

@testable import FindsideCore

/// Exercises the NDJSON client against a tiny scripted daemon. The real Rust
/// `serve` binary has its own end-to-end tests; these pin the Swift routing
/// rules (request ids, streamed events, error replies) without requiring the
/// app bundle or a built engine.
final class PersistentEngineTests: XCTestCase {
    private var cliURL: URL!
    private var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("findside-persistent-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        cliURL = tempDir.appendingPathComponent("mock-findside")
        try Self.mockDaemon.write(to: cliURL, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes(
            [.posixPermissions: 0o755],
            ofItemAtPath: cliURL.path
        )
    }

    override func tearDownWithError() throws {
        if let tempDir {
            try? FileManager.default.removeItem(at: tempDir)
        }
    }

    func testSearchStatusAndRemovalShareOneDaemon() async throws {
        let engine = try PersistentEngine(cliURL: cliURL)
        let pong = await engine.ping()
        XCTAssertTrue(pong)

        let status = try await engine.status()
        XCTAssertTrue(status.exists)
        XCTAssertEqual(status.folders.first?.path, "/tmp/docs")
        XCTAssertEqual(status.files.total, 1)

        let response = try await engine.search("alpha", limit: 10)
        XCTAssertEqual(response.count, 1)
        XCTAssertEqual(response.results.first?.name, "a.txt")
        XCTAssertEqual(response.results.first?.matchSource, "content")

        let removed = try await engine.removeFolder(
            url: URL(fileURLWithPath: "/tmp/docs")
        )
        XCTAssertTrue(removed.removed)
        XCTAssertEqual(removed.files, 1)

        await engine.shutdown()
    }

    func testIndexFolderStreamsEventsUntilResult() async throws {
        let engine = try PersistentEngine(cliURL: cliURL)
        var events: [IndexEvent] = []

        for try await event in await engine.indexFolder(
            folder: URL(fileURLWithPath: "/tmp/docs")
        ) {
            events.append(event)
        }

        XCTAssertEqual(
            events.map(\.event),
            ["start", "discovered", "file", "done"]
        )
        XCTAssertEqual(events.first?.folder, "/tmp/docs")
        XCTAssertEqual(events[2].done, 1)
        XCTAssertEqual(events.last?.indexed, 2)
    }

    func testRetryFilterIsForwardedToTheDaemon() async throws {
        let engine = try PersistentEngine(cliURL: cliURL)
        var events: [IndexEvent] = []

        for try await event in await engine.indexFolder(
            folder: URL(fileURLWithPath: "/tmp/docs"),
            retry: .skipped
        ) {
            events.append(event)
        }

        // The scripted daemon answers `retryProblems: skipped` with a distinct
        // count, proving the filter crossed the NDJSON boundary.
        XCTAssertEqual(events.last?.event, "done")
        XCTAssertEqual(events.last?.indexed, 99)
    }

    func testSearchForwardsExcludesAndDecodesPartialResults() async throws {
        let log = tempDir.appendingPathComponent("requests.log")
        let script = tempDir.appendingPathComponent("records-search")
        try #"""
            #!/bin/sh
            while IFS= read -r line; do
              printf '%s\n' "$line" >> "\#(log.path)"
              id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
              case "$line" in
                *'"method":"shutdown"'*)
                  printf '{"id":%s,"result":"ok"}\n' "$id"
                  exit 0
                  ;;
                *)
                  printf '{"id":%s,"result":{"query":"alpha","count":0,"elapsed_ms":2,"live_text_partial":true,"live_text_note":"Plain-text search stopped after 64 MB; results may be incomplete.","live_text_scanned_bytes":67108864,"live_text_candidates":42,"results":[]}}\n' "$id"
                  ;;
              esac
            done
            """#
            .write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes(
            [.posixPermissions: 0o755],
            ofItemAtPath: script.path
        )

        let engine = try PersistentEngine(cliURL: script)
        let response = try await engine.search(
            "alpha", limit: 5, excludePatterns: ["*.log"], scanBudgetMultiplier: 3)
        XCTAssertEqual(response.liveTextPartial, true)
        XCTAssertEqual(response.liveTextScannedBytes, 67_108_864)
        XCTAssertEqual(response.liveTextCandidates, 42)

        let forwarded = try String(contentsOf: log, encoding: .utf8)
        XCTAssertTrue(
            forwarded.contains("\"excludePatterns\":[\"*.log\"]"),
            "request did not carry excludes: \(forwarded)"
        )
        XCTAssertTrue(
            forwarded.contains("\"scanBudgetMultiplier\":3"),
            "request did not carry scan budget: \(forwarded)"
        )
        await engine.shutdown()
    }

    func testDaemonExitFailsPendingRequestInsteadOfHanging() async throws {
        let exited = tempDir.appendingPathComponent("exits-immediately")
        try "#!/bin/sh\nexit 0\n".write(to: exited, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes(
            [.posixPermissions: 0o755],
            ofItemAtPath: exited.path
        )

        let engine = try PersistentEngine(cliURL: exited)
        try await Task.sleep(for: .milliseconds(200))
        do {
            _ = try await engine.status()
            XCTFail("expected the daemon exit to surface as an error")
        } catch {
            XCTAssertTrue(
                error.localizedDescription.contains("stopped")
                    || error.localizedDescription.contains("not running"),
                "unexpected error: \(error)"
            )
        }
    }

    private static let mockDaemon = #"""
        #!/bin/sh
        while IFS= read -r line; do
          id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
          case "$line" in
            *'"method":"ping"'*)
              printf '{"id":%s,"result":"pong"}\n' "$id"
              ;;
            *'"method":"status"'*)
              printf '{"id":%s,"result":{"index":"/tmp/index.sqlite","exists":true,"size_bytes":4096,"folders":[{"path":"/tmp/docs","files":1,"last_indexed_at":1}],"files":{"total":1,"indexed":1,"skipped":0,"errors":0},"segments":1,"problems":[]}}\n' "$id"
              ;;
            *'"method":"search"'*)
              printf '{"id":%s,"result":{"query":"alpha","count":1,"elapsed_ms":3,"results":[{"path":"/tmp/docs/a.txt","name":"a.txt","kind":"text","modified":"2026-01-01","match":"content","snippet":"alpha","name_highlight":"a.txt","score":-1}]}}\n' "$id"
              ;;
            *'"retryProblems":"skipped"'*)
              printf '{"id":%s,"event":"start","data":{"index":"/tmp/index.sqlite","folder":"/tmp/docs"}}\n' "$id"
              printf '{"id":%s,"event":"done","data":{"indexed":99,"unchanged":0,"skipped":0,"placeholders":0,"errors":0,"removed":0,"discovered":99,"segments":0,"chars":0,"duration_ms":1}}\n' "$id"
              printf '{"id":%s,"result":{"indexed":99,"unchanged":0,"skipped":0,"errors":0,"removed":0,"discovered":99,"segments":0,"chars":0,"duration_ms":1}}\n' "$id"
              ;;
            *'"method":"indexFolder"'*)
              printf '{"id":%s,"event":"start","data":{"index":"/tmp/index.sqlite","folder":"/tmp/docs"}}\n' "$id"
              printf '{"id":%s,"event":"discovered","data":{"total":2}}\n' "$id"
              printf '{"id":%s,"event":"file","data":{"done":1,"total":2,"path":"a.txt","kind":"text"}}\n' "$id"
              printf '{"id":%s,"event":"done","data":{"indexed":2,"unchanged":0,"skipped":0,"placeholders":0,"errors":0,"removed":0,"discovered":2,"segments":2,"chars":10,"duration_ms":5}}\n' "$id"
              printf '{"id":%s,"result":{"indexed":2,"unchanged":0,"skipped":0,"errors":0,"removed":0,"discovered":2,"segments":2,"chars":10,"duration_ms":5}}\n' "$id"
              ;;
            *'"method":"cancelIndex"'*)
              printf '{"id":%s,"result":"ok"}\n' "$id"
              ;;
            *'"method":"removeFolder"'*)
              printf '{"id":%s,"result":{"removed":true,"files":1,"segments":1,"folder":"/tmp/docs"}}\n' "$id"
              ;;
            *'"method":"shutdown"'*)
              printf '{"id":%s,"result":"ok"}\n' "$id"
              exit 0
              ;;
            *)
              printf '{"id":%s,"error":"unknown method"}\n' "$id"
              ;;
          esac
        done
        """#
}
