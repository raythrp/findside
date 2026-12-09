import AppKit
import SwiftUI

/// Shared layout rhythm for Findside controls and result content.
enum FindsideSpacing {
    static let xSmall: CGFloat = 4
    static let small: CGFloat = 8
    static let medium: CGFloat = 12
    static let large: CGFloat = 16
    static let extraLarge: CGFloat = 24
}

/// Semantic type roles; keep native system type while sharing hierarchy.
enum FindsideTypeScale {
    static let title = Font.title3.weight(.semibold)
    static let heading = Font.headline
    static let body = Font.body
    static let result = Font.body.weight(.medium)
    static let snippet = Font.callout
    static let caption = Font.caption
    static let monospacedCaption = Font.caption.monospacedDigit()
}

/// macOS's system find-highlight color, not a hard-coded brand color.
enum FindsideMatch {
    static let highlight = Color(nsColor: NSColor.findHighlightColor)
    /// Black keeps matching text legible on macOS's yellow find-highlight in both appearances.
    static let foreground = Color.black
}
