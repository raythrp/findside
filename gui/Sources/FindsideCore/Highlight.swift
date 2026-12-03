import Foundation

/// The engine wraps matched text in ASCII control characters so literal
/// brackets in filenames and snippets are never mistaken for highlights.
public enum Highlight {
    public static let open: Character = "\u{1}"
    public static let close: Character = "\u{2}"

    public struct Part: Equatable, Sendable {
        public let text: String
        public let isMatch: Bool
    }

    public static func parts(_ raw: String) -> [Part] {
        var parts: [Part] = []
        var current = ""
        var highlighted = false

        func flush() {
            guard !current.isEmpty else { return }
            parts.append(Part(text: current, isMatch: highlighted))
            current = ""
        }

        for character in raw {
            if character == open {
                flush()
                highlighted = true
            } else if character == close {
                flush()
                highlighted = false
            } else {
                current.append(character)
            }
        }
        flush()
        return parts
    }

    public static func plain(_ raw: String) -> String {
        parts(raw).map(\.text).joined()
    }
}
