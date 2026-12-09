import AppKit
import FindsideCore
import SwiftUI

/// First-open carousel. After `finishOnboarding`, no back to onboarding.
struct OnboardingView: View {
    @ObservedObject var model: AppModel

    private struct Suggestion: Identifiable {
        let id: String
        let title: String
        let symbol: String
        let url: URL
    }

    private var suggestions: [Suggestion] {
        let home = FileManager.default.homeDirectoryForCurrentUser
        return [
            Suggestion(id: "documents", title: "Documents", symbol: "doc.on.doc", url: home.appendingPathComponent("Documents")),
            Suggestion(id: "downloads", title: "Downloads", symbol: "arrow.down.circle", url: home.appendingPathComponent("Downloads")),
            Suggestion(id: "desktop", title: "Desktop", symbol: "menubar.dock.rectangle", url: home.appendingPathComponent("Desktop")),
            Suggestion(id: "work", title: "Work", symbol: "briefcase", url: home.appendingPathComponent("Documents").appendingPathComponent("Work")),
            Suggestion(id: "pictures", title: "Pictures", symbol: "photo.on.rectangle", url: home.appendingPathComponent("Pictures")),
            Suggestion(id: "movies", title: "Movies", symbol: "film", url: home.appendingPathComponent("Movies")),
        ].filter { FileManager.default.fileExists(atPath: $0.url.path) }
    }

    var body: some View {
        VStack(spacing: 0) {
            // Carousel
            ZStack {
                switch model.onboardingStep {
                case 0: folderSelection
                case 1: timeEstimate
                default: readyStep
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .padding(32)

            Divider()

            HStack {
                Button { model.onboardingBack() } label: { Label("Back", systemImage: "chevron.left") }
                    .disabled(model.onboardingStep == 0)
                if model.onboardingStep < 2 {
                    Button("Skip") { model.finishOnboarding() }
                }
                Spacer()
                Text("Step \(model.onboardingStep + 1) of 3").font(.caption).foregroundStyle(.secondary)
                Spacer()
                if model.onboardingStep < 2 {
                    Button { model.onboardingNext() } label: { Label("Next", systemImage: "chevron.right") }
                        .keyboardShortcut(.rightArrow, modifiers: [])
                        .disabled(
                            (model.onboardingStep == 0 && model.onboardingSelectedFolders.isEmpty)
                                || (model.onboardingStep == 1 && model.isEstimatingOnboarding)
                        )
                } else {
                    Button("Start") { model.finishOnboarding() }
                        .buttonStyle(.borderedProminent)
                        .keyboardShortcut(.defaultAction)
                }
            }
            .padding(16)
        }
        .frame(minWidth: 720, minHeight: 560)
    }

    private var folderSelection: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Choose folders to index. Search filenames and contents on this Mac.").font(.title2.weight(.semibold))

            Button { model.chooseOnboardingFolders() } label: {
                Label("Choose Folders…", systemImage: "folder.badge.plus")
            }
            .buttonStyle(.borderedProminent)

            Text("Suggestions").font(.headline)
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 140))], spacing: 10) {
                ForEach(suggestions) { s in
                    Button {
                        if model.onboardingSelectedFolders.contains(s.url) {
                            model.removeOnboardingFolder(s.url)
                        } else {
                            model.addSuggestedOnboardingFolder(s.url)
                        }
                    } label: {
                        VStack {
                            Image(systemName: s.symbol)
                            Text(s.title)
                            if model.onboardingSelectedFolders.contains(s.url) {
                                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: 70)
                    }
                    .buttonStyle(.bordered)
                }
            }

            if !model.onboardingSelectedFolders.isEmpty {
                Text("Selected").font(.headline)
                ScrollView {
                    VStack(alignment: .leading) {
                        ForEach(model.onboardingSelectedFolders, id: \.self) { url in
                            HStack {
                                Image(systemName: "folder")
                                Text(url.path).lineLimit(1).truncationMode(.middle)
                                Spacer()
                                Button { model.removeOnboardingFolder(url) } label: { Image(systemName: "xmark.circle.fill") }
                                    .buttonStyle(.plain)
                                    .accessibilityLabel("Remove \(url.lastPathComponent)")
                            }
                        }
                    }
                }
            }
        }
    }

    private var timeEstimate: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Time estimate").font(.title2.weight(.semibold))
            Text("Based on folder sizes, file types, and media duration.")
                .foregroundStyle(.secondary)
            Text("Folders").font(.headline)
            ForEach(model.onboardingSelectedFolders, id: \.self) { url in
                Label(url.lastPathComponent, systemImage: "folder")
            }
            if model.isEstimatingOnboarding {
                ProgressView("Estimating…")
            } else if let estimate = model.onboardingEstimate {
                Text("Time estimate").font(.headline)
                Text("\(estimate.files) files · \(ByteCountFormatter.string(fromByteCount: estimate.bytes, countStyle: .file)) · \(Int(estimate.mediaSeconds.rounded()))s media")
                Text("\(estimate.framesToOcr) frames to OCR · \(estimate.estimatedSegments) segments · \(estimate.audioTracks) audio tracks")
                Text("Estimated \(estimate.estimatedSecondsMin)–\(estimate.estimatedSecondsMax)s (\(estimate.confidence))").font(.headline)
            }
        }
    }

    private var readyStep: some View {
        VStack(spacing: 12) {
            Image(systemName: "checkmark.circle").font(.system(size: 48)).foregroundStyle(.green)
            Text("Ready").font(.title2.weight(.semibold))
            Text("App is still usable while indexing runs in background.").foregroundStyle(.secondary)
        }
    }
}
