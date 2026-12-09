import Foundation

public struct RemovedFolderResult: Decodable, Sendable {
    public let removed: Bool
    public let files: Int
    public let segments: Int
    public let folder: String?

    enum CodingKeys: String, CodingKey {
        case removed
        case files
        case segments
        case folder
    }
}

public struct OnboardingEstimate: Decodable, Sendable {
    public let folders: Int
    public let files: Int
    public let bytes: Int64
    public let mediaSeconds: Double
    public let audioTracks: Int
    public let framesToOcr: Int
    public let skippedProblems: Int
    public let estimatedSegments: Int
    public let estimatedSecondsMin: Int
    public let estimatedSecondsMax: Int
    public let confidence: String

    enum CodingKeys: String, CodingKey {
        case folders, files, bytes, confidence
        case mediaSeconds = "media_seconds"
        case audioTracks = "audio_tracks"
        case framesToOcr = "frames_to_ocr"
        case skippedProblems = "skipped_problems"
        case estimatedSegments = "estimated_segments"
        case estimatedSecondsMin = "estimated_seconds_min"
        case estimatedSecondsMax = "estimated_seconds_max"
    }
}

public struct SearchResponse: Decodable, Sendable {
    public let query: String
    public let count: Int
    public let elapsedMs: Int
    public let results: [SearchHit]
    public let liveTextPartial: Bool?
    public let liveTextNote: String?
    public let liveTextScannedBytes: Int64?
    public let liveTextCandidates: Int?

    enum CodingKeys: String, CodingKey {
        case query
        case count
        case elapsedMs = "elapsed_ms"
        case results
        case liveTextPartial = "live_text_partial"
        case liveTextNote = "live_text_note"
        case liveTextScannedBytes = "live_text_scanned_bytes"
        case liveTextCandidates = "live_text_candidates"
    }
}

public struct SearchHit: Decodable, Identifiable, Sendable {
    /// Stable identity for one match, not merely one file. Timed media can
    /// return several hits in the same path; colliding ids break selection.
    public let id: String
    public let path: String
    public let name: String
    public let kind: String
    public let modified: String
    public let matchSource: String
    public let start: Double?
    public let source: String?
    /// Page, slide, or spreadsheet row the matching content came from.
    public let sourceLocation: String?
    public let snippet: String?
    public let nameHighlight: String
    public let score: Double

    public var isNameMatch: Bool { matchSource == "name" }
    public var isMedia: Bool { kind == "audio" || kind == "video" }
    /// A timestamped hit in audio/video can open in-app playback.
    public var isTimedMedia: Bool { isMedia && start != nil }

    enum CodingKeys: String, CodingKey {
        case path
        case name
        case kind
        case modified
        case matchSource = "match"
        case start
        case source
        case sourceLocation = "source_location"
        case snippet
        case nameHighlight = "name_highlight"
        case score
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        path = try container.decode(String.self, forKey: .path)
        name = try container.decode(String.self, forKey: .name)
        kind = try container.decode(String.self, forKey: .kind)
        modified = try container.decode(String.self, forKey: .modified)
        matchSource = try container.decode(String.self, forKey: .matchSource)
        start = try container.decodeIfPresent(Double.self, forKey: .start)
        source = try container.decodeIfPresent(String.self, forKey: .source)
        sourceLocation = try container.decodeIfPresent(String.self, forKey: .sourceLocation)
        snippet = try container.decodeIfPresent(String.self, forKey: .snippet)
        nameHighlight = try container.decode(String.self, forKey: .nameHighlight)
        score = try container.decode(Double.self, forKey: .score)

        let startKey = start.map { String($0) } ?? ""
        id = [
            path,
            matchSource,
            kind,
            source ?? "",
            sourceLocation ?? "",
            startKey,
            snippet ?? "",
        ].joined(separator: "\u{1F}")
    }
}

