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
        KindAppearance.symbol(for: rawValue)
    }

    /// Value understood by the engine's `type:` filter, or nil for no filter.
    var queryValue: String? {
        self == .all ? nil : rawValue
    }
}

struct IndexingState: Identifiable {
    enum Phase: Equatable {
        case running
        case paused
        case finished
        case failed(String)
        case cancelled

        var isRunning: Bool { self == .running }
        var isPaused: Bool { self == .paused }
    }

    let id = UUID()
    let folder: URL
    var phase: Phase = .running
    /// Set for an explicit Retry pass over problem rows; nil for a normal pass.
    var retry: ProblemRetry?
    let startedAt = Date()
    var total = 0
    var done = 0
    var currentPath: String?
    var subDone: Int?
    var subTotal: Int?
    var subUnit: String?
    var indexed = 0
    var unchanged = 0
    var skipped = 0
    var errors = 0
    var placeholders = 0
    var removed = 0
    var excluded = 0
    var discovered = 0
    var segments = 0
    var chars = 0
    var durationMs = 0
    var warnings: [String] = []

    var fraction: Double {
        guard total > 0 else { return 0 }
        return min(1, Double(done) / Double(total))
    }

    var remainingSeconds: Int? {
        guard phase == .running, done > 0, total > done else { return nil }
        let elapsed = Date().timeIntervalSince(startedAt)
        guard elapsed > 0.2 else { return nil }
        let secondsPerFile = elapsed / Double(done)
        return max(1, Int((secondsPerFile * Double(total - done)).rounded()))
    }

    var remainingLabel: String? {
        guard let seconds = remainingSeconds else { return nil }
        if seconds < 60 { return "~\(seconds)s left" }
        let minutes = seconds / 60
        let rest = seconds % 60
        return rest == 0 ? "~\(minutes)m left" : "~\(minutes)m \(rest)s left"
    }

    var title: String {
        let action = retry == nil ? "Indexing" : "Retrying"
        return switch phase {
        case .running: "\(action) \(folder.lastPathComponent)"
        case .paused: "Paused \(action.lowercased()) \(folder.lastPathComponent)"
        case .finished: "Finished \(action.lowercased()) \(folder.lastPathComponent)"
        case .failed: retry == nil ? "Indexing failed" : "Retry failed"
        case .cancelled: retry == nil ? "Indexing cancelled" : "Retry cancelled"
        }
    }
}

struct AlertState: Identifiable {
    let id = UUID()
    let title: String
    let message: String
}

struct DocumentPageState: Identifiable {
    let id = UUID()
    let url: URL
    let title: String
    let pageNumber: Int
}

/// The single modal sheet presented by the main window.
enum FindsideSheet: Identifiable {
    case problems
    case reportProblem
    case pdf(DocumentPageState)
    case player(PlayerState)
    case indexing

    var id: String {
        switch self {
        case .problems: "problems"
        case .reportProblem: "report-problem"
        case .pdf(let document): "pdf-\(document.id.uuidString)"
        case .player(let player): "player-\(player.url.absoluteString)"
        case .indexing: "indexing"
        }
    }
}

@MainActor
final class AppModel: ObservableObject {
    @Published var query = "" {
        didSet {
            resultLimit = AppModel.pageSize
            scheduleSearch()
        }
    }

    @Published var kindFilter: KindFilter = .all {
        didSet {
            resultLimit = AppModel.pageSize
            scheduleSearch()
        }
    }

    /// Absolute path of the indexed folder to narrow to, or nil for all.
    @Published var folderFilter: String? {
        didSet {
            resultLimit = AppModel.pageSize
            scheduleSearch()
        }
    }

    @Published var selection: SearchHit.ID?
    @Published var activeSheet: FindsideSheet?
    @Published var searchFocusRequest = 0
    @Published var showInspector = false
    /// The folder currently shown in the indexing progress UI. Other folders
    /// can keep indexing in the background.
    @Published private(set) var indexing: IndexingState?
    @Published var alert: AlertState?

    /// Folder awaiting confirmation for permanent removal. No deletion until confirmed.
    @Published var pendingFolderRemoval: FolderInfo?
    @Published var pendingAppReset = false

