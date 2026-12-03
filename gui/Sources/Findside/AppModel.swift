import AppKit
import Combine
import FindsideCore
import Foundation

enum KindFilter: String, CaseIterable, Identifiable {
    case all
    case text
    case pdf
    case word
    case sheet
    case slides
    case image
    case audio
    case video

    var id: String { rawValue }

    var title: String {
        switch self {
        case .all: "All Kinds"
        case .text: "Text"
        case .pdf: "PDF"
        case .word: "Documents"
        case .sheet: "Spreadsheets"
        case .slides: "Presentations"
        case .image: "Images"
        case .audio: "Audio"
        case .video: "Video"
        }
    }

    var symbol: String {
        switch self {
        case .all: "square.grid.2x2"
        case .text: "doc.text"
        case .pdf: "doc.richtext"
        case .word: "doc.text.fill"
        case .sheet: "tablecells"
        case .slides: "rectangle.on.rectangle"
        case .image: "photo"
        case .audio: "waveform"
        case .video: "film"
        }
    }

    /// Value understood by the engine's `type:` filter, or nil for no filter.
    var queryValue: String? {
        self == .all ? nil : rawValue
    }
}

struct IndexingState: Identifiable {
    enum Phase: Equatable {
        case running
        case finished
        case failed(String)
        case cancelled

        var isRunning: Bool { self == .running }
    }

    let id = UUID()
    let folder: URL
    var phase: Phase = .running
    var total = 0
    var done = 0
    var currentPath: String?
    var indexed = 0
    var unchanged = 0
    var skipped = 0
    var errors = 0
    var placeholders = 0
    var removed = 0
    var discovered = 0
    var segments = 0
    var chars = 0
    var durationMs = 0
    var warnings: [String] = []

    var fraction: Double {
        guard total > 0 else { return 0 }
        return min(1, Double(done) / Double(total))
    }

    var title: String {
        switch phase {
        case .running: "Indexing \(folder.lastPathComponent)"
        case .finished: "Finished indexing \(folder.lastPathComponent)"
        case .failed: "Indexing failed"
        case .cancelled: "Indexing cancelled"
        }
    }
}

struct AlertState: Identifiable {
    let id = UUID()
    let title: String
    let message: String
}

@MainActor
final class AppModel: ObservableObject {
    @Published var query = "" {
        didSet { scheduleSearch() }
    }

    @Published var kindFilter: KindFilter = .all {
        didSet { scheduleSearch() }
    }

    /// Absolute path of the indexed folder to narrow to, or nil for all.
    @Published var folderFilter: String? {
        didSet { scheduleSearch() }
    }

    @Published var selection: SearchHit.ID?
    @Published var player: PlayerState?
    @Published var showingProblems = false
    @Published var indexing: IndexingState?
    @Published var alert: AlertState?

    /// Folder awaiting confirmation for permanent removal. No deletion until confirmed.
    @Published var pendingFolderRemoval: FolderInfo?

    @Published private(set) var hits: [SearchHit] = []
    @Published private(set) var isSearching = false
    @Published private(set) var searchError: String?
    @Published private(set) var elapsedMs = 0
    @Published private(set) var status: StatusResponse?
    @Published private(set) var statusError: String?
    @Published private(set) var isLoadingStatus = false
    /// Silent background re-index of already-added folders on app reopen.
    @Published private(set) var isReindexing = false

    let engine: Engine?
    let engineError: String?

    private var searchTask: Task<Void, Never>?
    private var indexTask: Task<Void, Never>?
    /// Silent background re-index task; cancelled by user-initiated indexing.
    private var reindexTask: Task<Void, Never>?
    private var searchGeneration = 0
    private var didStart = false

    init() {
        do {
            engine = try Engine()
            engineError = nil
        } catch {
            engine = nil
            engineError = error.localizedDescription
        }
    }

    var folders: [FolderInfo] {
        status?.folders ?? []
    }

    var problemCount: Int {
        status?.files.problemCount ?? 0
    }

    var hasIndex: Bool {
        status?.exists == true && !folders.isEmpty
    }

    /// Reindex is possible when at least one folder has been added.
    var canReindex: Bool {
        !folders.isEmpty
    }

    var selectedHit: SearchHit? {
        guard let selection else { return nil }
        return hits.first { $0.id == selection }
    }

    var hasSearchText: Bool {
        !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var composedQuery: String {
        var parts: [String] = []
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            parts.append(trimmed)
        }
        if let kind = kindFilter.queryValue {
            parts.append("type:\(kind)")
        }
        if let folder = folderFilter {
            // The engine's parser accepts quoted filter values, so paths with
            // spaces stay one token.
            parts.append("folder:\"\(folder)\"")
        }
        return parts.joined(separator: " ")
    }