public struct StatusResponse: Decodable, Sendable {
    public let index: String
    public let exists: Bool
    public let sizeBytes: Int64?
    public let folders: [FolderInfo]
    public let files: FileCounts
    public let segments: Int
    public let problems: [Problem]

    enum CodingKeys: String, CodingKey {
        case index
        case exists
        case sizeBytes = "size_bytes"
        case folders
        case files
        case segments
        case problems
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        index = try container.decode(String.self, forKey: .index)
        exists = try container.decodeIfPresent(Bool.self, forKey: .exists) ?? false
        sizeBytes = try container.decodeIfPresent(Int64.self, forKey: .sizeBytes)
        folders = try container.decodeIfPresent([FolderInfo].self, forKey: .folders) ?? []
        files = try container.decodeIfPresent(FileCounts.self, forKey: .files) ?? FileCounts()
        segments = try container.decodeIfPresent(Int.self, forKey: .segments) ?? 0
        problems = try container.decodeIfPresent([Problem].self, forKey: .problems) ?? []
    }
}

public struct FolderInfo: Decodable, Sendable, Identifiable {
    public let path: String
    public let files: Int
    public let lastIndexedAt: Int64?

    public var id: String { path }
    public var displayName: String {
        URL(fileURLWithPath: path).lastPathComponent
    }

    enum CodingKeys: String, CodingKey {
        case path
        case files
        case lastIndexedAt = "last_indexed_at"
    }
}

public struct FileCounts: Decodable, Sendable {
    public let total: Int
    public let indexed: Int
    public let skipped: Int
    public let errors: Int

    public init(total: Int = 0, indexed: Int = 0, skipped: Int = 0, errors: Int = 0) {
        self.total = total
        self.indexed = indexed
        self.skipped = skipped
        self.errors = errors
    }

    public var problemCount: Int { skipped + errors }
}

public struct Problem: Decodable, Sendable, Identifiable {
    /// Absolute path of the indexed folder this row belongs to.
    public let folder: String
    public let path: String
    public let status: String
    public let reason: String?

    public var id: String { path }
}

/// An explicit retry pass over files already recorded as problems. Never used
/// by the automatic/background reindex, which leaves problems untouched.
public enum ProblemRetry: String, Sendable {
    case all
    case failed
    case skipped
}

public struct IndexEvent: Decodable, Sendable {
    public let event: String
    public let folder: String?
    public let index: String?
    public let done: Int?
    public let total: Int?
    public let path: String?
    public let kind: String?
    public let unit: String?
    public let message: String?
    public let indexed: Int?
    public let unchanged: Int?
    public let skipped: Int?
    public let placeholders: Int?
    public let errors: Int?
    public let removed: Int?
    public let discovered: Int?
    public let excluded: Int?
    public let segments: Int?
    public let chars: Int?
    public let durationMs: Int?

    enum CodingKeys: String, CodingKey {
        case event
        case folder
        case index
        case done
        case total
        case path
        case kind
        case unit
        case message
        case indexed
        case unchanged
        case skipped
        case placeholders
        case errors
        case removed
        case discovered
        case excluded
        case segments
        case chars
        case durationMs = "duration_ms"
    }
}

public struct IndexSummary: Sendable {
    public let indexed: Int
    public let unchanged: Int
    public let skipped: Int
    public let errors: Int
    public let removed: Int
    public let discovered: Int
    public let excluded: Int
    public let segments: Int
    public let chars: Int
    public let durationMs: Int

    public init(event: IndexEvent) {
        indexed = event.indexed ?? 0
        unchanged = event.unchanged ?? 0
        skipped = event.skipped ?? 0
        errors = event.errors ?? 0
        removed = event.removed ?? 0
        discovered = event.discovered ?? 0
        excluded = event.excluded ?? 0
        segments = event.segments ?? 0
        chars = event.chars ?? 0
        durationMs = event.durationMs ?? 0
    }
}
