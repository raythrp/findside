import SwiftUI

/// App-level settings. Not per folder; not index DB.
struct SettingsView: View {
    @ObservedObject var model: AppModel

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
        .frame(width: 420, height: 260)
    }
}
