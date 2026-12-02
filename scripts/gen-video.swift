// Build an MP4 with a solid-colour H.264 video track and the audio track from
// an existing audio file. Used to exercise the video → audio → Speech path
// without pulling in ffmpeg.
//
// Usage: swift scripts/gen-video.swift <output.mp4> <audio.m4a>

import AVFoundation
import CoreGraphics
import CoreMedia
import CoreVideo

guard CommandLine.arguments.count == 3 else {
    FileHandle.standardError.write(Data("usage: gen-video.swift <output.mp4> <audio.m4a>\n".utf8))
    exit(1)
}

let output = URL(fileURLWithPath: CommandLine.arguments[1])
let audioURL = URL(fileURLWithPath: CommandLine.arguments[2])
let silentURL = output.deletingLastPathComponent().appendingPathComponent("silent.mov")

let width = 640
let height = 360
let fps: Int32 = 30

let audioAsset = AVURLAsset(url: audioURL)
let audioDuration = try await audioAsset.load(.duration)
let seconds = max(1, Int(audioDuration.seconds.rounded(.up)))
let frameCount = Int(fps) * seconds

try? FileManager.default.removeItem(at: silentURL)
try? FileManager.default.removeItem(at: output)

// 1. Write a short silent video.
let writer = try AVAssetWriter(outputURL: silentURL, fileType: .mov)
let videoInput = AVAssetWriterInput(
    mediaType: .video,
    outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264,
        AVVideoWidthKey: width,
        AVVideoHeightKey: height,
    ]
)
videoInput.expectsMediaDataInRealTime = false

let adaptor = AVAssetWriterInputPixelBufferAdaptor(
    assetWriterInput: videoInput,
    sourcePixelBufferAttributes: [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32ARGB,
        kCVPixelBufferWidthKey as String: width,
        kCVPixelBufferHeightKey as String: height,
    ]
)
writer.add(videoInput)
writer.startWriting()
writer.startSession(atSourceTime: .zero)

let colorSpace = CGColorSpaceCreateDeviceRGB()
for frame in 0..<frameCount {
    while !videoInput.isReadyForMoreMediaData {
        usleep(1000)
    }

    var buffer: CVPixelBuffer?
    CVPixelBufferCreate(
        kCFAllocatorDefault, width, height, kCVPixelFormatType_32ARGB, nil, &buffer
    )
    guard let pixelBuffer = buffer else {
        FileHandle.standardError.write(Data("could not allocate pixel buffer\n".utf8))
        exit(1)
    }

    CVPixelBufferLockBaseAddress(pixelBuffer, [])
    if let context = CGContext(
        data: CVPixelBufferGetBaseAddress(pixelBuffer),
        width: width,
        height: height,
        bitsPerComponent: 8,
        bytesPerRow: CVPixelBufferGetBytesPerRow(pixelBuffer),
        space: colorSpace,
        bitmapInfo: CGImageAlphaInfo.noneSkipFirst.rawValue
    ) {
        let t = CGFloat(frame) / CGFloat(frameCount)
        context.setFillColor(
            CGColor(red: 0.08, green: 0.16 + 0.2 * t, blue: 0.32, alpha: 1)
        )
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
    }
    CVPixelBufferUnlockBaseAddress(pixelBuffer, [])

    adaptor.append(
        pixelBuffer,
        withPresentationTime: CMTime(value: CMTimeValue(frame), timescale: fps)
    )
}
videoInput.markAsFinished()

await writer.finishWriting()
guard writer.status == .completed else {
    FileHandle.standardError.write(Data("video write failed: \(String(describing: writer.error))\n".utf8))
    exit(1)
}

// 2. Mux the video and audio tracks together.
let composition = AVMutableComposition()
let videoAsset = AVURLAsset(url: silentURL)

guard
    let sourceVideo = try await videoAsset.loadTracks(withMediaType: .video).first,
    let sourceAudio = try await audioAsset.loadTracks(withMediaType: .audio).first,
    let videoTrack = composition.addMutableTrack(
        withMediaType: .video, preferredTrackID: kCMPersistentTrackID_Invalid),
    let audioTrack = composition.addMutableTrack(
        withMediaType: .audio, preferredTrackID: kCMPersistentTrackID_Invalid)
else {
    FileHandle.standardError.write(Data("missing source track\n".utf8))
    exit(1)
}

let videoDuration = try await videoAsset.load(.duration)
try videoTrack.insertTimeRange(
    CMTimeRange(start: .zero, duration: videoDuration), of: sourceVideo, at: .zero)
try audioTrack.insertTimeRange(
    CMTimeRange(start: .zero, duration: audioDuration), of: sourceAudio, at: .zero)

guard
    let export = AVAssetExportSession(
        asset: composition, presetName: AVAssetExportPresetHighestQuality)
else {
    FileHandle.standardError.write(Data("could not create export session\n".utf8))
    exit(1)
}
try await export.export(to: output, as: .mp4)

try? FileManager.default.removeItem(at: silentURL)
print("wrote \(output.path)")