    @Published private(set) var hits: [SearchHit] = []
    @Published private(set) var isSearching = false
    @Published private(set) var searchError: String?
    @Published private(set) var elapsedMs = 0
    @Published private(set) var resultLimit = AppModel.pageSize
    @Published private(set) var liveTextScannedBytes: Int64?
    @Published private(set) var liveTextCandidates: Int?
    /// Set when live plain-text search hit its walk/byte/time budget. The
    /// result list is still usable, but it may be missing matches.
    @Published private(set) var liveTextNote: String?
    @Published private(set) var status: StatusResponse?
    @Published private(set) var statusError: String?
    @Published private(set) var isLoadingStatus = false
    /// Silent background re-index of already-added folders on app reopen.
    @Published private(set) var isReindexing = false

    /// First-open onboarding carousel. Once finished it can't be backed into.
    @Published var hasCompletedOnboarding: Bool
    @Published var autoIndexOnReopen: Bool
    /// App-level exclusion globs, in addition to each folder's `.findsideignore`.
    @Published private(set) var excludePatterns: [String]
    /// Raw editor text, kept separately so blank lines and comments are not
    /// collapsed while the user is typing.
    @Published var excludePatternsText: String
    @Published var onboardingStep = 0
    @Published var onboardingSelectedFolders: [URL] = []
    @Published var onboardingEstimate: OnboardingEstimate?
    @Published var isEstimatingOnboarding = false

    static let onboardingCompletedKey = "hasCompletedOnboarding"
    static let autoIndexOnReopenKey = "autoIndexOnReopen"
    static let excludePatternsKey = "excludePatterns"
    static let defaultExcludePatterns = [
        "node_modules/", "target/", "dist/", "DerivedData/", ".git/", ".build/",
    ]

    private(set) var engine: Engine?
    private(set) var persistentEngine: PersistentEngine?
    @Published private(set) var engineError: String?

    private var searchTask: Task<Void, Never>?
    /// One force-press can emit several pressure-stage-2 events; trigger once.
    private var forceClickTriggered = false
    /// Per-folder indexing; adding/removing other folders doesn't cancel these.
    private var indexTasks: [String: Task<Void, Never>] = [:]
    /// All per-folder states, including folders not currently displayed.
    private var indexingStates: [String: IndexingState] = [:]
    private var displayedIndexingKey: String?
    /// Identifies the current run for a folder so a cancelled run can't clear a
    /// newer resume of the same folder.
    private var indexRuns: [String: UUID] = [:]
    /// Silent background re-index task; cancelled by user-initiated indexing.
    private var reindexTask: Task<Void, Never>?
    private var searchGeneration = 0
    private(set) var didStart = false
    private var pressureMonitor: Any?

    init() {
        let defaults = UserDefaults.standard
        hasCompletedOnboarding = defaults.bool(forKey: Self.onboardingCompletedKey)
        autoIndexOnReopen = defaults.object(forKey: Self.autoIndexOnReopenKey) == nil ? true : defaults.bool(forKey: Self.autoIndexOnReopenKey)
        let storedPatterns = defaults.stringArray(forKey: Self.excludePatternsKey) ?? []
        excludePatterns = storedPatterns
        excludePatternsText = storedPatterns.joined(separator: "\n")

        var startupError: String?
        do {
            engine = try Engine()
        } catch {
            engine = nil
            startupError = error.localizedDescription
        }
        engineError = startupError
        persistentEngine = nil
        if let cliURL = engine?.cliURL ?? Engine.locateCLI() {
            let dbPath = ProcessInfo.processInfo.environment["FINDSIDE_DB"]
            persistentEngine = try? PersistentEngine(cliURL: cliURL, dbPath: dbPath)
        }
    }

    /// Retry engine discovery + startup after installation or a launch error.
    func retryEngine() async {
        do {
            engine = try Engine()
        } catch {
            engineError = error.localizedDescription
            return
        }

        let cliURL = engine?.cliURL ?? Engine.locateCLI()
        let dbPath = ProcessInfo.processInfo.environment["FINDSIDE_DB"]
        await persistentEngine?.terminate()
        persistentEngine = nil
        if let cliURL {
            do {
                persistentEngine = try PersistentEngine(cliURL: cliURL, dbPath: dbPath)
            } catch {
                engineError = error.localizedDescription
                return
            }
        }

        engineError = nil
        await refreshStatus()
        scheduleSearch(delay: .zero)
    }

    /// Start the persistent daemon if it isn't running. Used after reset.
    private func startPersistentEngine() {
        guard let cliURL = engine?.cliURL ?? Engine.locateCLI() else {
            persistentEngine = nil
            return
        }
        let dbPath = ProcessInfo.processInfo.environment["FINDSIDE_DB"]
        persistentEngine = try? PersistentEngine(cliURL: cliURL, dbPath: dbPath)
    }

