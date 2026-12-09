import XCTest

@testable import FindsideCore

final class HighlightTests: XCTestCase {
    func testSplitsHighlightedParts() {
        let parts = Highlight.parts("\u{1}invoice\u{2}-2024.pdf")
        XCTAssertEqual(parts.count, 2)
        XCTAssertEqual(parts[0], .init(text: "invoice", isMatch: true))
        XCTAssertEqual(parts[1], .init(text: "-2024.pdf", isMatch: false))
    }

    func testLiteralBracketsAreNotHighlights() {
        let parts = Highlight.parts("report [draft].pdf")
        XCTAssertEqual(parts, [.init(text: "report [draft].pdf", isMatch: false)])
        XCTAssertEqual(Highlight.plain("report [draft].pdf"), "report [draft].pdf")
    }

    func testUnclosedMarkerIsTreatedAsText() {
        let parts = Highlight.parts("open\u{1}ended")
        XCTAssertEqual(parts, [.init(text: "open", isMatch: false), .init(text: "ended", isMatch: true)])
    }
}

final class LaunchArgumentsTests: XCTestCase {
    func testForwardsKnownCommands() {
        XCTAssertTrue(LaunchArguments.shouldForward(["probe", "/tmp/file.pdf"]))
        XCTAssertTrue(LaunchArguments.shouldForward(["search", "invoice"]))
        XCTAssertTrue(LaunchArguments.shouldForward(["--db", "/tmp/index.sqlite", "status"]))
        XCTAssertTrue(LaunchArguments.shouldForward(["--version"]))
    }

    func testIgnoresFinderAndFrameworkArguments() {
        XCTAssertFalse(LaunchArguments.shouldForward([]))
        XCTAssertFalse(LaunchArguments.shouldForward(["-NSDocumentRevisionsDebugMode", "YES"]))
        XCTAssertFalse(LaunchArguments.shouldForward(["-psn_0_12345"]))
    }
}

final class ModelDecodingTests: XCTestCase {
    func testDecodesSearchResponse() throws {
        let json = """
            {"query":"invoice","count":1,"elapsed_ms":4,"results":[
              {"path":"/tmp/invoice.pdf","name":"invoice.pdf","kind":"pdf",
               "modified":"2026-01-02","match":"name","snippet":"paid in \\u00012024\\u0002",
               "name_highlight":"\\u0001invoice\\u0002.pdf","score":-1.5}
            ]}
            """
        let response = try JSONDecoder().decode(SearchResponse.self, from: Data(json.utf8))
        XCTAssertEqual(response.count, 1)
        XCTAssertEqual(response.elapsedMs, 4)
        XCTAssertEqual(response.results.first?.matchSource, "name")
        XCTAssertTrue(response.results.first?.isNameMatch == true)
        XCTAssertEqual(
            response.results.first.map { Highlight.plain($0.snippet ?? "") },
            "paid in 2024"
        )
    }

    func testDecodesTimestampedMediaSource() throws {
        let json = """
            {"query":"lulu","count":1,"elapsed_ms":1,"results":[
              {"path":"/tmp/trailer.mp3","name":"trailer.mp3","kind":"audio",
               "modified":"2026-01-02","match":"content","start":18.4,"source":"audio",
               "snippet":"Scream for \\u0001Lulu\\u0002","name_highlight":"trailer.mp3","score":-1.0}
            ]}
            """
        let response = try JSONDecoder().decode(SearchResponse.self, from: Data(json.utf8))
        let hit = try XCTUnwrap(response.results.first)
        XCTAssertEqual(hit.start, 18.4)
        XCTAssertEqual(hit.source, "audio")
        XCTAssertTrue(hit.isMedia)
        XCTAssertTrue(hit.isTimedMedia)
    }

    func testDecodesLocationProvenance() throws {
        let json = """
            {"query":"invoice","count":1,"elapsed_ms":1,"results":[
              {"path":"/tmp/ledger.xlsx","name":"ledger.xlsx","kind":"sheet",
               "modified":"2026-01-02","match":"content","source_location":"Sheet1, row 42",
               "snippet":"invoice \\u0001total\\u0002","name_highlight":"ledger.xlsx","score":-1.0}
            ]}
            """
        let response = try JSONDecoder().decode(SearchResponse.self, from: Data(json.utf8))
        let hit = try XCTUnwrap(response.results.first)
        XCTAssertEqual(hit.sourceLocation, "Sheet1, row 42")
    }

    func testDecodesPartialLiveTextWarning() throws {
        let json = """
            {"query":"invoice","count":0,"elapsed_ms":9,
             "live_text_partial":true,
             "live_text_note":"Plain-text search stopped after 64 MB; results may be incomplete.",
             "live_text_scanned_bytes":67108864,"live_text_candidates":812,
             "results":[]}
            """
        let response = try JSONDecoder().decode(SearchResponse.self, from: Data(json.utf8))
        XCTAssertEqual(response.liveTextPartial, true)
        XCTAssertEqual(response.liveTextScannedBytes, 67_108_864)
        XCTAssertEqual(response.liveTextCandidates, 812)
        XCTAssertTrue(response.liveTextNote?.contains("64 MB") == true)
    }

