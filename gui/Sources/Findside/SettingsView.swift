import SwiftUI

/// App-level settings. Not per folder; not index DB.
struct SettingsView: View {
    @ObservedObject var model: AppModel

    private var patternsBinding: Binding<String> {
        Binding(
            get: { model.excludePatternsText },
            set: { model.setExcludePatternsText($0) }
        )
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Settings").font(.title2.weight(.semibold))

            Divider()

            Toggle("Auto-index added folders when app reopens", isOn: Binding(
                get: { model.autoIndexOnReopen },
                set: { model.setAutoIndexOnReopen($0) }
            ))
            Text("Incremental only: no force; unchanged and problem files aren't reindexed. Manual Reindex still works.")
                .font(.caption).foregroundStyle(.secondary)

            Divider()

            VStack(alignment: .leading, spacing: 6) {
                Text("Exclusions").font(.headline)
                Text("One glob per line. Patterns match anywhere unless they contain a slash; `*` stays within a name, `**` spans folders.")
                    .font(.caption).foregroundStyle(.secondary)

                TextEditor(text: patternsBinding)
                    .font(.body.monospaced())
                    .frame(height: 88)
                    .padding(4)
                    .overlay(
                        RoundedRectangle(cornerRadius: 5)
                            .stroke(.quaternary)
                    )

                Text("Always excluded: \(AppModel.defaultExcludePatterns.joined(separator: ", "))")
                    .font(.caption).foregroundStyle(.tertiary)
                Text("Each folder can add its own rules in a `.findsideignore` file at its root.")
                    .font(.caption).foregroundStyle(.tertiary)

                HStack {
                    Text("Reindexing prunes files that are now excluded.")
                        .font(.caption).foregroundStyle(.secondary)
                    Spacer()
                    Button("Reindex Now") { model.reindexAfterExclusionChange() }
                        .controlSize(.small)
                }
            }

            Divider()

            Button(role: .destructive) { model.pendingAppReset = true } label: {
                Label("Reset App…", systemImage: "trash")
            }
            .confirmationDialog(
                "Reset app and delete all indexes?",
                isPresented: $model.pendingAppReset,
                titleVisibility: .visible
            ) {
                Button("Reset App", role: .destructive) { Task { await model.confirmResetApp() } }
                Button("Cancel", role: .cancel) { model.pendingAppReset = false }
            } message: {
                Text("Permanently delete all local indexed data and reset onboarding. Files on disk are NOT deleted.")
            }

            Spacer()
        }
        .padding(24)
        .frame(width: 480, height: 470)
    }
}