    var hasActiveIndexing: Bool {
        indexingStates.values.contains { $0.phase.isRunning }
    }

    var activeIndexingCount: Int {
        indexingStates.values.filter { $0.phase.isRunning }.count
    }

    var indexingFolders: [IndexingState] {
        indexingStates.values.sorted { $0.folder.path < $1.folder.path }
    }

    /// True while an explicit Retry pass is still running.
    var isRetryingProblems: Bool {
        indexingStates.values.contains { $0.retry != nil && $0.phase.isRunning }
    }

    /// Problems currently loaded from `status`, split by kind.
    var problemRows: [Problem] {
        status?.problems ?? []
    }

    var failedProblemCount: Int {
        problemRows.count { $0.status == "error" }
    }

    var skippedProblemCount: Int {
        problemRows.count { $0.status == "skipped" }
    }

    /// Switch the progress bar to another folder indexing in the background.
    func showIndexing(folderPath: String) {
        let key = URL(fileURLWithPath: folderPath).standardizedFileURL.path
        guard let state = indexingStates[key] else { return }
        displayedIndexingKey = key
        indexing = state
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

    /// Kept as a read-only view into `activeSheet` for keyboard + commands.
    var player: PlayerState? {
        if case .player(let player) = activeSheet { return player }
        return nil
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
        installDeepClickMonitor()
        await refreshStatus()
        if autoIndexOnReopen { reindexAllFoldersInBackground() }
    }

    /// Finder-style Force Click / deep click previews the selected result.
    /// A local monitor works without a full-screen overlay stealing the
    /// List's normal single-click selection.
    private func installDeepClickMonitor() {
        guard pressureMonitor == nil else { return }
        pressureMonitor = NSEvent.addLocalMonitorForEvents(matching: .pressure) {
            [weak self] event in
            guard let self else { return event }
            if event.stage >= 2 {
                let shouldTrigger = !forceClickTriggered
                forceClickTriggered = true
                if shouldTrigger {
                    Task { @MainActor in
                        self.handleDeepClick()
                    }
                }
            } else {
                forceClickTriggered = false
            }
            return event
        }
    }

    private func handleDeepClick() {
        guard activeSheet == nil, pendingFolderRemoval == nil else { return }
        guard selectedHit != nil else { return }
        showQuickLook()
    }

    // MARK: - Onboarding

    func chooseOnboardingFolders() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = true
        panel.prompt = "Select"
        panel.message = "Choose folders to index."
        if panel.runModal() == .OK {
            onboardingSelectedFolders.append(contentsOf: panel.urls)
            var seen = Set<String>()
            onboardingSelectedFolders = onboardingSelectedFolders.filter { seen.insert($0.path).inserted }
        }
    }

    func addSuggestedOnboardingFolder(_ url: URL) {
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        if !onboardingSelectedFolders.contains(url) { onboardingSelectedFolders.append(url) }
    }

    func removeOnboardingFolder(_ url: URL) {
        onboardingSelectedFolders.removeAll { $0 == url }
    }

    func onboardingBack() { onboardingStep = max(0, onboardingStep - 1) }

    func onboardingNext() {
        onboardingStep = min(2, onboardingStep + 1)
        if onboardingStep == 1 { Task { await estimateOnboarding() } }
    }

    func estimateOnboarding() async {
        guard let engine, !onboardingSelectedFolders.isEmpty else { return }
        isEstimatingOnboarding = true
        defer { isEstimatingOnboarding = false }
        do {
            onboardingEstimate = try await engine.estimateOnboarding(
                urls: onboardingSelectedFolders,
                excludePatterns: excludePatterns
            )
        } catch {
            onboardingEstimate = nil
            alert = AlertState(title: "Could not estimate", message: error.localizedDescription)
        }
    }

    /// Finish onboarding and start background indexing. Cannot go back.
    func finishOnboarding() {
        hasCompletedOnboarding = true
        UserDefaults.standard.set(true, forKey: Self.onboardingCompletedKey)
        onboardingStep = 2

        let folders = onboardingSelectedFolders
        for folder in folders {
            beginIndexing(folder: folder)
        }
        reindexAllFoldersInBackground()
    }

    // MARK: - Search

    static let pageSize = 250
    private static let maxScanBudgetMultiplier = 4

    var canLoadMoreResults: Bool {
        hasSearchText && !isSearching && searchError == nil && hits.count >= resultLimit
    }

    func clearFilters() {
        kindFilter = .all
        folderFilter = nil
    }

    func loadMoreResults() {
        resultLimit += Self.pageSize
        scheduleSearch(delay: .zero)
    }

