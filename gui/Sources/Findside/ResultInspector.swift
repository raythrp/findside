import AppKit
import FindsideCore
import SwiftUI

/// Optional right-hand detail pane for the selected match.
struct ResultInspector: View {
    @ObservedObject var model: AppModel

    var body: some View {
        if let hit = model.selectedHit {
            ScrollView {
                VStack(alignment: .leading, spacing: FindsideSpacing.medium) {
                    HStack(spacing: FindsideSpacing.small) {
                        Image(systemName: KindAppearance.symbol(for: hit.kind))
                            .accessibilityHidden(true)
                        Text(KindAppearance.label(for: hit.kind))
                            .font(FindsideTypeScale.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Text(hit.modified)
                            .font(FindsideTypeScale.monospacedCaption)
                            .foregroundStyle(.secondary)
                    }

                    HighlightedText(raw: hit.nameHighlight)
                        .font(FindsideTypeScale.heading)
                        .textSelection(.enabled)

                    Text(hit.path)
                        .font(FindsideTypeScale.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                        .truncationMode(.middle)
                        .textSelection(.enabled)

                    Divider()

                    LabeledContent("Match", value: hit.isNameMatch ? "Filename" : "Content")
                    if let location = hit.sourceLocation, !location.isEmpty {
                        LabeledContent("Source", value: location)
                    }
                    if hit.isTimedMedia, let start = hit.start {
                        LabeledContent("Timestamp", value: TimeFormat.label(start))
                        LabeledContent("Source", value: hit.source == "screen" ? "On screen" : "Spoken")
                    }
                    LabeledContent("Score", value: String(format: "%.3f", hit.score))

                    if let snippet = hit.snippet, !snippet.isEmpty {
                        Divider()
                        HighlightedText(raw: snippet, font: FindsideTypeScale.snippet)
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }

                    Divider()
                    Button("Open in Default App") { model.open(hit) }
                    Button("Show in Finder") { model.reveal(hit) }
                    Button("Copy Path") { copy(hit.path) }
                }
                .padding(FindsideSpacing.medium)
            }
        } else {
            ContentUnavailableView(
                "No Selection",
                systemImage: "sidebar.right",
                description: Text("Select a result to inspect its match details.")
            )
        }
    }

    private func copy(_ value: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
    }
}
