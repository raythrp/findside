# Testing permissions (TCC)

Speech recognition is the only macOS permission findside needs. It is requested lazily, the first
time an audio or video file is reached, and only via the bundled app.

## Build and run through the bundle

TCC keys grants to a bundle identity. A binary at `target/debug/findside` has no `Info.plist`, so
there is no `NSSpeechRecognitionUsageDescription` for the prompt and no stable identity to remember
the answer. Always test through the bundle, and prefer `open` so LaunchServices treats it as an app:

```sh
make bundle

open -n -W -a "$PWD/dist/Findside.app" \
  --stdout /tmp/findside.out \
  --stderr /tmp/findside.err \
  --args probe "$PWD/fixtures/generated/sample.mp4"
```

`--stdout` and `--stderr` matter: a GUI-launched process has no terminal attached.

The app is the bundle's main executable. It forwards recognised CLI commands to
`Contents/MacOS/findside` before creating a window, so the command above still exercises the CLI
path. macOS attributes the child's Speech request to the Findside bundle; the M5 spike confirmed
that the existing grant covers this helper process. If the helper is ever split into a separately
registered app or XPC service, re-run the prompt test because the grant would move.

The `findside` shim (`scripts/findside`) execs the bundled CLI directly. It is convenient for
normal use, but `open -a ... --args` is the reliable way to exercise TCC because the process is
launched by LaunchServices rather than inherited from the terminal.

## Reset a grant or denial

```sh
tccutil reset SpeechRecognition io.github.raythrp.findside
```

Use this to re-test the first-run prompt after answering it once. The bundle identifier must match
`CFBundleIdentifier` in `resources/Info.plist`.

## Prerequisites for on-device Speech

The default path sets `requiresOnDeviceRecognition = true` and refuses to fall back to Apple's
servers. macOS only offers local recognition when **Dictation** is enabled (System Settings →
Keyboard → Dictation) and the language assets are installed. `supportsOnDeviceRecognition()` can
still return `true` when Dictation is off; the recognition task then fails with
`Siri and Dictation are disabled`.

For a pipeline smoke test on a machine without Dictation, pass `--allow-network` to `probe`. That
uses Apple's servers and must never be the indexing default.

## M0 results (macOS 15.8.3, arm64)

- First audio run through `open` raised the Speech prompt; Allow was granted.
- With Dictation disabled, on-device recognition fails with `Siri and Dictation are disabled`.
- `--allow-network` transcribes an M4A clip and the audio track of an MP4.
- An 89-second M4A produced two chunks at 0.0s and 50.0s, confirming the chunker.
- `probe` reports text, PDF, RTF/DOC/DOCX/ODT, XLSX, and OCR output.

## Manual checklist

- [x] First audio file triggers the speech prompt; no prompt at startup.
- [x] CLI child launched by the GUI inherits the bundle's Speech attribution.
- [ ] Denying the prompt marks audio/video files `skipped` and text/PDF/image indexing continues.
      (M1: the indexer owns skip reasons.)
- [x] Granting the prompt starts transcription.
- [ ] On-device transcription runs with Dictation enabled and no network access.
- [x] A locale without on-device support is skipped unless `--allow-network` is explicit.
- [ ] Rebuilding with a different signing identity is detected (prompt may reappear) so the
      identity is pinned before real indexing runs.

## Signing note

The bundle is ad-hoc signed by default. Ad-hoc signatures change on every rebuild, which can reset
TCC grants. Pin a stable identity (`Apple Development` or a self-signed certificate) via
`CODESIGN_IDENTITY` before doing long indexing runs.
