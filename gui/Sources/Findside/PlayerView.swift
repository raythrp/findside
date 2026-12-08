import AVKit
import CoreMedia
import SwiftUI

/// A timestamped result ready for in-app playback.
struct PlayerState: Identifiable {
    let url: URL
    let title: String
    let start: Double?

    var id: URL { url }
}

/// Native AVKit player that seeks a little before the matching moment.
struct PlayerView: View {
    let title: String
    let url: URL
    let start: Double?

    @State private var player: AVPlayer?

    /// Land slightly before the hit so context isn't lost.
    static let seekOffset: Double = 2.0

    /// Matching moment clamped to the start of media; invalid values seek to 0.
    static func seekSeconds(for start: Double?) -> Double {
        guard let start, start.isFinite else { return 0 }
        return max(0, start - seekOffset)
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Image(systemName: "film")
                    .foregroundStyle(.secondary)
                Text(title)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                if let start {
                    Text("from \(TimeFormat.label(start))")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)

            Divider()

            if let player {
                PlayerNSView(player: player)
                    .frame(minWidth: 560, minHeight: 360)
            } else {
                ProgressView()
                    .frame(minWidth: 560, minHeight: 360)
            }
        }
        .onAppear(perform: startPlayback)
        .onDisappear { player?.pause() }
    }

    private func startPlayback() {
        let player = AVPlayer(url: url)
        self.player = player

        let seek = Self.seekSeconds(for: start)
        if seek > 0 {
            player.seek(to: CMTime(seconds: seek, preferredTimescale: 600))
        }
        player.play()
    }
}

/// `0:50`, `1:02:03`, etc.
enum TimeFormat {
    static func label(_ seconds: Double) -> String {
        let total = max(0, Int(seconds.rounded()))
        let hours = total / 3600
        let minutes = (total % 3600) / 60
        let secs = total % 60
        if hours > 0 {
            return String(format: "%d:%02d:%02d", hours, minutes, secs)
        }
        return String(format: "%d:%02d", minutes, secs)
    }
}
