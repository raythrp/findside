import AppKit
import FindsideCore
import SwiftUI
import UniformTypeIdentifiers

/// Privacy-conscious local problem report. Nothing is uploaded; testers can
/// review + share the generated Markdown explicitly.
struct ReportProblemSheet: View {
    @ObservedObject var model: AppModel
    @Environment(\.dismiss) private var dismiss

    @State private var whatHappened = ""
    @State private var reproductionSteps = ""
    @State private var expectedResult = ""
    @State private var actualResult = ""
    @State private var contact = ""
    @State private var includeProblems = true
    @State private var includeFilePaths = false
    @State private var includeDiagnosticLog = true
    @State private var confirmation = ""

    var body: some View {
        VStack(alignment: .leading, spacing: FindsideSpacing.medium) {
            HStack {
                VStack(alignment: .leading, spacing: FindsideSpacing.xSmall) {
                    Text("Report a Problem")
                        .font(FindsideTypeScale.title)
                    Text("Nothing is sent automatically. Review what you share.")
                        .font(FindsideTypeScale.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            ScrollView {
                VStack(alignment: .leading, spacing: FindsideSpacing.medium) {
                    field("What happened?", text: $whatHappened, minHeight: 70)
                    field("Steps to reproduce", text: $reproductionSteps, minHeight: 70)
                    field("What did you expect?", text: $expectedResult, minHeight: 45)
                    field("What actually happened?", text: $actualResult, minHeight: 45)

                    TextField("Contact (optional)", text: $contact)
                        .textFieldStyle(.roundedBorder)

                    GroupBox("Include in report") {
                        VStack(alignment: .leading, spacing: FindsideSpacing.small) {
                            Toggle("Include Findside problem entries", isOn: $includeProblems)
                            Toggle("Include full file paths", isOn: $includeFilePaths)
                                .disabled(!includeProblems)
                            Toggle("Include local engine diagnostic log", isOn: $includeDiagnosticLog)
                            Text(
                                "No documents, transcripts, search queries, index database, or extracted content are included. "
                                    + "Real paths are hidden unless you opt in; home-directory names are shortened when possible."
                            )
                            .font(FindsideTypeScale.caption)
                            .foregroundStyle(.secondary)
                        }
                        .padding(FindsideSpacing.xSmall)
                    }
                }
                .padding(.vertical, FindsideSpacing.xSmall)
            }

            if !confirmation.isEmpty {
                Text(confirmation)
                    .font(FindsideTypeScale.caption)
                    .foregroundStyle(.secondary)
            }

            HStack {
                Spacer()
                Button("Copy Report") {
                    let report = generatedReport()
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(report, forType: .string)
                    confirmation = "Report copied. Review it before sharing."
                }
                Button("Save Report…") { saveReport() }
                    .buttonStyle(.borderedProminent)
            }
        }
        .padding(FindsideSpacing.large)
        .frame(minWidth: 560, minHeight: 540)
    }

    private func field(_ title: String, text: Binding<String>, minHeight: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: FindsideSpacing.xSmall) {
            Text(title).font(FindsideTypeScale.heading)
            TextEditor(text: text)
                .font(FindsideTypeScale.body)
                .frame(minHeight: minHeight)
                .padding(FindsideSpacing.xSmall)
                .overlay(RoundedRectangle(cornerRadius: 4).stroke(.quaternary))
        }
    }

    private func generatedReport() -> String {
        var sections = [
            "# Findside problem report",
            "",
            "## What happened",
            placeholder(whatHappened),
            "",
            "## Steps to reproduce",
            placeholder(reproductionSteps),
            "",
            "## Expected result",
            placeholder(expectedResult),
            "",
            "## Actual result",
            placeholder(actualResult),
            "",
            "## Contact (optional)",
            placeholder(contact),
            "",
            "## Diagnostic information",
            FindsideBuildInfo.markdownSummary,
        ]

        if let error = model.engineError { sections.append("\n**Engine error:** \(sanitize(error))") }
        if let error = model.searchError { sections.append("\n**Search error:** \(sanitize(error))") }
        if let error = model.statusError { sections.append("\n**Status error:** \(sanitize(error))") }

        if let status = model.status {
            sections.append(
                """
                - **Indexed:** \(status.files.indexed)
                - **Skipped:** \(status.files.skipped)
                - **Errors:** \(status.files.errors)
                - **Total:** \(status.files.total)
                - **Segments:** \(status.segments)
                - **Index size bytes:** \(status.sizeBytes.map(String.init) ?? "unknown")
                - **Folders:** \(status.folders.count)
                - **Schema-backed index exists:** \(status.exists)
                """
            )
            if includeFilePaths {
                sections.append("- **Index path:** `\(sanitize(status.index))`")
            }
        }

        if includeProblems {
            let problems = model.status?.problems ?? []
            sections.append("\n## Findside problem entries (\(problems.count))")
            if problems.isEmpty {
                sections.append("No per-file problems reported.")
            } else {
                for problem in problems.prefix(50) {
                    let name = URL(fileURLWithPath: problem.path).lastPathComponent
                    let location = includeFilePaths ? problem.path : name
                    let reason = sanitize(problem.reason ?? "No reason recorded.")
                    sections.append("- **\(problem.status)** `\(sanitize(location))`: \(reason)")
                }
                if problems.count > 50 {
                    sections.append("- … \(problems.count - 50) additional problems not listed.")
                }
            }
        }

        if includeDiagnosticLog {
            let log = DiagnosticLog.shared.snapshot(redactHomeDirectory: true)
            sections.append("\n## Local findside-engine diagnostic log")
            sections.append(log.isEmpty ? "No diagnostic output recorded." : "```text\n\(log)\n```")
        }

        sections.append(
            """

            ## Checklist
            - [ ] No source documents attached
            - [ ] No transcripts or extracted content
            - [ ] No `index.sqlite`
            - [ ] No query history
            - [ ] Real file paths + personal details reviewed + removed if unwanted
            - [ ] Screenshot checked for private content if attached separately
            """
        )
        return sections.joined(separator: "\n")
    }

    private func saveReport() {
        let panel = NSSavePanel()
        panel.title = "Save Findside Problem Report"
        panel.nameFieldStringValue = "Findside-problem-report.md"
        panel.allowedContentTypes = [.plainText]
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            try generatedReport().write(to: url, atomically: true, encoding: .utf8)
            confirmation = "Report saved. Review it before sharing."
        } catch {
            confirmation = "Could not save report: \(error.localizedDescription)"
        }
    }

    private func placeholder(_ value: String) -> String {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "_Not provided._" : trimmed
    }

    private func sanitize(_ value: String) -> String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let legacyHome = NSHomeDirectory()
        return value
            .replacingOccurrences(of: home, with: "~")
            .replacingOccurrences(of: legacyHome, with: "~")
    }
}