    func retryPartialResults() {
        scheduleSearch(delay: .zero, scanBudgetMultiplier: Self.maxScanBudgetMultiplier)
    }

    func scheduleSearch(
        delay: Duration = .milliseconds(180),
        scanBudgetMultiplier: Int = 1
    ) {
        searchGeneration += 1
        let generation = searchGeneration
        searchTask?.cancel()

        guard hasSearchText else {
            hits = []
            isSearching = false
            searchError = nil
            elapsedMs = 0
            liveTextNote = nil
            liveTextScannedBytes = nil
            liveTextCandidates = nil
            return
        }
        guard engine != nil || persistentEngine != nil else {
            hits = []
            searchError = engineError
            return
        }

        let composed = composedQuery
        isSearching = true
        searchError = nil
        liveTextNote = nil
        liveTextScannedBytes = nil
        liveTextCandidates = nil

        searchTask = Task { [weak self] in
            if delay > .zero {
                try? await Task.sleep(for: delay)
            }
            guard !Task.isCancelled else { return }

            do {
                guard let self else { return }
                let response = try await self.performSearch(
                    composed,
                    scanBudgetMultiplier: scanBudgetMultiplier
                )
                guard !Task.isCancelled, generation == self.searchGeneration else {
                    return
                }
                hits = response.results
                elapsedMs = response.elapsedMs
                liveTextNote = response.liveTextPartial == true
                    ? (response.liveTextNote ?? "Plain-text search was partial.")
                    : nil
                liveTextScannedBytes = response.liveTextScannedBytes
                liveTextCandidates = response.liveTextCandidates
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
                liveTextNote = nil
                liveTextScannedBytes = nil
                liveTextCandidates = nil
            }
        }
    }

    // MARK: - Status

    private func performSearch(
        _ composed: String,
        scanBudgetMultiplier: Int = 1
    ) async throws -> SearchResponse {
        let scanBudgetMultiplier = min(max(1, scanBudgetMultiplier), Self.maxScanBudgetMultiplier)
        if let persistentEngine {
            do {
                return try await persistentEngine.search(
                    composed,
                    limit: resultLimit,
                    excludePatterns: excludePatterns,
                    scanBudgetMultiplier: scanBudgetMultiplier
                )
            } catch {
                if Task.isCancelled { throw CancellationError() }
                // The daemon may have exited; the one-shot CLI still works.
                if let engine {
                    return try await engine.search(
                        composed, limit: resultLimit, excludePatterns: excludePatterns)
                }
                throw error
            }
        }
        guard let engine else {
            throw EngineError(engineError ?? "The findside engine is unavailable.")
        }
        return try await engine.search(
            composed, limit: resultLimit, excludePatterns: excludePatterns)
    }

    private func performStatus() async throws -> StatusResponse {
        if let persistentEngine {
            do {
                return try await persistentEngine.status(excludePatterns: excludePatterns)
            } catch {
                if Task.isCancelled { throw CancellationError() }
                if let engine {
                    return try await engine.status(excludePatterns: excludePatterns)
                }
                throw error
            }
        }
        guard let engine else {
            throw EngineError(engineError ?? "The findside engine is unavailable.")
        }
        return try await engine.status(excludePatterns: excludePatterns)
    }

