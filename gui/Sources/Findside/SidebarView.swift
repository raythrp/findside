import FindsideCore
import SwiftUI

struct SidebarView: View {
    @ObservedObject var model: AppModel

    private enum FolderScope: Hashable {
        case all
        case folder(String)
    }

    private var folderSelection: Binding<FolderScope> {
        Binding(
            get: { model.folderFilter.map(FolderScope.folder) ?? .all },
            set: { scope in
                switch scope {
                case .all: model.folderFilter = nil
                case .folder(let path): model.folderFilter = path
                }
            }
        )
    }

    var body: some View {
        List(selection: folderSelection) {
            Section("Folders") {
                Label("All Files", systemImage: "tray.full")
                    .tag(FolderScope.all)

                Button {
                    model.chooseFolder()
                } label: {
                    Label("Index Folder…", systemImage: "folder.badge.plus")
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Index Folder…")

                ForEach(model.folders) { folder in
                    Label(folder.displayName, systemImage: "folder")
                        .tag(FolderScope.folder(folder.path))
                        .help(folder.path)
                        .contextMenu {
                            Button("Edit Folder Exclusions…") {
                                model.openFolderExclusions(folder)
                            }
                            // Only opens a confirmation; nothing is deleted here.
                            Button("Remove from Index…", role: .destructive) {
                                model.requestRemoveFolderFromIndex(folder)
                            }
                        }
                }
            }
        }
        .listStyle(.sidebar)
        .navigationSplitViewColumnWidth(min: 190, ideal: 225, max: 320)
        .confirmationDialog(
            "Permanently remove folder from index?",
            isPresented: Binding(
                get: { model.pendingFolderRemoval != nil },
                set: { if !$0 { model.cancelRemoveFolderFromIndex() } }
            ),
            titleVisibility: .visible,
            presenting: model.pendingFolderRemoval
        ) { folder in
            Button("Remove from Index", role: .destructive) {
                Task { await model.confirmRemoveFolderFromIndex(folder) }
            }
            Button("Cancel", role: .cancel) {
                model.cancelRemoveFolderFromIndex()
            }
        } message: { folder in
            Text(
                "This permanently deletes all indexed files, extracted text, filenames, and problem entries for \(folder.path). "
                    + "Files on disk are NOT deleted. Index storage is compacted. You can re-add the folder later."
            )
        }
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

        }
        .padding(12)
        .background(.bar)
    }
}
