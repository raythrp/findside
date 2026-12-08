import FindsideCore
import SwiftUI

struct HighlightedText: View {
    let raw: String
    var font: Font = .body
    var highlight: Color = .yellow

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
                chunk.backgroundColor = highlight.opacity(0.32)
                chunk.foregroundColor = .primary
            }
            output.append(chunk)
        }
        return output
    }
}

enum KindAppearance {
    static func symbol(for kind: String) -> String {
        switch kind {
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

    static func color(for kind: String) -> Color {
        switch kind {
        case "text": .secondary
        case "pdf": .red
        case "word": .blue
        case "sheet": .green
        case "slides": .orange
        case "image": .purple
        case "audio": .pink
        case "video": .indigo
        default: .secondary
        }
    }
}

struct HitRow: View {
    let hit: SearchHit

    var body: some View {
        HStack(alignment: .top, spacing: 11) {
            Image(systemName: KindAppearance.symbol(for: hit.kind))
                .font(.system(size: 20))
                .foregroundStyle(KindAppearance.color(for: hit.kind))
                .frame(width: 26, height: 24)

            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    HighlightedText(raw: hit.nameHighlight)
                        .lineLimit(1)
                        .truncationMode(.middle)

                    if hit.isNameMatch {
                        Text("NAME")
                            .font(.system(size: 9, weight: .semibold))
                            .tracking(0.4)
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(
                                Capsule().fill(Color.secondary.opacity(0.12))
                            )
                    }

                    if hit.isTimedMedia, let start = hit.start {
                        Text(timeSourceLabel(start: start, source: hit.source))
                            .font(.system(size: 9, weight: .medium).monospacedDigit())
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(
                                Capsule().fill(Color.secondary.opacity(0.12))
                            )
                    }

                    if let location = hit.sourceLocation, !location.isEmpty {
                        Text(location)
                            .font(.system(size: 9, weight: .medium))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .padding(.horizontal, 5)
                            .padding(.vertical, 1)
                            .background(
                                Capsule().fill(Color.secondary.opacity(0.12))
                            )
                    }

                    Spacer(minLength: 12)

                    Text(KindAppearance.label(for: hit.kind))
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                    Text(hit.modified)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.tertiary)
                }

                Text(hit.path)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .allowsHitTesting(false)

                if let snippet = hit.snippet, !snippet.isEmpty {
                    HighlightedText(raw: snippet, font: .callout, highlight: .accentColor)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                        .allowsHitTesting(false)
                }
            }
        }
        .padding(.vertical, 5)
        .contentShape(Rectangle())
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
        HStack(spacing: 5) {
            Image(systemName: symbol)
            Text(title)
            Button(action: clear) {
                Image(systemName: "xmark.circle.fill")
            }
            .buttonStyle(.plain)
            .foregroundStyle(.secondary)
            .help("Remove filter")
        }
        .font(.caption)
        .padding(.horizontal, 9)
        .padding(.vertical, 4)
        .background(Capsule().fill(Color.secondary.opacity(0.12)))
    }
}