    func testDecodesCompleteSearchWithoutLiveTextFields() throws {
        let json = #"{"query":"invoice","count":0,"elapsed_ms":2,"results":[]}"#
        let response = try JSONDecoder().decode(SearchResponse.self, from: Data(json.utf8))
        XCTAssertNil(response.liveTextPartial)
        XCTAssertNil(response.liveTextNote)
    }

    func testDecodesEmptyStatusWhenIndexIsMissing() throws {
        let json = #"{"index":"/tmp/index.sqlite","exists":false}"#
        let status = try JSONDecoder().decode(StatusResponse.self, from: Data(json.utf8))
        XCTAssertFalse(status.exists)
        XCTAssertTrue(status.folders.isEmpty)
        XCTAssertEqual(status.files.total, 0)
        XCTAssertTrue(status.problems.isEmpty)
    }

    func testDecodesProblemsWithTheirFolder() throws {
        let json = """
            {"index":"/tmp/index.sqlite","exists":true,
             "files":{"total":2,"indexed":1,"skipped":1,"errors":0},
             "problems":[
               {"folder":"/tmp/docs","path":"/tmp/docs/stub.pdf.icloud",
                "status":"skipped","reason":"not downloaded"}
             ]}
            """
        let status = try JSONDecoder().decode(StatusResponse.self, from: Data(json.utf8))
        let problem = try XCTUnwrap(status.problems.first)
        XCTAssertEqual(problem.folder, "/tmp/docs")
        XCTAssertEqual(problem.status, "skipped")
        XCTAssertEqual(status.files.problemCount, 1)
    }

    func testDecodesIndexLifecycleEvents() throws {
        let decoder = JSONDecoder()
        let start = try decoder.decode(
            IndexEvent.self,
            from: Data(#"{"event":"start","index":"/tmp/i.sqlite","folder":"/tmp/docs"}"#.utf8)
        )
        XCTAssertEqual(start.event, "start")
        XCTAssertEqual(start.folder, "/tmp/docs")

        let file = try decoder.decode(
            IndexEvent.self,
            from: Data(#"{"event":"file","done":2,"total":5,"path":"a.pdf","kind":"pdf"}"#.utf8)
        )
        XCTAssertEqual(file.done, 2)
        XCTAssertEqual(file.path, "a.pdf")

        let warning = try decoder.decode(
            IndexEvent.self,
            from: Data(#"{"event":"warning","path":"bad.pdf","message":"broken"}"#.utf8)
        )
        XCTAssertEqual(warning.message, "broken")

        let done = try decoder.decode(
            IndexEvent.self,
            from: Data(
                #"{"event":"done","indexed":3,"unchanged":1,"skipped":0,"errors":1,"discovered":5,"segments":8,"chars":90,"removed":0,"duration_ms":42}"#
                    .utf8
            )
        )
        let summary = IndexSummary(event: done)
        XCTAssertEqual(summary.indexed, 3)
        XCTAssertEqual(summary.errors, 1)
        XCTAssertEqual(summary.durationMs, 42)
    }
}

final class SourceLocationTests: XCTestCase {
    func testParsesRenderedAndApproximatePageNumbers() throws {
        XCTAssertEqual(SourceLocation.pageNumber(from: "page 314"), 314)
        XCTAssertEqual(SourceLocation.pageNumber(from: "PAGE 3"), 3)
        XCTAssertEqual(SourceLocation.pageNumber(from: "page 161 (approx.)"), 161)
        XCTAssertEqual(SourceLocation.pageNumber(from: "page 12   (approx.)"), 12)
    }

    func testRejectsNonPageOrInvalidLocations() throws {
        XCTAssertNil(SourceLocation.pageNumber(from: nil))
        XCTAssertNil(SourceLocation.pageNumber(from: ""))
        XCTAssertNil(SourceLocation.pageNumber(from: "page 0"))
        XCTAssertNil(SourceLocation.pageNumber(from: "page -1"))
        XCTAssertNil(SourceLocation.pageNumber(from: "page 1.5"))
        XCTAssertNil(SourceLocation.pageNumber(from: "page 1 foo"))
        XCTAssertNil(SourceLocation.pageNumber(from: "embedded image 1"))
        XCTAssertNil(SourceLocation.pageNumber(from: "slide 1"))
        XCTAssertNil(SourceLocation.pageNumber(from: "Sheet1, row 2"))
    }

    func testParsesSlideNumber() throws {
        XCTAssertEqual(SourceLocation.slideNumber(from: "slide 4"), 4)
        XCTAssertNil(SourceLocation.slideNumber(from: "slide 0"))
        XCTAssertNil(SourceLocation.slideNumber(from: "page 4"))
    }
}
