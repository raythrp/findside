import AppKit
import FindsideCore
import XCTest

@testable import Findside

@MainActor
final class Step7VerificationTests: XCTestCase {
    func testGlobalShortcutMatchesOnlyShiftCommandSpace() throws {
        let space = GlobalShortcutController.keyCode
        XCTAssertTrue(GlobalShortcutController.matches(
            keyCode: space,
            modifierFlags: [.command, .shift]
        ))
        XCTAssertTrue(GlobalShortcutController.matches(
            keyCode: space,
            modifierFlags: [.command, .shift, .capsLock]
        ))
        XCTAssertFalse(GlobalShortcutController.matches(keyCode: space, modifierFlags: [.command]))
        XCTAssertFalse(GlobalShortcutController.matches(keyCode: space, modifierFlags: [.shift]))
        XCTAssertFalse(GlobalShortcutController.matches(
            keyCode: space,
            modifierFlags: [.command, .shift, .option]
        ))
        XCTAssertFalse(GlobalShortcutController.matches(
            keyCode: space,
            modifierFlags: [.command, .shift, .control]
        ))
        XCTAssertFalse(GlobalShortcutController.matches(keyCode: 0, modifierFlags: [.command, .shift]))
    }

    func testOpenPageRequiresPDFAndPositivePageLocation() throws {
        let pdf = hit(kind: "pdf", location: "page 314")
        let approximatePdf = hit(kind: "pdf", location: "page 161 (approx.)")
        let scannedDocx = hit(kind: "word", location: "embedded image 1")
        let slides = hit(kind: "slides", location: "slide 4")
        let pdfWithoutLocation = hit(kind: "pdf", location: nil)

        let model = AppModel()
        XCTAssertTrue(model.canOpenPage(pdf))
        XCTAssertTrue(model.canOpenPage(approximatePdf))
        XCTAssertFalse(model.canOpenPage(scannedDocx))
        XCTAssertFalse(model.canOpenPage(slides))
        XCTAssertFalse(model.canOpenPage(pdfWithoutLocation))
    }

    func testTimestampPlaybackSeeksTwoSecondsEarlyAndClampsToZero() throws {
        XCTAssertEqual(PlayerView.seekSeconds(for: nil), 0)
        XCTAssertEqual(PlayerView.seekSeconds(for: 0), 0)
        XCTAssertEqual(PlayerView.seekSeconds(for: 1.5), 0)
        XCTAssertEqual(PlayerView.seekSeconds(for: 2), 0)
        XCTAssertEqual(PlayerView.seekSeconds(for: 18.4), 16.4)
        XCTAssertEqual(PlayerView.seekSeconds(for: .nan), 0)
    }

    private func hit(kind: String, location: String?) -> SearchHit {
        var payload: [String: Any] = [
            "path": "/tmp/example.pdf",
            "name": "example.pdf",
            "kind": kind,
            "modified": "2026-01-01",
            "match": "content",
            "name_highlight": "example.pdf",
            "score": 0,
            "source_location": location ?? NSNull(),
        ]
        payload["start"] = NSNull()
        payload["source"] = NSNull()
        payload["snippet"] = "match"
        let data = try! JSONSerialization.data(withJSONObject: payload)
        return try! JSONDecoder().decode(SearchHit.self, from: data)
    }

}
