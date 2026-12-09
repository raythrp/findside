import XCTest
@testable import Findside

@MainActor
final class FindsideDesignTests: XCTestCase {
    func testKindFilterReusesCanonicalSymbols() {
        for filter in KindFilter.allCases {
            XCTAssertFalse(filter.symbol.isEmpty)
            XCTAssertFalse(filter.title.isEmpty)
        }
        XCTAssertEqual(KindFilter.pdf.symbol, KindAppearance.symbol(for: "pdf"))
        XCTAssertEqual(KindFilter.sheet.symbol, KindAppearance.symbol(for: "sheet"))
        XCTAssertEqual(KindFilter.all.symbol, KindAppearance.symbol(for: "all"))
    }

    func testSpacingScaleIsOrdered() {
        XCTAssertLessThan(FindsideSpacing.xSmall, FindsideSpacing.small)
        XCTAssertLessThan(FindsideSpacing.small, FindsideSpacing.medium)
        XCTAssertLessThan(FindsideSpacing.medium, FindsideSpacing.large)
        XCTAssertLessThan(FindsideSpacing.large, FindsideSpacing.extraLarge)
    }

    func testSheetIdentityIsStableAndDistinct() {
        XCTAssertEqual(FindsideSheet.problems.id, "problems")
        XCTAssertEqual(FindsideSheet.indexing.id, "indexing")
        XCTAssertNotEqual(FindsideSheet.problems.id, FindsideSheet.indexing.id)
    }

    func testComposedQueryCarriesScopeAndClearFiltersResetsIt() {
        let model = AppModel()
        model.query = "invoice"
        model.kindFilter = .pdf
        model.folderFilter = "/tmp/Project Files"

        XCTAssertEqual(
            model.composedQuery,
            "invoice type:pdf folder:\"/tmp/Project Files\""
        )
        model.clearFilters()
        XCTAssertEqual(model.composedQuery, "invoice")
        XCTAssertEqual(model.kindFilter, .all)
        XCTAssertNil(model.folderFilter)
    }
}