    func refreshStatus() async {
        guard engine != nil || persistentEngine != nil else { return }
        isLoadingStatus = true
        defer { isLoadingStatus = false }
        do {
            let response = try await performStatus()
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
        activeSheet = .problems
        Task { await refreshStatus() }
    }

    // MARK: - Retry problems

    /// Start an explicit retry over every folder that still has matching
    /// problems. This is the only caller that sets a retry filter: the normal
    /// and background passes keep problem rows untouched.
    func retryProblems(_ retry: ProblemRetry) {
        guard engine != nil || persistentEngine != nil else {
            alert = AlertState(title: "Engine unavailable", message: engineError ?? "")
            return
        }
        guard !isLoadingStatus else { return }

        let matching = problemRows.filter { problem in
            switch retry {
            case .all: true
            case .failed: problem.status == "error"
            case .skipped: problem.status == "skipped"
            }
        }
        let folders = Set(matching.map(\.folder))
        guard !folders.isEmpty else {
            let message = switch retry {
            case .all: "There are no skipped or failed files in the index."
            case .failed: "There are no failed files in the index."
            case .skipped: "There are no skipped files in the index."
            }
            alert = AlertState(title: "Nothing to retry", message: message)
            return
        }

        var skippedBusy = false
        for folderPath in folders.sorted() {
            let folder = URL(fileURLWithPath: folderPath)
            let key = folder.standardizedFileURL.path
            if let state = indexingStates[key], state.phase.isRunning || state.phase.isPaused {
                skippedBusy = true
                continue
            }
            startRetry(folder: folder, retry: retry)
        }

        if skippedBusy {
            alert = AlertState(
                title: "Some folders are busy",
                message: "Retry started for the other folders. Finish or pause the current index run before retrying the rest."
            )
        }
    }

    /// Run one folder's retry pass, reusing the progress bar. A retry never
    /// prunes or marks the folder fully indexed; it only revisits problem rows.
    private func startRetry(folder: URL, retry: ProblemRetry) {
        let standardized = folder.standardizedFileURL
        let key = standardized.path

        var state = IndexingState(folder: standardized)
        state.retry = retry
        state.phase = .running
        indexingStates[key] = state
        displayedIndexingKey = key
        indexing = state
        startIndexTask(folder: standardized, key: key, retry: retry)
    }

    /// Re-index every added folder in the background on app reopen.
    ///
    /// Incremental only: no `--force`. Unchanged files (same size + nanosecond
    /// mtime + extractor version) are not re-extracted; new/changed files are.
    /// A lightweight reconciliation walk still detects new/deleted files.
    /// Silent: no Indexing sheet. Skipped while user-initiated indexing runs.
    func setAutoIndexOnReopen(_ enabled: Bool) {
        autoIndexOnReopen = enabled
        UserDefaults.standard.set(enabled, forKey: Self.autoIndexOnReopenKey)
    }

    /// Persist the editor text. Blank lines and `#` comments are ignored when
    /// matching, but are preserved in the editor. Changes apply on the next
    /// index pass.
    func setExcludePatternsText(_ text: String) {
        excludePatternsText = text
        let patterns = text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty && !$0.hasPrefix("#") }
        excludePatterns = patterns
        UserDefaults.standard.set(patterns, forKey: Self.excludePatternsKey)
    }

    /// Re-scan every folder so newly excluded paths are pruned immediately.
    func reindexAfterExclusionChange() {
        guard engine != nil || persistentEngine != nil else { return }
        guard !hasActiveIndexing else {
            alert = AlertState(
                title: "Indexing in progress",
                message: "Exclusions apply to the next run. Wait for the current indexing pass to finish, then reindex."
            )
            return
        }
        // An in-flight background pass reads the patterns per folder, so let it
        // finish rather than cancelling and starting a competing task.
        guard reindexTask == nil else { return }
        reindexAllFoldersInBackground()
    }

