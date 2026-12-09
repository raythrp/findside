import AppKit
import FindsideCore
import Foundation
import SwiftUI

struct IndexingSheet: View {
    @ObservedObject var model: AppModel

    var body: some View {
        Group {
            if let state = model.indexing {
                VStack(alignment: .leading, spacing: 18) {
                    header(state)
                    body(for: state)
                    if !state.warnings.isEmpty {
                        warnings(state)
                    }
                    Spacer(minLength: 0)
                    HStack {
                        Spacer()
                        actions(for: state)
                    }
                }
            }
        }
        .padding(24)
        .frame(width: 600, height: 380)
        .interactiveDismissDisabled(model.indexing?.phase.isRunning == true)
    }

    private func header(_ state: IndexingState) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: symbol(for: state.phase))
                .font(.system(size: 28))
                .foregroundStyle(color(for: state.phase))
                .frame(width: 34)

            VStack(alignment: .leading, spacing: 3) {
                Text(state.title)
                    .font(.title3.weight(.semibold))
                Text(state.folder.path)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            Spacer()
        }
    }

    @ViewBuilder
    private func body(for state: IndexingState) -> some View {
        switch state.phase {
        case .running, .paused:
            VStack(alignment: .leading, spacing: 8) {
                ProgressView(value: state.fraction)
                HStack {
                    if state.total > 0 {
                        Text("\(state.done.formatted()) of \(state.total.formatted()) files")
                    } else {
                        Text("Scanning folder…")
                    }
                    if let remaining = state.remainingLabel { Text(remaining) }
                    Spacer()
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                Text(state.currentPath ?? " ")
                    .font(.caption.monospaced())
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .frame(height: 64, alignment: .top)

        case .finished:
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top, spacing: 30) {
                    metric("Indexed", state.indexed)
                    metric("Unchanged", state.unchanged)
                    metric("Skipped", state.skipped)
                    metric("Errors", state.errors)
                }
                Text(
                    "\(state.segments.formatted()) segments · "
                        + "\(state.removed.formatted()) removed · "
                        + "\(duration(state.durationMs))"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            .frame(height: 74, alignment: .top)

        case .failed(let message):
            Text(message)
                .font(.callout)
                .foregroundStyle(.red)
                .textSelection(.enabled)
                .frame(maxHeight: 110, alignment: .top)

        case .cancelled:
            Text("Indexing stopped. Files indexed before the cancel remain searchable.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .frame(height: 64, alignment: .top)
        }
    }

    private func warnings(_ state: IndexingState) -> some View {
        DisclosureGroup("\(state.warnings.count.formatted()) warnings") {
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(Array(state.warnings.enumerated()), id: \.offset) { _, warning in
                        Text(warning)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 4)
            }
            .frame(maxHeight: 80)
        }
        .font(.caption)
    }

    @ViewBuilder
    private func actions(for state: IndexingState) -> some View {
        if state.phase.isRunning {
            Button("Pause") { model.pauseIndexing() }
        } else if state.phase.isPaused {
            Button("Resume") { model.resumeIndexing() }
        } else {
            Button("Done") {
                model.dismissIndexing()
            }
            .keyboardShortcut(.defaultAction)
        }
    }

    private func metric(_ title: String, _ value: Int) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value.formatted())
                .font(.title2.monospacedDigit())
            Text(title)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func duration(_ milliseconds: Int) -> String {
        if milliseconds < 1_000 {
            return "\(milliseconds) ms"
        }
        let seconds = Double(milliseconds) / 1_000
        return String(format: "%.1f s", seconds)
    }

    private func symbol(for phase: IndexingState.Phase) -> String {
        switch phase {
        case .running: "arrow.triangle.2.circlepath"
        case .paused: "pause.circle"
        case .finished: "checkmark.circle.fill"
        case .failed: "xmark.octagon.fill"
        case .cancelled: "slash.circle"
        }
    }

    private func color(for phase: IndexingState.Phase) -> Color {
        switch phase {
        case .running: .accentColor
        case .paused: .orange
        case .finished: .green
        case .failed: .red
        case .cancelled: .secondary
        }
    }
}

struct ProblemsSheet: View {
    @ObservedObject var model: AppModel
    @Environment(\.dismiss) private var dismiss

    private var problems: [Problem] {
        model.status?.problems ?? []
    }

    private func matchingFolder(for problem: Problem) -> FolderInfo? {
        model.folders.first { $0.path == problem.folder }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Problems")
                        .font(.title3.weight(.semibold))
                    Text("Files that were skipped or could not be read.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                Spacer()

                Button {
                    Task { await model.refreshStatus() }
                } label: {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
                .controlSize(.small)
                .disabled(model.isLoadingStatus)
            }
            .padding(20)

            Divider()

            if model.isLoadingStatus && problems.isEmpty {
                ProgressView("Loading…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if problems.isEmpty {
                ContentUnavailableView {
                    Label("No problems", systemImage: "checkmark.circle")
                } description: {
                    Text("Every discovered file was indexed successfully.")
                }
            } else {
                List(problems) { problem in
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: problem.status == "error"
                            ? "xmark.octagon.fill" : "questionmark.circle.fill")
                            .foregroundStyle(problem.status == "error" ? .red : .orange)
                            .padding(.top, 1)

                        VStack(alignment: .leading, spacing: 3) {
                            Text(problem.path)
                                .font(.callout)
                                .lineLimit(1)
                                .truncationMode(.middle)
                                .textSelection(.enabled)
                            Text(problem.reason ?? "No reason recorded.")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .textSelection(.enabled)
                        }

                        Spacer(minLength: 8)

                        Text(problem.status.capitalized)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(Color.secondary.opacity(0.12)))
                    }
                    .padding(.vertical, 3)
                    .contextMenu {
                        Button("Copy Path") { copy(problem.path) }
                        Button("Copy Reason") { copy(problem.reason ?? "No reason recorded.") }
                        if let folder = matchingFolder(for: problem) {
                            Button("Edit Folder Exclusions…") {
                                model.openFolderExclusions(folder)
                            }
                        }
                        Button("Show in Finder") {
                            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: problem.path)])
                        }
                    }
                }
                .listStyle(.inset)
            }

            Divider()

            HStack(spacing: 10) {
                if let status = model.status {
                    Text(
                        "\(status.files.skipped.formatted()) skipped · "
                            + "\(status.files.errors.formatted()) errors"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                if model.isRetryingProblems {
                    ProgressView()
                        .controlSize(.small)
                    Text("Retrying…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Retry Problems") { model.retryProblems(.all) }
                    .disabled(model.problemRows.isEmpty || model.isRetryingProblems)
                Button("Retry Failed") { model.retryProblems(.failed) }
                    .disabled(model.failedProblemCount == 0 || model.isRetryingProblems)
                Button("Retry Skipped") { model.retryProblems(.skipped) }
                    .disabled(model.skippedProblemCount == 0 || model.isRetryingProblems)
                Button("Done") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(16)
        }
        .frame(width: 700, height: 480)
    }
}

private func copy(_ value: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(value, forType: .string)
}
