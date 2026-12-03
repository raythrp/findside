import FindsideCore
import SwiftUI

struct SidebarView: View {
    @ObservedObject var model: AppModel

    private var folderSelection: Binding<String> {
        Binding(
            get: { model.folderFilter ?? "" },
            set: { model.folderFilter = $0.isEmpty ? nil : $0 }
        )
    }

    var body: some View {
        List(selection: folderSelection) {
            Section("Folders") {
                Label("All Files", systemImage: "tray.full")
                    .tag("")

                ForEach(model.folders) { folder in
                    Label(folder.displayName, systemImage: "folder")
                        .tag(folder.path)
                        .help(folder.path)
                }
            }
        }
        .listStyle(.sidebar)
        .navigationSplitViewColumnWidth(min: 190, ideal: 225, max: 320)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            footer
        }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 8) {
            Divider()

            if let status = model.status {
                Text("\(status.files.indexed.formatted()) files indexed")
                    .font(.caption)
                if let size = status.sizeBytes {
                    Text("\(ByteCountFormatter.string(fromByteCount: size, countStyle: .file)) index")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            } else if model.isLoadingStatus {
                ProgressView()
                    .controlSize(.small)
            } else if let error = model.statusError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .lineLimit(3)
            } else {
                Text("No index yet")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            if model.problemCount > 0 {
                Button {
                    model.showProblems()
                } label: {
                    Label(
                        "Problems (\(model.problemCount.formatted()))",
                        systemImage: "exclamationmark.triangle"
                    )
                    .font(.caption)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.orange)
            }

            Button {
                model.chooseFolder()
            } label: {
                Label("Index Folder…", systemImage: "folder.badge.plus")
                    .frame(maxWidth: .infinity)
            }
            .controlSize(.small)
        }
        .padding(12)
        .background(.bar)
    }
}