    func reindexAllFoldersInBackground() {
        guard engine != nil || persistentEngine != nil else { return }
        guard !hasActiveIndexing else { return }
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
                if hasActiveIndexing { break }

                do {
                    // No `force`: only changed/new files are re-extracted.
                    // `skipProblems`: files listed as problems are left as-is.
                    try await consumeIndex(
                        folder: folder,
                        skipProblems: true
                    ) { _ in }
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
    /// Open (creating when needed) this folder's `.findsideignore`. FSEvents
    /// reconciliation + watcher rescan picks up changes; explicit reindex can
    /// force immediate pruning if desired.
    func openFolderExclusions(_ folder: FolderInfo) {
        let root = URL(fileURLWithPath: folder.path)
        let url = root.appendingPathComponent(".findsideignore")
        do {
            if !FileManager.default.fileExists(atPath: url.path) {
                try Data().write(to: url)
            }
            if !NSWorkspace.shared.open(url) {
                throw EngineError("No application claimed `.findsideignore`.")
            }
        } catch {
            alert = AlertState(
                title: "Could not open folder exclusions",
                message: error.localizedDescription
            )
        }
    }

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
        guard let folder, engine != nil || persistentEngine != nil else {
            pendingFolderRemoval = nil
            return
        }
        let url = URL(fileURLWithPath: folder.path).standardizedFileURL
        let wasFiltered = folderFilter == folder.path
        let folderKey = url.path

        // Cancel ONLY this folder's work; leave other folders running.
        cancelFolderRun(folderKey, removeState: true)
        await persistentEngine?.cancelIndex(folder: url)

        pendingFolderRemoval = nil

        do {
            if let persistentEngine {
                do {
                    _ = try await persistentEngine.removeFolder(url: url)
                } catch {
                    if let engine {
                        _ = try await engine.removeFolder(url: url)
                    } else {
                        throw error
                    }
                }
            } else if let engine {
                _ = try await engine.removeFolder(url: url)
            }
            if wasFiltered { folderFilter = nil }
            await refreshStatus(); scheduleSearch(delay: .zero)
        } catch { alert = AlertState(title: "Could not remove folder", message: error.localizedDescription) }
    }

    /// Reset app + delete all local index data. Only after confirmation dialog.
    func confirmResetApp() async {
        reindexTask?.cancel(); reindexTask = nil; isReindexing = false
        for key in Array(indexTasks.keys) { cancelFolderRun(key, removeState: true) }
        indexingStates.removeAll()
        indexRuns.removeAll()
        displayedIndexingKey = nil
        indexing = nil
        pendingFolderRemoval = nil
        pendingAppReset = false

        // The daemon owns an open handle; stop it before deleting the database.
        if let persistentEngine { await persistentEngine.shutdown() }
        persistentEngine = nil

        do {
            let resetEngine: Engine
            if let engine {
                resetEngine = engine
            } else if let cliURL = Engine.locateCLI() {
                resetEngine = try Engine(cliURL: cliURL)
                engine = resetEngine
            } else {
                throw EngineError("The findside engine is unavailable.")
            }
            try await resetEngine.resetApp()
            startPersistentEngine()
            query = ""; kindFilter = .all; folderFilter = nil; selection = nil; activeSheet = nil
            hits = []; status = nil; foldersFilterClear(); onboardingSelectedFolders = []; onboardingStep = 0; onboardingEstimate = nil
            hasCompletedOnboarding = false
            UserDefaults.standard.removeObject(forKey: Self.onboardingCompletedKey)
            setAutoIndexOnReopen(true)
            activeSheet = nil
            await refreshStatus(); scheduleSearch(delay: .zero)
        } catch {
            startPersistentEngine()
            alert = AlertState(title: "Could not reset app", message: error.localizedDescription)
        }
    }

    func foldersFilterClear() {}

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
        guard engine != nil || persistentEngine != nil else {
            alert = AlertState(title: "Engine unavailable", message: engineError ?? "")
            return
        }

        let standardized = folder.standardizedFileURL
        let folderKey = standardized.path

        // Adding a folder doesn't cancel other folders. Drop stale completed
        // rows so the progress bar switches to the new run.
        let staleKeys = indexingStates.compactMap { key, state in
            key != folderKey && !state.phase.isRunning && !state.phase.isPaused ? key : nil
        }
        for key in staleKeys {
            indexingStates.removeValue(forKey: key)
        }

        var state = IndexingState(folder: standardized)
        state.phase = .running
        indexingStates[folderKey] = state
        displayedIndexingKey = folderKey
        indexing = state
        startIndexTask(folder: standardized, key: folderKey)
    }

    /// Run one folder through the persistent daemon, falling back to the
    /// one-shot CLI when the daemon is unavailable. Per-folder, so adding or
    /// removing a different folder never stops this run.
    private func consumeIndex(
        folder: URL,
        skipProblems: Bool,
        retry: ProblemRetry? = nil,
        onEvent: (IndexEvent) -> Void
    ) async throws {
        if let persistentEngine {
            do {
                for try await event in await persistentEngine.indexFolder(
                    folder: folder,
                    allowNetwork: false,
                    skipProblems: skipProblems,
                    excludePatterns: excludePatterns,
                    retry: retry
                ) {
                    if Task.isCancelled { throw CancellationError() }
                    onEvent(event)
                }
                if Task.isCancelled { throw CancellationError() }
                return
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                if Task.isCancelled { throw CancellationError() }
                // Fall through to the one-shot engine. Indexing is incremental,
                // so redoing any files is safe.
            }
        }

        guard let engine else {
            throw EngineError(engineError ?? "The findside engine is unavailable.")
        }
        for try await event in engine.index(
            folder: folder,
            allowNetwork: false,
            skipProblems: skipProblems,
            excludePatterns: excludePatterns,
            retry: retry
        ) {
            if Task.isCancelled { throw CancellationError() }
            onEvent(event)
        }
        if Task.isCancelled { throw CancellationError() }
    }

