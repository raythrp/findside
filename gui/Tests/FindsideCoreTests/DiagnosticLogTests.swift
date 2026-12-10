import XCTest
@testable import FindsideCore

final class DiagnosticLogTests: XCTestCase {
    func testBoundedChunkedOutputAndClear() {
        let log = DiagnosticLog(maxLines: 3)
        log.append("one\ntwo\nthr")
        log.append("ee\nfour\nfive\n")
        XCTAssertEqual(log.snapshot(redactHomeDirectory: false).components(separatedBy: "\n"), ["three", "four", "five"])
        log.append("pending")
        XCTAssertTrue(log.snapshot(redactHomeDirectory: false).hasSuffix("pending"))
        log.clear()
        XCTAssertEqual(log.snapshot(redactHomeDirectory: false), "")
    }
}
