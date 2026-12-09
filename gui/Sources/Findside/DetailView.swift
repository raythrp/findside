import FindsideCore
import SwiftUI

struct DetailView: View {
    @ObservedObject var model: AppModel
    @FocusState private var searchFieldFocused: Bool

    var body: some View {
        content
            .frame(minWidth: 540, maxWidth: .infinity, maxHeight: .infinity)
            .searchable(
                text: $model.query,
                placement: .toolbar,
                prompt: "Search filenames and contents"
            )
            .searchFocused($searchFieldFocused)
            .onChange(of: model.searchFocusRequest) { _, _ in
                searchFieldFocused = true
            }
            .toolbar { toolbarContent }
            .safeAreaInset(edge: .bottom, spacing: 0) { resultBar }
            .sheet(isPresented: $model.showingSettings) { SettingsView(model: model) }
            .sheet(isPresented: $model.showingProblems) {
                ProblemsSheet(model: model)
            }
            .sheet(item: $model.pageSheet) { page in
                PDFPageSheet(document: page)
            }
            .sheet(item: $model.player) { player in
                PlayerView(title: player.title, url: player.url, start: player.start)
            }
            .alert(item: $model.alert) { alert in
                Alert(
                    title: Text(alert.title),
                    message: Text(alert.message),
                    dismissButton: .default(Text("OK"))
                )
            }
            .task {
                await model.start()
            }
    }

    @ViewBuilder
    private var content: some View {
        if let error = model.engineError {
            ContentUnavailableView {
                Label("Engine unavailable", systemImage: "exclamationmark.triangle")
            } description: {
                Text(error)
            }
        } else if model.hasSearchText {
            searchResults
        } else {
            welcome
        }
    }

    private var hasFilter: Bool {
        model.kindFilter != .all || model.folderFilter != nil
    }

    // MARK: - Search results

    private var searchResults: some View {
        VStack(spacing: 0) {
            if hasFilter {
                filterBar
                Divider()
            }

            if let error = model.searchError {
                ContentUnavailableView {
                    Label("Search failed", systemImage: "exclamationmark.magnifyingglass")
                } description: {
                    Text(error)
                }
            } else if model.hits.isEmpty {
                if model.isSearching {
                    ProgressView("Searching…")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    ContentUnavailableView.search(text: model.query)
                }
            } else {
                List(selection: $model.selection) {
                    ForEach(model.hits) { hit in
                        HitRow(hit: hit)
                            .tag(hit.id)
                            .contextMenu {
                                if hit.isTimedMedia {
                                    Button(playTitle(for: hit)) { model.play(hit) }
                                }
                                if model.canOpenPage(hit) {
                                    Button("Open Page") { model.openPage(hit) }
                                }
                                Button("Quick Look") {
                                    model.selection = hit.id
                                    model.toggleQuickLook()
                                }
                                Button("Open in Default App") { model.open(hit) }
                                Button("Show in Finder") { model.reveal(hit) }
                            }
                            .simultaneousGesture(
                                TapGesture(count: 1).onEnded {
                                    model.selection = hit.id
                                }
                            )
                            .simultaneousGesture(
                                TapGesture(count: 2).onEnded {
                                    model.openResult(hit)
                                }
                            )
                    }
                }
                .listStyle(.inset)
                .overlay(alignment: .top) {
                    if model.isSearching {
                        ProgressView()
                            .progressViewStyle(.linear)
                            .frame(height: 2)
                    }
                }
            }
        }
    }

    private func playTitle(for hit: SearchHit) -> String {
        guard let start = hit.start else { return "Play" }
        return "Play from \(TimeFormat.label(start))"
    }