    private func startIndexTask(folder: URL, key: String, retry: ProblemRetry? = nil) {
        // Cancel and invalidate any previous run for this folder. Its completion
        // handler checks the run id and won't touch the new state.
        indexRuns[key] = nil
        indexTasks[key]?.cancel()
        indexTasks[key] = nil

        let runID = UUID()
        indexRuns[key] = runID
        indexTasks[key] = Task { [weak self] in
            guard let self else { return }
            do {
                try await consumeIndex(
                    folder: folder,
                    skipProblems: retry == nil,
                    retry: retry
                ) { event in
                    self.apply(event, folderKey: key)
                }
                self.finishIndexRun(
                    key: key,
                    runID: runID,
                    cancelled: Task.isCancelled
                )
            } catch is CancellationError {
                self.finishIndexRun(key: key, runID: runID, cancelled: true)
            } catch {
                if Task.isCancelled {
                    self.finishIndexRun(key: key, runID: runID, cancelled: true)
                } else {
                    self.failIndexRun(
                        key: key,
                        runID: runID,
                        message: error.localizedDescription
                    )
                }
            }
        }
    }

    private func cancelFolderRun(_ key: String, removeState: Bool) {
        indexRuns[key] = nil
        indexTasks[key]?.cancel()
        indexTasks[key] = nil

        if removeState {
            indexingStates.removeValue(forKey: key)
        }

        if displayedIndexingKey == key && indexingStates[key] == nil {
            displayedIndexingKey = nextDisplayedKey()
            indexing = displayedIndexingKey.flatMap { indexingStates[$0] }
        }
    }

    private func nextDisplayedKey() -> String? {
        if let active = indexingStates.first(where: { $0.value.phase.isRunning })?.key {
            return active
        }
        if let paused = indexingStates.first(where: { $0.value.phase.isPaused })?.key {
            return paused
        }
        return indexingStates.keys.sorted().first
    }

    private func finishIndexRun(key: String, runID: UUID, cancelled: Bool) {
        guard indexRuns[key] == runID else { return }
        indexRuns[key] = nil
        indexTasks[key] = nil

        if var state = indexingStates[key] {
            if cancelled {
                if state.phase.isRunning { state.phase = .cancelled }
            } else if state.phase.isRunning {
                state.phase = .finished
            }
            if displayedIndexingKey == key {
                indexingStates[key] = state
                indexing = state
            } else {
                // Don't accumulate invisible completed folders.
                indexingStates.removeValue(forKey: key)
            }
        }

        Task {
            await refreshStatus()
            scheduleSearch(delay: .zero)
        }
    }

    private func failIndexRun(key: String, runID: UUID, message: String) {
        guard indexRuns[key] == runID else { return }
        indexRuns[key] = nil
        indexTasks[key] = nil

        if var state = indexingStates[key] {
            state.phase = .failed(message)
            indexingStates[key] = state
            if displayedIndexingKey == key { indexing = state }
        }

        Task {
            await refreshStatus()
            scheduleSearch(delay: .zero)
        }
    }

    private func apply(_ event: IndexEvent, folderKey: String) {
        guard var state = indexingStates[folderKey] else { return }
        switch event.event {
        case "start", "discovered":
            state.phase = .running
            state.total = event.total ?? state.total
        case "file":
            // Resume re-emits unchanged files from `scan.files`. Never move
            // displayed progress backwards; progress only advances to total.
            let incoming = event.done ?? state.done
            state.done = max(state.done, incoming)
            state.total = event.total ?? state.total
            state.currentPath = event.path
            state.subDone = nil
            state.subTotal = nil
            state.subUnit = nil
        case "subProgress":
            state.subDone = event.done
            state.subTotal = event.total
            state.subUnit = event.unit ?? "step"
            if let path = event.path { state.currentPath = path }
        case "warning":
            if let message = event.message {
                let path = event.path ?? ""
                state.warnings.append(path.isEmpty ? message : "\(path): \(message)")
            }
        case "removed":
            state.removed += 1
        case "done":
            state.subDone = nil
            state.subTotal = nil
            state.subUnit = nil
            state.indexed = event.indexed ?? 0
            state.unchanged = event.unchanged ?? 0
            state.skipped = event.skipped ?? 0
            state.errors = event.errors ?? 0
            state.placeholders = event.placeholders ?? 0
            state.removed = event.removed ?? state.removed
            state.excluded = event.excluded ?? 0
            state.discovered = event.discovered ?? state.discovered
            state.segments = event.segments ?? 0
            state.chars = event.chars ?? 0
            state.durationMs = event.durationMs ?? 0
            state.phase = .finished
        default:
            break
        }
        indexingStates[folderKey] = state
        if displayedIndexingKey == folderKey { indexing = state }
    }

