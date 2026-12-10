import Foundation

enum FindsideBuildInfo {
    static let appName = "Findside"

    static var version: String { string(for: "CFBundleShortVersionString") ?? "0.1.0" }
    static var build: String { string(for: "CFBundleVersion") ?? "1" }
    static var commit: String { string(for: "FindsideCommit") ?? "unknown" }
    static var bundleIdentifier: String { Bundle.main.bundleIdentifier ?? "io.github.raythrp.findside" }

    static var architecture: String {
        #if arch(arm64)
        "arm64"
        #elseif arch(x86_64)
        "x86_64"
        #else
        "unknown"
        #endif
    }

    static var markdownSummary: String {
        """
        - **App:** Findside
        - **Version:** \(version)
        - **Build:** \(build)
        - **Commit:** `\(commit)`
        - **Bundle ID:** `\(bundleIdentifier)`
        - **macOS:** \(ProcessInfo.processInfo.operatingSystemVersionString)
        - **Hardware architecture:** `\(architecture)`
        - **Processor count:** \(ProcessInfo.processInfo.processorCount)
        """
    }

    private static func string(for key: String) -> String? {
        Bundle.main.object(forInfoDictionaryKey: key) as? String
    }
}