    private var filterBar: some View {
        HStack(spacing: 8) {
            if model.kindFilter != .all {
                FilterChip(
                    title: model.kindFilter.title,
                    symbol: model.kindFilter.symbol
                ) {
                    model.kindFilter = .all
                }
            }

            if let folder = model.folderFilter {
                FilterChip(
                    title: URL(fileURLWithPath: folder).lastPathComponent,
                    symbol: "folder"
                ) {
                    model.folderFilter = nil
                }
            }

            Spacer()
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(.bar)
    }

    // MARK: - Welcome

    @ViewBuilder
    private var welcome: some View {
        if model.isLoadingStatus && model.status == nil {
            ProgressView("Opening index…")
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if !model.hasIndex {
            ContentUnavailableView {
                Label("Add a folder to search", systemImage: "folder.badge.plus")
            } description: {
                Text(
                    "Findside reads the folder you choose and builds a local index. "
                        + "Nothing leaves this Mac."
                )
            } actions: {
                Button("Choose Folder…") {
                    model.chooseFolder()
                }
                .buttonStyle(.borderedProminent)

                if let error = model.statusError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(.red)
                }
            }
        } else {
            ContentUnavailableView {
                Label("Search your files", systemImage: "magnifyingglass")
            } description: {
                VStack(spacing: 5) {
                    Text("Filenames and contents are searched together.")
                    if let status = model.status {
                        Text(
                            "\(status.files.indexed.formatted()) files across "
                                + "\(model.folders.count) \(model.folders.count == 1 ? "folder" : "folders")."
                        )
                        .foregroundStyle(.tertiary)
                    }
                }
            }
        }
    }

    // MARK: - Toolbar

    @ToolbarContentBuilder
    private var toolbarContent: some ToolbarContent {
        ToolbarItem(placement: .primaryAction) {
            Button {
                model.chooseFolder()
            } label: {
                Label("Index Folder", systemImage: "folder.badge.plus")
            }
            .help("Add a folder to the index (⇧⌘O)")
        }

        ToolbarItem {
            Button {
                model.reindexAllFoldersInBackground()
            } label: {
                Label("Reindex", systemImage: "arrow.clockwise")
            }
            .help("Re-index all added folders (incremental; skips unchanged and problem files)")
            .disabled(
                !model.canReindex
                    || model.isReindexing
                    || model.hasActiveIndexing
            )
        }

        ToolbarItem {
            Menu {
                Picker("Kind", selection: $model.kindFilter) {
                    ForEach(KindFilter.allCases) { filter in
                        Label(filter.title, systemImage: filter.symbol)
                            .tag(filter)
                    }
                }
                .pickerStyle(.inline)

                if model.kindFilter != .all || model.folderFilter != nil {
                    Divider()
                    Button("Clear Filters") {
                        model.kindFilter = .all
                        model.folderFilter = nil
                    }
                }
            } label: {
                Label(
                    model.kindFilter == .all ? "Filter" : model.kindFilter.title,
                    systemImage: "line.3.horizontal.decrease.circle"
                )
            }
            .help("Filter results by kind")
        }
    }

    // MARK: - Bottom bar

    private var resultBar: some View {
        HStack(spacing: 8) {
            if model.isSearching {
                ProgressView()
                    .controlSize(.small)
            }

            if model.isReindexing {
                ProgressView()
                    .controlSize(.small)
                Text("Reindexing…")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            }

            if model.indexingFolders.count > 1 {
                Menu {
                    ForEach(model.indexingFolders) { state in
                        Button {
                            model.showIndexing(folderPath: state.folder.path)
                        } label: {
                            let status: String = switch state.phase {
                            case .running: "indexing"
                            case .paused: "paused"
                            case .finished: "done"
                            case .failed: "failed"
                            case .cancelled: "stopped"
                            }
                            Text("\(state.folder.lastPathComponent) · \(status)")
                        }
                    }
                } label: {
                    Text(
                        model.activeIndexingCount > 1
                            ? "\(model.activeIndexingCount) folders indexing"
                            : "\(model.indexingFolders.count) folders"
                    )
                    .font(.caption)
                }
                .controlSize(.small)
            }

            if let indexing = model.indexing {
                ProgressView(value: indexing.phase.isRunning ? indexing.fraction : 1)
                    .progressViewStyle(.linear)
                    .frame(width: 90)
                Text(indexing.title + (indexing.total > 0 ? " · \(indexing.done)/\(indexing.total)" : ""))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                if let done = indexing.subDone,
                    let total = indexing.subTotal,
                    total > 0
                {
                    let unit = indexing.subUnit ?? "step"
                    Text("· \(unit) \(done)/\(total)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.tertiary)
                        .lineLimit(1)
                }
                if let remaining = indexing.remainingLabel {
                    Text(remaining).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                }
                if indexing.excluded > 0, !indexing.phase.isRunning {
                    Text("· \(indexing.excluded) excluded")
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }
                if indexing.phase.isRunning {
                    Button("Pause") { model.pauseIndexing() }.controlSize(.small)
                } else if indexing.phase.isPaused {
                    Button("Resume") { model.resumeIndexing() }.controlSize(.small)
                    Button("Dismiss") { model.dismissIndexing() }.controlSize(.small)
                } else {
                    Button("Dismiss") { model.dismissIndexing() }.controlSize(.small)
                }
            }

            if model.hasSearchText, model.searchError == nil {
                Text(
                    "\(model.hits.count.formatted()) "
                        + (model.hits.count == 1 ? "result" : "results")
                )
                .font(.caption)
                .foregroundStyle(.secondary)

                if model.elapsedMs > 0 {
                    Text("· \(model.elapsedMs) ms")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.tertiary)
                }

                if let note = model.liveTextNote {
                    Label("Partial text search", systemImage: "exclamationmark.triangle")
                        .font(.caption)
                        .foregroundStyle(.orange)
                        .help(note)
                }
            } else if let status = model.status {
                Text(
                    "\(status.files.indexed.formatted()) of "
                        + "\(status.files.total.formatted()) files indexed"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }

            Spacer()

            if model.selectedHit != nil {
                if model.selectedHit?.isTimedMedia == true {
                    Button("Play") { model.playSelected() }
                        .controlSize(.small)
                }
                Button("Open") { model.openSelected() }
                    .controlSize(.small)
                Button("Reveal") { model.revealSelected() }
                    .controlSize(.small)
            } else if model.hasSearchText {
                Text("Double-click a result to open")
                    .font(.caption)
                    .foregroundStyle(.tertiary)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(.bar)
        .overlay(alignment: .top) { Divider() }
    }
}
