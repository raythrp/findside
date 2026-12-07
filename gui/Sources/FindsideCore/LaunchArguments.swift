import Foundation

/// The GUI is the bundle's main executable, but the CLI remains a sibling
/// binary. Launch arguments that name a CLI command are forwarded so existing
/// scripts and TCC probes keep working with `open -a Findside --args ...`.
public enum LaunchArguments {
    public static let subcommands: Set<String> = [
        "pick", "probe", "index", "status", "search",
        "serve", "estimate", "remove-folder", "reset",
    ]

    public static func shouldForward(_ arguments: [String]) -> Bool {
        guard let first = arguments.first else { return false }
        return subcommands.contains(first)
            || first == "--db"
            || first == "--help"
            || first == "--version"
    }
}
