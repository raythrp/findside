import Foundation

/// Parsing helpers for Findside `source_location` provenance.
public enum SourceLocation {
    /// Return a positive rendered/native `page N` number. Approximate form-feed
    /// pages are accepted because callers explicitly mark them approximate;
    /// embedded images and other locations are not pages.
    public static func pageNumber(from location: String?) -> Int? {
        guard let location else { return nil }
        let pattern = #"^page[[:space:]]+([0-9]+)(?:[[:space:]]*\(approx\.\))?$"#
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else {
            return nil
        }
        let range = NSRange(location.startIndex..., in: location)
        guard let match = regex.firstMatch(in: location, range: range),
              match.numberOfRanges == 2,
              let numberRange = Range(match.range(at: 1), in: location),
              let number = Int(location[numberRange]),
              number > 0
        else { return nil }
        return number
    }

    public static func slideNumber(from location: String?) -> Int? {
        guard let location else { return nil }
        let pattern = #"^slide[[:space:]]+([0-9]+)$"#
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else {
            return nil
        }
        let range = NSRange(location.startIndex..., in: location)
        guard let match = regex.firstMatch(in: location, range: range),
              match.numberOfRanges == 2,
              let numberRange = Range(match.range(at: 1), in: location),
              let number = Int(location[numberRange]),
              number > 0
        else { return nil }
        return number
    }
}
