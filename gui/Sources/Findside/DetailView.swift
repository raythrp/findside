import FindsideCore
import SwiftUI

struct DetailView: View {
    @ObservedObject var model: AppModel
    @FocusState private var searchFieldFocused: Bool

    var body: some View {
        content
            .frame(minWidth: 540, maxWidth: .infinity, maxHeight: .infinity)
            .navigationTitle(currentScopeName)
            .navigationSubtitle(currentScopeSubtitle)
            .searchable(
                text: $model.query,
                placement: .toolbar,
                prompt: "Search in \(currentScopeName)"
            )
            .searchFocused($searchFieldFocused)
            .searchSuggestions { searchSuggestionContent }
            .onChange(of: model.searchFocusRequest) { _, _ in
                searchFieldFocused = true
            }
            .toolbar { toolbarContent }
            // Keep active filters in a persistent strip directly beneath the
            // toolbar; result-state changes cannot recenter or displace them.
            .safeAreaInset(edge: .top, spacing: 0) { scopeInset }
            .safeAreaInset(edge: .bottom, spacing: 0) { resultBar }
            .sheet(item: $model.activeSheet) { sheet in
                switch sheet {
                case .problems:
                    ProblemsSheet(model: model)
                case .reportProblem:
                    ReportProblemSheet(model: model)
                case .pdf(let page):
                    PDFPageSheet(document: page)
                case .player(let player):
                    PlayerView(title: player.title, url: player.url, start: player.start)
                case .indexing:
                    IndexingSheet(model: model)
                }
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
            } actions: {
                Button("Retry") {
                    Task { await model.retryEngine() }
                }
            }
        } else if model.hasSearchText || hasFilter {
            searchResults
        } else {
            welcome
        }
    }

    private var hasFilter: Bool {
        model.kindFilter != .all || model.folderFilter != nil
    }

    private var currentScopeName: String {
        if let folder = model.folderFilter {
            return URL(fileURLWithPath: folder).lastPathComponent
        }
        return "All Files"
    }

    private var currentScopeSubtitle: String {
        var parts: [String] = []
        if let folder = model.folderFilter {
            parts.append(folder)
        }
        if model.kindFilter != .all {
            parts.append(model.kindFilter.title)
        }
        let count = model.hits.count
        if model.hasSearchText {
            parts.append("\(count.formatted()) \(count == 1 ? "result" : "results")")
        }
        return parts.joined(separator: " · ")
    }

    // MARK: - Search results

    @ViewBuilder
    private var scopeInset: some View {
        if hasFilter {
            VStack(spacing: 0) {
                scopeBar
                    .frame(maxWidth: .infinity, alignment: .leading)
                Divider()
            }
        }
    }

    private var searchResults: some View {
        VStack(spacing: 0) {
            if let note = model.liveTextNote {
                partialResultsBanner(
                    note,
                    scannedBytes: model.liveTextScannedBytes,
                    candidates: model.liveTextCandidates
                )
                Divider()
            }

            if let error = model.searchError {
                ContentUnavailableView {
                    Label("Search failed", systemImage: "exclamationmark.magnifyingglass")
                } description: {
                    Text(error)
                } actions: {
                    Button("Retry") { model.scheduleSearch(delay: .zero) }
                    if hasFilter {
                        Button("Clear Filters") { model.clearFilters() }
                    }
                }
            } else if model.hits.isEmpty {
                if model.isSearching {
                    ProgressView("Searching…")
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if !model.hasSearchText {
                    ContentUnavailableView {
                        Label("No files in scope", systemImage: "folder")
                    } description: {
                        Text("Clear filters to search everything.")
                    } actions: {
                        Button("Clear Filters") { model.clearFilters() }
                    }
                } else if hasFilter {
                    ContentUnavailableView {
                        Label("No matching files", systemImage: "magnifyingglass")
                    } description: {
                        Text("No matching files in \(currentScopeName). Remove a filter or clear filters.")
                    } actions: {
                        Button("Clear Filters") { model.clearFilters() }
                        Button("Search in All Files") { model.clearFilters() }
                    }
                } else {
                    ContentUnavailableView {
                        Label("No matching files", systemImage: "magnifyingglass")
                    } description: {
                        Text("Nothing in indexed content matches \(model.query). Check spelling or reindex if files changed.")
                    } actions: {
                        Button("Retry") { model.scheduleSearch(delay: .zero) }
                        Button("Clear Query") { model.query = "" }
                        Button("Reindex Folders") { model.reindexAllFoldersInBackground() }
                        Button("Search Syntax") {
                            model.alert = AlertState(
                                title: "Search syntax",
                                message: "Use name:, type:pdf, type:office, type:media, after:2025-01-01, before:2025-12-31, folder:Projects, \"exact phrase\", prefix*, and -exclusion."
                            )
                        }
                    }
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
                                    model.showQuickLook(for: hit)
                                }
                                Button("Open in Default App") { model.open(hit) }
                                Button("Show in Finder") { model.reveal(hit) }
                                Divider()
                                Button("Copy Path") { copyToPasteboard(hit.path) }
                                if let location = hit.sourceLocation, !location.isEmpty {
                                    Button("Copy Source Location") { copyToPasteboard(location) }
                                }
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
                .onKeyPress(.space, phases: .down) { _ in
                    guard model.activeSheet == nil, model.pendingFolderRemoval == nil else { return .ignored }
                    model.toggleQuickLook()
                    return .handled
                }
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

    private func copyToPasteboard(_ value: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
    }

    private func partialResultsBanner(
        _ note: String,
        scannedBytes: Int64?,
        candidates: Int?
    ) -> some View {
        HStack(alignment: .top, spacing: FindsideSpacing.medium - 2) {
            Image(systemName: "exclamationmark.triangle")
                .foregroundStyle(.orange)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: FindsideSpacing.xSmall - 1) {
                Text("Partial results")
                    .font(FindsideTypeScale.result)
                Text(note)
                    .font(FindsideTypeScale.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
                if scannedBytes != nil || candidates != nil {
                    HStack(spacing: FindsideSpacing.medium) {
                        if let scannedBytes {
                            Text(
                                "\(ByteCountFormatter.string(fromByteCount: scannedBytes, countStyle: .file)) scanned"
                            )
                        }
                        if let candidates {
                            Text("\(candidates.formatted()) candidate \(candidates == 1 ? "file" : "files") checked")
                        }
                    }
                    .font(FindsideTypeScale.monospacedCaption)
                    .foregroundStyle(.tertiary)
                }
            }
            Spacer(minLength: FindsideSpacing.small)
            HStack(spacing: FindsideSpacing.xSmall) {
                Button("Retry") { model.scheduleSearch(delay: .zero) }
                Button("Scan Deeper") { model.retryPartialResults() }
            }
            .controlSize(.small)
        }
        .padding(.horizontal, FindsideSpacing.medium + 2)
        .padding(.vertical, FindsideSpacing.small)
        .background(Color.orange.opacity(0.08))
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private var searchSuggestionContent: some View {
        Label("Filename match", systemImage: KindAppearance.symbol(for: "text"))
            .searchCompletion("name:invoice")
        Label("PDF", systemImage: KindAppearance.symbol(for: "pdf"))
            .searchCompletion("type:pdf invoice")
        Label("Exact phrase", systemImage: "quote.opening")
            .searchCompletion("\"exact phrase\"")
        Label("Prefix", systemImage: "text.append")
            .searchCompletion("invoic*")
        Label("Exclude draft", systemImage: "minus.circle")
            .searchCompletion("invoice -draft")
        Label("After date", systemImage: "calendar")
            .searchCompletion("after:2025-01-01 invoice")
        Label("Folder", systemImage: "folder")
            .searchCompletion("folder:Projects invoice")
    }

    private func playTitle(for hit: SearchHit) -> String {
        guard let start = hit.start else { return "Play" }
        return "Play from \(TimeFormat.label(start))"
    }

    private var scopeBar: some View {
        HStack(spacing: FindsideSpacing.small) {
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
        .padding(.horizontal, FindsideSpacing.medium)
        .padding(.vertical, FindsideSpacing.small)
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
                Button("Index Folder…") {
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
                Label("Index Folder…", systemImage: "folder.badge.plus")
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
                    Button("Clear Filters") { model.clearFilters() }
                }
            } label: {
                Label("Filter", systemImage: "line.3.horizontal.decrease.circle")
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
                Button("Details") { model.activeSheet = .indexing }
                    .controlSize(.small)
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

                if model.canLoadMoreResults {
                    Button("Show More Results") { model.loadMoreResults() }
                        .controlSize(.small)
                }

                if let note = model.liveTextNote {
                    Label("Partial results", systemImage: "exclamationmark.triangle")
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