    func start() async {
        guard !didStart else { return }
        didStart = true
        await refreshStatus()
        reindexAllFoldersInBackground()
    }

    // MARK: - Search

    func scheduleSearch(delay: Duration = .milliseconds(180)) {
        searchGeneration += 1
        let generation = searchGeneration
        searchTask?.cancel()

        guard hasSearchText else {
            hits = []
            isSearching = false
            searchError = nil
            elapsedMs = 0
            return
        }
        guard let engine else {
            hits = []
            searchError = engineError
            return
        }

        let composed = composedQuery
        isSearching = true
        searchError = nil

        searchTask = Task { [weak self] in
            if delay > .zero {
                try? await Task.sleep(for: delay)
            }
            guard !Task.isCancelled else { return }

            do {
                let response = try await engine.search(composed, limit: 250)
                guard !Task.isCancelled, let self, generation == self.searchGeneration else {
                    return
                }
                hits = response.results
                elapsedMs = response.elapsedMs
                isSearching = false
                searchError = nil
                if let selection, !hits.contains(where: { $0.id == selection }) {
                    self.selection = nil
                }
            } catch {
                guard !Task.isCancelled, let self, generation == searchGeneration else {
                    return
                }
                hits = []
                isSearching = false
                searchError = error.localizedDescription
            }
        }
    }

    // MARK: - Status

    func refreshStatus() async {
        guard let engine else { return }
        isLoadingStatus = true
        defer { isLoadingStatus = false }
        do {
            let response = try await engine.status()
            status = response
            statusError = nil
            if let folder = folderFilter,
                !response.folders.contains(where: { $0.path == folder })
            {
                folderFilter = nil
            }
        } catch {
            statusError = error.localizedDescription
        }
    }

    func showProblems() {
        showingProblems = true
        Task { await refreshStatus() }
    }

    /// Re-index every added folder in the background on app reopen.
    ///
    /// Incremental only: no `--force`. Unchanged files (same size + nanosecond
    /// mtime + extractor version) are not re-extracted; new/changed files are.
    /// A lightweight reconciliation walk still detects new/deleted files.
    /// Silent: no Indexing sheet. Skipped while user-initiated indexing runs.
    func reindexAllFoldersInBackground() {
        guard let engine else { return }
        guard indexing?.phase.isRunning != true, indexTask == nil else { return }
        guard reindexTask == nil else { return }

        // Snapshot after refreshStatus(); don't reindex transient state.
        let folders = folders.map { URL(fileURLWithPath: $0.path) }
        guard !folders.isEmpty else { return }

        reindexTask = Task { [weak self] in
            guard let self else { return }
            isReindexing = true

            for folder in folders {
                if Task.isCancelled { break }
                // Another reindex pass is pointless while user indexing runs.
                if indexing?.phase.isRunning == true { break }

                do {
                    // No `force`: only changed/new files are re-extracted.
                    // `skipProblems`: files listed as problems are left as-is.
                    for try await _ in engine.index(
                        folder: folder,
                        allowNetwork: false,
                        skipProblems: true
                    ) {
                        if Task.isCancelled { break }
                    }
                } catch {
                    // Background reindex stays silent; surface via status.
                }

                await refreshStatus()
                scheduleSearch(delay: .zero)
            }

            isReindexing = false
            reindexTask = nil
        }
    }

    func cancelBackgroundReindex() {
        reindexTask?.cancel()
        reindexTask = nil
        isReindexing = false
    }

    /// Request removal; does NOT delete. A confirmation popup must call
    /// `confirmRemoveFolderFromIndex()`.
    func requestRemoveFolderFromIndex(_ folder: FolderInfo) {
        pendingFolderRemoval = folder
    }

    func cancelRemoveFolderFromIndex() {
        pendingFolderRemoval = nil
    }

    func confirmRemoveFolderFromIndex(_ selected: FolderInfo? = nil) async {
        // `confirmationDialog` may clear `isPresented` before invoking the
        // button. Prefer the `presenting` value; don't rely solely on @Published.
        let folder = selected ?? pendingFolderRemoval
        guard let folder, let engine else {
            pendingFolderRemoval = nil
            return
        }
        let url = URL(fileURLWithPath: folder.path)
        let wasFiltered = folderFilter == folder.path

        // Stop background/user work so it can't write while we delete.
        reindexTask?.cancel()
        reindexTask = nil
        isReindexing = false
        indexTask?.cancel()
        indexTask = nil

        pendingFolderRemoval = nil

        do {
            _ = try await engine.removeFolder(url: url)
            if wasFiltered { folderFilter = nil }
            await refreshStatus()
            scheduleSearch(delay: .zero)
        } catch {
            alert = AlertState(
                title: "Could not remove folder",
                message: error.localizedDescription
            )
        }
    }

