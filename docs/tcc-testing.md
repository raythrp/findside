# Testing permissions (TCC)

Speech recognition is the only macOS permission findside needs. It is requested lazily, the first
time an audio or video file is reached, and only via the bundled app.

## Why `cargo run` is not a valid test

TCC keys grants to a bundle identity. A binary at `target/debug/findside` has no `Info.plist`, so
there is no `NSSpeechRecognitionUsageDescription` for the prompt and no stable identity to remember
the answer. Always test through the bundle:

```sh
make bundle
open -a "$PWD/Findside.app" --args index --folder fixtures/generated/media
```

The `findside` shim on `PATH` runs the same executable inside the bundle, which is the closest
thing to the real user experience.

## Reset a grant or denial

```sh
tccutil reset SpeechRecognition io.github.raythrp.findside
```

Use this to re-test the first-run prompt after answering it once. The bundle identifier must match
`CFBundleIdentifier` in `resources/Info.plist`.

## Manual checklist

- [ ] First audio file triggers the speech prompt; no prompt at startup.
- [ ] Denying the prompt marks audio/video files `skipped` and text/PDF/image indexing continues.
- [ ] Granting the prompt transcribes a 30-second clip and a 2-minute clip.
- [ ] A locale without on-device support is skipped, not silently uploaded.
- [ ] Rebuilding with a different signing identity is detected (prompt may reappear) so the
      identity is pinned before real indexing runs.

## Signing note

Ad-hoc signatures change on every rebuild, which can reset TCC grants. Pin a stable identity
(`Apple Development` or a self-signed certificate) before doing long indexing runs.
