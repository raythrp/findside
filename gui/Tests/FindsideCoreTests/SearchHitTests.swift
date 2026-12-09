import XCTest

@testable import FindsideCore

final class SearchHitTests: XCTestCase {
  private func hit(start: Double, snippet: String) throws -> SearchHit {
    let data = Data(
      """
      {
        "path": "/tmp/audio.m4a",
        "name": "audio.m4a",
        "kind": "audio",
        "modified": "2026-12-09",
        "match": "content",
        "start": \(start),
        "source": "audio",
        "snippet": "\(snippet)",
        "name_highlight": "audio.m4a",
        "score": -1.5
      }
      """.utf8
    )
    return try JSONDecoder().decode(SearchHit.self, from: data)
  }

  func testMultipleTimestampsInOneFileHaveDistinctStableIdentity() throws {
    let first = try hit(start: 8, snippet: "hello")
    let second = try hit(start: 16, snippet: "hello")
    let repeatedFirst = try hit(start: 8, snippet: "hello")

    XCTAssertNotEqual(first.id, second.id)
    XCTAssertEqual(first.id, repeatedFirst.id)
  }
}
