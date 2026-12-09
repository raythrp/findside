import Foundation
import FindsideCore

/// The bundle runs the GUI as its main executable, so `open -a Findside
/// --args probe …` arrives here. Recognised CLI commands are handed to the
/// sibling `findside-engine` binary and its exit status is propagated.
enum Launch {
    static func forwardIfNeeded() {
        let arguments = Array(CommandLine.arguments.dropFirst())
        guard LaunchArguments.shouldForward(arguments) else { return }

        let stderr = FileHandle.standardError
        guard let cli = Engine.locateCLI() else {
            stderr.write(Data("findside: engine binary not found\n".utf8))
            exit(127)
        }

        let process = Process()
        process.executableURL = cli
        process.arguments = arguments
        process.standardInput = FileHandle.standardInput
        process.standardOutput = FileHandle.standardOutput
        process.standardError = stderr

        do {
            try process.run()
        } catch {
            stderr.write(Data("findside: \(error.localizedDescription)\n".utf8))
            exit(1)
        }
        process.waitUntilExit()
        exit(process.terminationStatus)
    }
}
