# findside

Local content search for macOS. You pick a folder, findside indexes what is inside it — text,
PDFs, Office documents, images, audio, and video — and then searches file *contents*, not just names.

Everything runs on the machine. Text extraction uses Apple's own frameworks: Vision for OCR,
Speech for transcription, PDFKit for PDFs, AppKit for legacy Office formats. There is no network
path in the extraction pipeline.

## Status

The index core is in place. `index` walks a folder, extracts every supported file into SQLite, and
resumes from the previous run. `status` reports what the index contains. Search is the next
milestone; until then, queries can be run directly against the FTS5 table with `sqlite3`.

| Milestone | Scope | State |
|---|---|---|
| M0 — spike | Bundled app, folder picker, Speech auth, OCR, PDF, DOCX/XLSX, MP4 audio | done |
| M1 — index core | Scanner, classifiers, all extractors, SQLite/FTS5, resume and rescan | done |
| M2 — search | Query parser, bm25 ranking, snippets, filters, `--json`, open/reveal | next |
| M3 — hardening | Permission denial, corrupt media, evicted iCloud files, fixtures, perf | planned |

## Try it

```sh
make bundle                       # dist/Findside.app, ad-hoc signed
make fixtures                     # synthetic inputs in fixtures/generated/

# Index a folder (opens the folder picker when --folder is omitted).
dist/Findside.app/Contents/MacOS/findside index --folder fixtures/generated
dist/Findside.app/Contents/MacOS/findside status

# Inspect one file without touching the index.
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

The index is incremental: a file whose size and modification time are unchanged is not re-read.
Hidden files and directories are ignored, as are extensions the extractors do not support. Files
that disappear are removed from the index, but only when the whole folder walk completed without
errors — an unreadable directory never looks like a mass deletion. `index --force` re-extracts
everything.

Use `--db PATH` on any command to point at a different database, which is how tests and throwaway
indexes stay away from the real one in Application Support.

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

## Usage

```sh
findside index                      # opens the native folder picker
findside index --folder ~/Documents # no picker, useful for scripts
findside index --force              # ignore size/mtime and re-extract
findside status                     # folders, file counts, index size
```

Planned for M2:

```sh
findside search "quarterly report"  # ranked content hits with snippets
findside search "type:pdf after:2025-01-01 invoice" --json
```

## Why the bundled app matters

Speech recognition permission is granted per bundle identity. Running `target/debug/findside`
directly has no `Info.plist`, so the permission request has nothing to attach to. All permission
testing happens through the bundled app; see [docs/tcc-testing.md](docs/tcc-testing.md).

## Layout

```
src/
  main.rs       CLI entry
  extract.rs    extension classifier
  pipeline.rs   shared extraction pipeline (one Segment list per file)
  pptx.rs       PPTX text extraction
  probe.rs      single-file inspection command
  index/        scanner, SQLite schema, incremental indexing
  macos/        Vision, PDFKit, AppKit, AVFoundation, Speech, folder picker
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
