# findside

Local content search for macOS. You pick a folder, findside indexes what is inside it — text,
PDFs, Office documents, images, audio, and video — and then searches file *contents*, not just names.

Everything runs on the machine. Text extraction uses Apple's own frameworks: Vision for OCR,
Speech for transcription, PDFKit for PDFs, AppKit for legacy Office formats. There is no network
path in the extraction pipeline.

## Status

Schema and architecture are settled. The M0 spike is in place: the bundled app opens the native
folder picker, and `probe` extracts text, PDF, Office, image (OCR), and audio/video transcripts.
There is no index or search yet.

| Milestone | Scope | State |
|---|---|---|
| M0 — spike | Bundled app, folder picker, Speech auth, OCR, PDF, DOCX/XLSX, MP4 audio | done |
| M1 — index core | Scanner, classifiers, all extractors, SQLite/FTS5, resume and rescan | next |
| M2 — search | Query parser, bm25 ranking, snippets, filters, `--json`, open/reveal | planned |
| M3 — hardening | Permission denial, corrupt media, evicted iCloud files, fixtures, perf | planned |

## Try the spike

```sh
make bundle                       # dist/Findside.app, ad-hoc signed
make fixtures                     # synthetic inputs in fixtures/generated/

dist/Findside.app/Contents/MacOS/findside probe fixtures/generated/sample.pdf
dist/Findside.app/Contents/MacOS/findside probe fixtures/generated/sample.png
dist/Findside.app/Contents/MacOS/findside probe fixtures/generated/sample.xlsx

# Media tests need the bundle identity; `open` also captures the output.
open -n -W -a "$PWD/dist/Findside.app" \
  --stdout /tmp/speech.out \
  --args probe "$PWD/fixtures/generated/sample.mp4" --allow-network

# Run every extractor over the fixtures plus any files in "Test Samples/"
# and write "Test Samples/RESULTS.md".
make test-samples
```

Drop your own documents into `Test Samples/` to exercise real inputs; the folder and its output
are git-ignored.

`--allow-network` is a testing escape hatch. Indexing defaults to on-device recognition and skips
media when local recognition is unavailable. On-device Speech also requires Dictation to be enabled
in System Settings → Keyboard; without it, the framework reports "Siri and Dictation are disabled".

## Build

Requires macOS 15+, Xcode command line tools, and a current stable Rust toolchain.

```sh
make hooks   # one-time: install the pre-push guard for main
make check   # fmt + clippy + tests
make build   # release binary
```

## Usage (planned)

```sh
findside index                      # opens the native folder picker
findside index --folder ~/Documents # no picker, useful for scripts
findside search "quarterly report"  # ranked content hits with snippets
findside search "type:pdf after:2025-01-01 invoice" --json
findside status
```

## Why the bundled app matters

Speech recognition permission is granted per bundle identity. Running `target/debug/findside`
directly has no `Info.plist`, so the permission request has nothing to attach to. All permission
testing happens through the bundled app; see [docs/tcc-testing.md](docs/tcc-testing.md).

## Layout

```
src/            crate root; CLI entry
docs/           decisions and testing notes
scripts/        bundle, fixtures, sample runner, PATH shim
fixtures/       synthetic test inputs (generated); private/ is ignored
Test Samples/   local real-world inputs and results; git-ignored
```

## Privacy

- The index lives in `~/Library/Application Support/Findside/`, outside any folder you index.
- Extracted text and transcripts never leave the machine. Speech is on-device only; if a locale
  cannot be recognized locally, audio is skipped rather than sent to Apple's servers.
- `fixtures/private/` and `Test Samples/` are ignored so real documents cannot be committed by
  accident.

Design decisions and their rationale are recorded in [docs/decisions.md](docs/decisions.md).
