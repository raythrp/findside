# findside

Local content search for macOS. You pick a folder, findside indexes what is inside it — text,
PDFs, Office documents, images, audio, and video — and then searches file *contents*, not just names.

Everything runs on the machine. Text extraction uses Apple's own frameworks: Vision for OCR,
Speech for transcription, PDFKit for PDFs, AppKit for legacy Office formats. There is no network
path in the extraction pipeline.

## Status

`index` walks a folder, extracts every supported file into SQLite, and resumes from the previous
run. `search` queries the FTS5 index with bm25 ranking and snippets. `status` reports what the index
contains. Hardening is next.

| Milestone | Scope | State |
|---|---|---|
| M0 — spike | Bundled app, folder picker, Speech auth, OCR, PDF, DOCX/XLSX, MP4 audio | done |
| M1 — index core | Scanner, classifiers, all extractors, SQLite/FTS5, resume and rescan | done |
| M2 — search | Query parser, bm25 ranking, snippets, filters, `--json`, open/reveal | done |
| M3 — hardening | Permission denial, corrupt media, evicted iCloud files, fixtures, perf | next |

## Try it

```sh
make bundle                       # dist/Findside.app, ad-hoc signed
make fixtures                     # synthetic inputs in fixtures/generated/

# Index a folder (opens the folder picker when --folder is omitted).
dist/Findside.app/Contents/MacOS/findside index --folder fixtures/generated
dist/Findside.app/Contents/MacOS/findside status

# Search contents, with optional filters and JSON output.
dist/Findside.app/Contents/MacOS/findside search zebracorn
dist/Findside.app/Contents/MacOS/findside search "type:pdf after:2025-01-01 invoice"
dist/Findside.app/Contents/MacOS/findside search "quarterly report" --json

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

findside search "quarterly report"                    # ranked hits with snippets
findside search "type:pdf after:2025-01-01 invoice"   # filters plus terms
findside search "zebra* -draft" --limit 5             # prefix and exclusion
findside search "invoice" --json                      # machine-readable output
findside search "invoice" --reveal                    # all hits in Finder
findside search "invoice" --open                      # best hit in its app
```

### Search syntax

| Syntax | Meaning |
|---|---|
| `invoice report` | both terms must appear |
| `"quarterly report"` | exact phrase |
| `invoic*` | prefix match (alphanumeric terms only) |
| `-draft` | exclude a term |
| `type:pdf` / `type:pdf,image` | filter by kind |
| `type:office` / `type:media` | filter by group |
| `after:2025-01-01` | modified on or after a date (UTC) |
| `before:2025-12-31` | modified before a date (UTC) |
| `folder:Projects` | folder path contains this fragment |

Results are ranked by bm25 and collapsed to one hit per file, showing the best matching snippet.
`--json` emits `{query, count, elapsed_ms, results}`; each result has `path`, `kind`, `modified`,
`start` for transcripts, `snippet`, and the raw `score` (lower is better). Search never reads files
— only the index built by `index`.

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
  search/       query parser, bm25 search, snippets
  macos/        Vision, PDFKit, AppKit, AVFoundation, Speech, picker, open/reveal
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