    /// Pause: stop currently running processing; committed files remain.
    /// Resume re-runs incrementally; unchanged files are skipped. Currently
    /// incomplete files are re-extracted; you can't freeze mid-file.
    func pauseIndexing() {
        guard let current = indexing, current.phase == .running,
            let key = displayedIndexingKey
        else { return }

        cancelFolderRun(key, removeState: false)
        var state = current
        state.phase = .paused
        indexingStates[key] = state
        indexing = state
    }

    func resumeIndexing() {
        guard let current = indexing, current.phase == .paused,
            let key = displayedIndexingKey,
            engine != nil || persistentEngine != nil
        else { return }

        var resumed = current
        resumed.phase = .running
        indexingStates[key] = resumed
        indexing = resumed

        // Preserve done/total. Incremental only (no force); unchanged/problem
        // skipped; can't freeze mid-file. A paused retry resumes as a retry.
        startIndexTask(folder: current.folder, key: key, retry: current.retry)
    }

    func cancelIndexing() { pauseIndexing() }

    func dismissIndexing() {
        guard let key = displayedIndexingKey else {
            indexing = nil
            return
        }
        if indexingStates[key]?.phase.isRunning == true {
            pauseIndexing()
        }
        cancelFolderRun(key, removeState: true)
        indexing = displayedIndexingKey.flatMap { indexingStates[$0] }
    }

    /// Finder-style Quick Look for selected file. Does not alter selection/open.
    func showQuickLook(for target: SearchHit? = nil) {
        guard activeSheet == nil else { return }
        guard let hit = target ?? selectedHit else { return }
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            alert = AlertState(
                title: "File not found",
                message: "\(hit.path) has moved or been deleted since it was indexed."
            )
            return
        }

        // Keep hit order; preview selected hit. One preview per file, even when
        // a timed-media file contributed several matching timestamps.
        var seen = Set<String>()
        let urls = hits.compactMap { hit -> URL? in
            let url = URL(fileURLWithPath: hit.path)
            guard FileManager.default.fileExists(atPath: url.path),
                  seen.insert(url.standardizedFileURL.path).inserted
            else { return nil }
            return url
        }
        let selectedPath = url.standardizedFileURL.path
        let index = urls.firstIndex(where: { $0.standardizedFileURL.path == selectedPath }) ?? 0
        QuickLookPresenter.shared.present(urls: urls.isEmpty ? [url] : urls, index: index)
    }

    /// Space toggles Quick Look; force-press calls `showQuickLook`, never hide.
    func toggleQuickLook() {
        if QuickLookPresenter.shared.isVisible {
            QuickLookPresenter.shared.hide()
            return
        }
        showQuickLook()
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

    /// Whether a matching rendered/native page can be opened in Findside.
    func canOpenPage(_ hit: SearchHit) -> Bool {
        hit.kind == "pdf" && SourceLocation.pageNumber(from: hit.sourceLocation) != nil
    }

    /// Open a PDF at matching `page N` in Findside's native PDFKit viewer.
    func openPage(_ hit: SearchHit) {
        guard canOpenPage(hit),
              let pageNumber = SourceLocation.pageNumber(from: hit.sourceLocation)
        else { return }
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            alert = AlertState(
                title: "File not found",
                message: "\(hit.path) has moved or been deleted since it was indexed."
            )
            return
        }
        activeSheet = .pdf(DocumentPageState(
            url: url,
            title: hit.name,
            pageNumber: pageNumber
        ))
    }

    func openPageSelected() {
        guard let hit = selectedHit else { return }
        openPage(hit)
    }

    func focusSearch() {
        NSApplication.shared.activate(ignoringOtherApps: true)
        let window = NSApplication.shared.keyWindow
            ?? NSApplication.shared.mainWindow
            ?? NSApplication.shared.windows.first(where: { $0.canBecomeKey })
        window?.makeKeyAndOrderFront(nil)
        searchFocusRequest += 1
    }

    /// Open at timestamp. Existing `play` uses AVKit and seeks near `start`.
    func openAtTimestamp(_ hit: SearchHit) {
        play(hit)
    }

    func openAtTimestampSelected() {
        guard let hit = selectedHit, hit.isTimedMedia else { return }
        play(hit)
    }

    /// Open in-app AVKit, seeking near `start`. `PlayerView` clamps to zero.
    func play(_ hit: SearchHit) {
        let url = URL(fileURLWithPath: hit.path)
        guard FileManager.default.fileExists(atPath: url.path) else {
            alert = AlertState(
                title: "File not found",
                message: "\(hit.path) has moved or been deleted since it was indexed."
            )
            return
        }
        activeSheet = .player(PlayerState(url: url, title: hit.name, start: hit.start))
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