    // MARK: - Indexing

    func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Index"
        panel.message = "Choose a folder to add to the Findside index."
        panel.directoryURL = folders.first.map { URL(fileURLWithPath: $0.path) }
        guard panel.runModal() == .OK, let url = panel.url else { return }
        beginIndexing(folder: url)
    }

    func beginIndexing(folder: URL) {
        guard let engine else {
            alert = AlertState(title: "Engine unavailable", message: engineError ?? "")
            return
        }

        // User-initiated indexing takes precedence over background reindex.
        reindexTask?.cancel()
        reindexTask = nil
        isReindexing = false

        indexTask?.cancel()
        indexing = IndexingState(folder: folder)

        indexTask = Task { [weak self] in
            guard let self else { return }
            do {
                for try await event in engine.index(folder: folder, allowNetwork: false) {
                    if Task.isCancelled { break }
                    apply(event)
                }
                if Task.isCancelled {
                    await refreshStatus()
                    scheduleSearch(delay: .zero)
                    return
                }
                if indexing?.phase == .running {
                    indexing?.phase = .finished
                }
            } catch {
                if Task.isCancelled {
                    await refreshStatus()
                    scheduleSearch(delay: .zero)
                    return
                }
                indexing?.phase = .failed(error.localizedDescription)
            }

            await refreshStatus()
            scheduleSearch(delay: .zero)
        }
    }

    private func apply(_ event: IndexEvent) {
        guard var state = indexing else { return }
        switch event.event {
        case "discovered":
            state.total = event.total ?? state.total
        case "file":
            state.done = event.done ?? state.done
            state.total = event.total ?? state.total
            state.currentPath = event.path
        case "warning":
            if let message = event.message {
                let path = event.path ?? ""
                state.warnings.append(path.isEmpty ? message : "\(path): \(message)")
            }
        case "removed":
            state.removed += 1
        case "done":
            state.indexed = event.indexed ?? 0
            state.unchanged = event.unchanged ?? 0
            state.skipped = event.skipped ?? 0
            state.errors = event.errors ?? 0
            state.placeholders = event.placeholders ?? 0
            state.removed = event.removed ?? state.removed
            state.discovered = event.discovered ?? state.discovered
            state.segments = event.segments ?? 0
            state.chars = event.chars ?? 0
            state.durationMs = event.durationMs ?? 0
            state.phase = .finished
        default:
            break
        }
        indexing = state
    }

    func cancelIndexing() {
        indexTask?.cancel()
        indexTask = nil
        if var state = indexing, state.phase == .running {
            state.phase = .cancelled
            indexing = state
        }
    }

    func dismissIndexing() {
        if indexing?.phase == .running {
            cancelIndexing()
        }
        indexing = nil
    }

    /// Finder-style Quick Look for selected file. Does not alter selection/open.
    func toggleQuickLook() {
        guard player == nil else { return }
        guard let hit = selectedHit else { return }
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else { return }

        // Keep hit order; preview selected hit.
        let urls = hits.compactMap { hit -> URL? in
            let url = URL(fileURLWithPath: hit.path)
            return FileManager.default.fileExists(atPath: url.path) ? url : nil
        }
        let index = urls.firstIndex(of: url) ?? 0
        QuickLookPresenter.shared.toggle(urls: urls.isEmpty ? [url] : urls, index: index)
    }

    // MARK: - File actions

    func open(_ hit: SearchHit) {
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            alert = AlertState(
                title: "File not found",
                message: "\(hit.path) has moved or been deleted since it was indexed."
            )
            return
        }
        if !NSWorkspace.shared.open(url) {
            alert = AlertState(
                title: "Could not open file",
                message: "No application claimed \(url.lastPathComponent)."
            )
        }
    }

    /// Double-click / Play: timed media opens in-app at the matching moment.
    func openResult(_ hit: SearchHit) {
        if hit.isTimedMedia {
            play(hit)
        } else {
            open(hit)
        }
    }

    /// Open a result in the in-app AVKit player, seeking near the hit.
    func play(_ hit: SearchHit) {
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            alert = AlertState(
                title: "File not found",
                message: "\(hit.path) has moved or been deleted since it was indexed."
            )
            return
        }
        player = PlayerState(url: url, title: hit.name, start: hit.start)
    }

    func playSelected() {
        guard let hit = selectedHit else { return }
        play(hit)
    }

    func reveal(_ hit: SearchHit) {
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            alert = AlertState(
                title: "File not found",
                message: "\(hit.path) has moved or been deleted since it was indexed."
            )
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    func openSelected() {
        guard let hit = selectedHit else { return }
        open(hit)
    }

    func revealSelected() {
        guard let hit = selectedHit else { return }
        reveal(hit)
    }
}
