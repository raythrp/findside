import AppKit
import SwiftUI

@main
struct FindsideApp: App {
    @StateObject private var model = AppModel()

    init() {
        Launch.forwardIfNeeded()
    }

    var body: some Scene {
        Window("Findside", id: "main") {
            ContentView(model: model)
        }
        .defaultSize(width: 1_020, height: 700)
        .commands {
            CommandGroup(after: .appInfo) {
                Button("Settings…") { model.showingSettings = true }
                    .keyboardShortcut(",", modifiers: .command)
            }

            // Explicit Quit even during onboarding / disabled sheets.
            CommandGroup(replacing: .appTermination) {
                Button("Quit Findside") { NSApplication.shared.terminate(nil) }
                    .keyboardShortcut("q", modifiers: .command)
            }

            CommandGroup(replacing: .newItem) {}

            CommandGroup(after: .newItem) {
                Button("Index Folder…") {
                    model.chooseFolder()
                }
                .keyboardShortcut("o", modifiers: [.command, .shift])
            }

            CommandMenu("Find") {
                Button("Focus Search") {
                    model.focusSearch()
                }
                .keyboardShortcut("f", modifiers: .command)

                Button("Open Selected") {
                    model.openSelected()
                }
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(model.selectedHit == nil)

                Button("Open Page") {
                    model.openPageSelected()
                }
                .keyboardShortcut("p", modifiers: [.command, .shift])
                .disabled(model.selectedHit.map { model.canOpenPage($0) } != true)

                Button("Open at Timestamp") {
                    model.openAtTimestampSelected()
                }
                .keyboardShortcut(.return, modifiers: [.command, .shift])
                .disabled(model.selectedHit?.isTimedMedia != true)

                Button("Quick Look") {
                    model.toggleQuickLook()
                }
                .keyboardShortcut(.space, modifiers: [])
                .disabled(model.selectedHit == nil || model.player != nil)

                Button("Show Selected in Finder") {
                    model.revealSelected()
                }
                .keyboardShortcut("r", modifiers: [.command, .shift])
                .disabled(model.selectedHit == nil)

                Divider()

                Button("Clear Filters") {
                    model.kindFilter = .all
                    model.folderFilter = nil
                }
                .disabled(model.kindFilter == .all && model.folderFilter == nil)
            }

            CommandGroup(after: .help) {
                Button {
                    model.showProblems()
                } label: {
                    Label(
                        "Problems (\(model.problemCount.formatted()))",
                        systemImage: "exclamationmark.triangle"
                    )
                }
            }
        }
    }
}
