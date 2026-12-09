import FindsideCore
import SwiftUI

struct HighlightedText: View {
    let raw: String
    var font: Font = .body
    var highlight: Color = FindsideMatch.highlight

    var body: some View {
        Text(attributed)
            .font(font)
            .allowsHitTesting(false)
    }

    private var attributed: AttributedString {
        var output = AttributedString()
        for part in Highlight.parts(raw) {
            var chunk = AttributedString(part.text)
            if part.isMatch {
                chunk.font = font.weight(.semibold)
                chunk.backgroundColor = highlight
                chunk.foregroundColor = FindsideMatch.foreground
            }
            output.append(chunk)
        }
        return output
    }
}

enum KindAppearance {
    static func symbol(for kind: String) -> String {
        switch kind {
        case "all": "square.grid.2x2"
        case "text": "doc.text"
        case "pdf": "doc.richtext"
        case "word": "doc.text.fill"
        case "sheet": "tablecells"
        case "slides": "rectangle.on.rectangle"
        case "image": "photo"
        case "audio": "waveform"
        case "video": "film"
        default: "doc"
        }
    }

    static func label(for kind: String) -> String {
        switch kind {
        case "text": "Text"
        case "pdf": "PDF"
        case "word": "Document"
        case "sheet": "Spreadsheet"
        case "slides": "Presentation"
        case "image": "Image"
        case "audio": "Audio"
        case "video": "Video"
        default: kind.capitalized
        }
    }
}

struct ResultBadge: View {
    let title: String
    var symbol: String?

    var body: some View {
        HStack(spacing: FindsideSpacing.xSmall) {
            if let symbol {
                Image(systemName: symbol)
                    .imageScale(.small)
                    .accessibilityHidden(true)
            }
            Text(title)
        }
        .font(FindsideTypeScale.caption)
        .foregroundStyle(.secondary)
        .lineLimit(1)
        .padding(.horizontal, FindsideSpacing.xSmall + 2)
        .padding(.vertical, FindsideSpacing.xSmall / 2)
        .background(Capsule().fill(Color.secondary.opacity(0.12)))
    }
}

struct HitRow: View {
    let hit: SearchHit

    var body: some View {
        HStack(alignment: .top, spacing: FindsideSpacing.medium) {
            Image(systemName: KindAppearance.symbol(for: hit.kind))
                .font(.system(size: 19))
                .foregroundStyle(.secondary)
                .frame(width: 26, height: 24)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: FindsideSpacing.xSmall) {
                HighlightedText(raw: hit.nameHighlight)
                    .font(FindsideTypeScale.result)
                    .lineLimit(1)
                    .truncationMode(.middle)

                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: FindsideSpacing.small) {
                        matchMetadata
                        Spacer(minLength: FindsideSpacing.small)
                        typeAndDate
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        matchMetadata
                        typeAndDate
                    }
                }

                Text(hit.path)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .allowsHitTesting(false)

                if let snippet = hit.snippet, !snippet.isEmpty {
                    HighlightedText(raw: snippet, font: FindsideTypeScale.snippet, highlight: FindsideMatch.highlight)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .allowsHitTesting(false)
                }
            }
        }
        .padding(.vertical, FindsideSpacing.xSmall + 2)
        .contentShape(Rectangle())
        .accessibilityElement(children: .contain)
    }

    private var matchMetadata: some View {
        HStack(alignment: .firstTextBaseline, spacing: FindsideSpacing.small) {
            ResultBadge(
                title: hit.isNameMatch ? "Filename match" : "Content match",
                symbol: hit.isNameMatch ? "text.magnifyingglass" : "doc.text.magnifyingglass"
            )

            if hit.isTimedMedia, let start = hit.start {
                ResultBadge(title: timeSourceLabel(start: start, source: hit.source), symbol: "clock")
            }

            if let location = hit.sourceLocation, !location.isEmpty {
                ResultBadge(title: location, symbol: "number")
            }
        }
    }

    private var typeAndDate: some View {
        HStack(alignment: .firstTextBaseline, spacing: FindsideSpacing.small) {
            Text(KindAppearance.label(for: hit.kind))
            Text(hit.modified)
                .monospacedDigit()
        }
        .font(.caption)
        .foregroundStyle(.secondary)
    }

    private func timeSourceLabel(start: Double, source: String?) -> String {
        let time = TimeFormat.label(start)
        switch source {
        case "audio": return "\(time) · Spoken"
        case "screen": return "\(time) · On screen"
        default: return time
        }
    }
}

struct FilterChip: View {
    let title: String
    let symbol: String
    let clear: () -> Void

    var body: some View {
        HStack(spacing: FindsideSpacing.xSmall + 1) {
            Image(systemName: symbol)
                .accessibilityHidden(true)
            Text(title)
            Button(action: clear) {
                Image(systemName: "xmark.circle.fill")
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("Remove filter")
            .accessibilityLabel("Remove filter")
        }
        .font(.caption)
        .padding(.horizontal, FindsideSpacing.medium - 3)
        .padding(.vertical, FindsideSpacing.xSmall)
        .background(Capsule().fill(Color.secondary.opacity(0.12)))
    }
}
