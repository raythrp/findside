import Foundation

/// Small in-memory diagnostic log. Nothing is persisted or uploaded; users
/// must review generated reports before sharing them.
public final class DiagnosticLog: @unchecked Sendable {
    public static let shared = DiagnosticLog()

    private let lock = NSLock()
    private var lines: [String] = []
    private var pending = ""
    private let maxLines: Int

    public init(maxLines: Int = 300) {
        self.maxLines = max(1, maxLines)
    }

    public func append(_ output: String) {
        lock.lock()
        defer { lock.unlock() }

        pending += output
        var parts = pending.components(separatedBy: "\n")
        pending = parts.removeLast()
        for part in parts {
            let line = part.trimmingCharacters(in: .whitespacesAndNewlines)
            if !line.isEmpty { appendLineLocked(line) }
        }
    }

    public func appendLine(_ line: String) {
        lock.lock()
        defer { lock.unlock() }
        appendLineLocked(line)
    }

    public func snapshot(redactHomeDirectory: Bool = true) -> String {
        lock.lock()
        let output = lines.joined(separator: "\n")
        let trailing = pending.trimmingCharacters(in: .whitespacesAndNewlines)
        let full = trailing.isEmpty ? output : output + "\n" + trailing
        lock.unlock()

        if !redactHomeDirectory { return full }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let legacyHome = NSHomeDirectory()
        return full
            .replacingOccurrences(of: home, with: "~")
            .replacingOccurrences(of: legacyHome, with: "~")
    }

    public func clear() {
        lock.lock()
        lines.removeAll()
        pending = ""
        lock.unlock()
    }

    private func appendLineLocked(_ line: String) {
        let sanitized = line.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sanitized.isEmpty else { return }
        lines.append(sanitized)
        if lines.count > maxLines { lines.removeFirst(lines.count - maxLines) }
    }
}
