# findside

Local content search for macOS. You pick a folder, findside indexes what is inside it — text,
PDFs, Office documents, images, audio, and video — and then searches filenames and file *contents*.
Everything runs on the machine. Text extraction uses Apple's own frameworks: Vision for OCR,
Speech for transcription, PDFKit for PDFs, AppKit for legacy Office formats, and Vision OCR
(including scanned PDF pages and standalone images). There is no network path in the extraction pipeline.

## Status

`index` walks a folder, extracts every supported file into SQLite, and resumes from the previous
run. `search` queries the FTS5 index with bm25 ranking and snippets. `status` reports what the index
contains, including files that were skipped or failed.

| Milestone | Scope | State |
|---|---|---|
| M0 — spike | Bundled app, folder picker, Speech auth, OCR, PDF, DOCX/XLSX, MP4 audio | done |
| M1 — index core | Scanner, classifiers, all extractors, SQLite/FTS5, resume and rescan | done |
| M2 — search | Query parser, bm25 ranking, snippets, filters, `--json`, open/reveal | done |
| M3 — hardening | Permission denial, corrupt media, evicted iCloud files, fixtures, perf | done |
| M4 — filenames | Basenames in the same FTS index, `name:`, name-first ranking | done |
| M5 — app | Native SwiftUI search window driving the CLI engine | done |
| M6 — storage | Compressed segment blobs, contentless FTS, live plain-text token index | done |
| M7 — freshness | FSEvents folder watchers with restart replay and incremental reconciliation | done |

## Try it

```sh
make bundle                       # dist/Findside.app, ad-hoc signed
make fixtures                     # synthetic inputs in fixtures/generated/

# Open the search window, then choose a folder with "Index Folder…".
open dist/Findside.app

# The CLI is bundled alongside the app and works without the GUI.
dist/Findside.app/Contents/MacOS/findside index --folder fixtures/generated
dist/Findside.app/Contents/MacOS/findside status
dist/Findside.app/Contents/MacOS/findside status --problems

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

## Search window

`open dist/Findside.app` opens the native app. The sidebar lists indexed folders, the toolbar
filters by kind, and each result shows filename and content highlights, with filename matches
ranked first. The search field treats the last word as a prefix while you type, so `Scream for L`
already finds `Scream for Lulu`; the CLI exposes the same mode as `--prefix-last`. Double-click a
result to open it; ⌘↩ opens the selection, **Open Page** (⇧⌘P) opens a matching PDF `page N` in
Findside’s native PDFKit viewer, **Open at Timestamp** (⇧⌘↩) seeks matching audio/video to
`max(0, start - 2s)`, **Quick Look** (Space; Finder-style selection + ordered results) inspects a result, ⌘F focuses search, **⇧⌘Space** activates Findside + focuses search
globally, and ⇧⌘R reveals it in Finder. **Quick Look**, **Open Page**, **Open at Timestamp**, and
**Open in Default App** are also available from result menus. OS-global **⇧⌘Space** uses macOS
global event monitoring; macOS may require user-granted Accessibility / keyboard-monitoring
permission, while in-app **⇧⌘Space**, **⌘F**, and Quick Look need no extra permission. Indexing runs
in the background with progress and cancellation, and **Help → Problems (N)** opens the Problems
sheet, which mirrors `status --problems`.

The app is the bundle's main executable and starts one persistent
`Contents/MacOS/findside-engine serve` child for search, status, and indexing. There is no FFI and no
second extraction path. Launch arguments that name a CLI command are forwarded, so
`open -a dist/Findside.app --args probe …` still exercises the CLI and its TCC attribution. Set
`FINDSIDE_DB` to point the app at a throwaway index.

The index is incremental: a file whose size and modification time are unchanged is not re-read.
Hidden files and directories are ignored, as are extensions the extractors do not support. The
default exclusions also prune common project trees (`node_modules`, `target`, `dist`, `DerivedData`,
`.git`, `.build`); each folder may add globs in a `.findsideignore` file at its root, and the app's
Settings page adds app-wide patterns. Excluded paths are pruned from the index on the next reindex.
Files that disappear are removed from the index, but only when the whole folder walk completed
without errors — an unreadable directory (or ignore file) never looks like a mass deletion.
`index --force` re-extracts everything.

FSEvents keeps each indexed folder fresh: created, edited, renamed, and deleted files reconcile;
`.findsideignore` changes trigger a full rescan; restart replays persisted event IDs. Freshness also
comes from incremental reindex when the app reopens (on by default), the manual **Reindex** button,
or `findside index`.

Use `--db PATH` on any command to point at a different database, which is how tests and throwaway
indexes stay away from the real one in Application Support.

### When something cannot be indexed

An indexing run reports four outcomes instead of stopping at the first problem: indexed, unchanged,
skipped, and error. `status --problems` lists skipped and errored files with the reason, errors
first:

- A **permission denial** carries a hint to grant access in System Settings → Privacy & Security.
  The walk continues, and because the run was not clean, missing files are not pruned.
- An **evicted iCloud file** appears on disk as a hidden `.<name>.icloud` stub. It is recorded as
  skipped with a “not downloaded” reason instead of vanishing from the index; download it in Finder
  and the next pass sees the real file.
- A **corrupt or unreadable file** is recorded as an error with the framework's message. Automatic
  and background passes leave problem rows alone; fix the file, then use **Retry Failed** in the
  Problems sheet (or `index --only-failed`). One bad PDF, image, or media container never aborts the
  run.
- Media is **skipped** with one shared reason when Speech recognition is unavailable, rather than
  retried once per file.

Normal and automatic reindex passes never retry problem rows: unchanged files are skipped, and
skipped/errored files stay exactly as recorded. Retrying is always an explicit action, either the
**Retry Problems**, **Retry Failed**, or **Retry Skipped** buttons in the app or a matching CLI flag.
A retry only visits the selected problem rows in folders that have them; it does not walk, prune,
or mark the rest of the folder as freshly indexed.

`fixtures/generated/corrupt.*` exercises these paths; those files are expected to show up as
errors or skips in `make test-samples`, not as regressions.

`--allow-network` is a testing escape hatch. Indexing defaults to on-device recognition and skips
media when local recognition is unavailable. On-device Speech also requires Dictation to be enabled
in System Settings → Keyboard; without it, the framework reports "Siri and Dictation are disabled".

## Build

Requires macOS 15+, Xcode command line tools, and a current stable Rust toolchain.

```sh
make hooks   # one-time: install the pre-push guard for main
make check   # fmt + clippy + Rust tests + Swift tests
make build   # release CLI binary
make gui     # release SwiftUI app, without bundling
make bundle  # native app + strict ad-hoc/stable codesigning
```

For small trusted testers, see [docs/trusted-beta.md](docs/trusted-beta.md).
`make package-trusted-beta` builds a versioned, unnotarized ZIP; no paid release
services are required. Changes are recorded in [CHANGELOG.md](CHANGELOG.md).

## Usage

```sh
findside index                      # opens the native folder picker
findside index --folder ~/Documents # no picker, useful for scripts
findside index --force              # ignore size/mtime and re-extract
findside index --exclude '*.log' --exclude node_modules/
findside status                     # folders, file counts, index size
findside status --problems          # skipped and failed files, with reasons
findside index --only-problems      # retry every skipped/errored row
findside index --only-failed        # retry only extraction errors
findside index --only-skipped       # retry only skipped rows

findside search "quarterly report"                    # ranked hits with snippets
findside search "type:pdf after:2025-01-01 invoice"   # filters plus terms
findside search "name:invoice 2024"                   # filename term plus content term
findside search "zebra* -draft" --limit 5             # prefix and exclusion
findside search "Scream for L" --prefix-last          # partial final word
findside search "invoice" --json                      # machine-readable output
findside search "invoice" --reveal                    # all hits in Finder
findside search "invoice" --open                      # best hit in its app
findside search "invoice" --text-index index         # use the persistent text index
findside search "invoice" --text-index walk          # always read plain text from disk

findside index --json               # newline-delimited progress events
findside status --json --problems   # machine-readable stats and problems
```

### Exclusions

The walk always skips hidden entries and unsupported extensions. On top of that, findside applies
globs from three sources, later rules winning:

1. built-in directories: `node_modules/`, `target/`, `dist/`, `DerivedData/`, `.git/`, `.build/`;
   Microsoft Office temporary `~$*` lock files are also skipped;
2. app-wide patterns from Settings, or repeated `--exclude GLOB` flags;
3. `<folder>/.findsideignore`, one pattern per line.

The syntax is a small subset of `.gitignore`: `#` comments, a leading `!` to re-include, a leading
`/` to anchor at the folder root, a trailing `/` for directories, `*` and `?` within one name, and
`**` across folders. A pattern without `/` matches any depth (`*.log`, `node_modules`). A directory
match prunes the walk, so excluded trees cost nothing to skip. On the next index pass, rows for
paths that are no longer discovered are pruned; `status --json` reports the effective patterns per
folder.

### Search syntax

| Syntax | Meaning |
|---|---|
| `invoice report` | both terms must appear |
| `"quarterly report"` | exact phrase |
| `invoic*` | prefix match (alphanumeric terms only) |
| `-draft` | exclude a term |
| `name:report` | require the term in the filename |
| `type:pdf` / `type:pdf,image` | filter by kind |
| `type:office` / `type:media` | filter by group |
| `after:2025-01-01` | modified on or after a date (UTC) |
| `before:2025-12-31` | modified before a date (UTC) |
| `folder:Projects` | folder path contains this fragment |
| `folder:"Project Files"` | quoted filter value for paths with spaces |

Filenames and contents share one FTS index, so a query can match one term in a filename and another
in the document. Filename matches rank above content-only matches. Multi-term queries are AND:
`invoice 2024` finds a file named `invoice.pdf` whose contents mention 2024. Use `name:` when a term
must be in the filename.

Results are ranked by bm25 and collapsed to one hit per file, showing the best matching snippet.
`--json` emits `{query, count, elapsed_ms, results}`; each result has `path`, `name`, `kind`,
`modified`, `match` (`name` or `content`), `start` for transcripts, an optional `snippet`,
`name_highlight`, an optional `source_location`, and the raw `score` (lower is better). Highlighted
text is wrapped in `\u0001` and `\u0002` control characters so filenames containing brackets are not
corrupted.

Extracted PDF/Office/image/audio/video text lives compressed in the index (one deflate blob per
file, see ADR-27). Plain-text files are not stored; they are read from disk on every search by
default, so new and edited files match immediately without reindexing. The walk honors the same
exclusions as indexing, uses a process-local cache, and stops after 64 MB or one second, whichever
comes first. A truncated walk is never silent: the CLI prints a note, `--json` adds
`live_text_partial`/`live_text_note`/`live_text_scanned_bytes`/`live_text_candidates`, and the app
shows a **Partial results** warning.

Indexing also writes each text file's tokens to a contentless `live_fts` table (filename, size,
mtime, and postings only; never the text). `--text-index auto` (the default) walks small corpora
and switches to that persistent index at **20,000 text files or 128 MB**; `walk` and `index` force
one path. Indexed searches still read the top hits from disk to build snippets, bounded by the same
byte budget, and keep name matches ahead of content matches. The daemon and app use the automatic
mode; they also watch each indexed folder with FSEvents, so created, edited, renamed, and deleted
files reconcile within about a second without a manual reindex. Changes made while the daemon was
stopped are replayed from the persisted event ID.

### Source locations

A content match carries a `source_location` saying where inside the file it came from. Both the CLI
(text and `--json`, field `source_location`, absent when there is no finer granularity) and the app
(a badge on the result) show it:

| File kind | Location |
|---|---|
| PDF | `page N` (1-based page number; PDFKit text or on-device OCR for image-only pages) |
| `.docx` + other word documents (`.doc`, `.odt`, `.rtf`, `.wordml`, …) | `page N (approx.)` from AppKit form-feeds; `embedded image N` for recoverable embedded images; **no Microsoft Word or other external renderer required** |
| `.docx` scanned + mixed images | native Word text retained; embedded PNG/JPEG/… images OCR'd; EMF-wrapped PDF payloads read natively; accurate rendered-page proof is not required |
| Presentations (`.pptx`) | `slide N` (native slide number) |
| Spreadsheets (`.xlsx`, `.xls`, `.ods`, …) | `SheetName, row N` (native sheet + 1-based row; blank rows still count) |
| CSV / TSV | `Sheet1, row N` (native 1-based row; blank rows still count; quoted multi-line cells supported) |
| Plain text, images, other documents | none |
| Audio / video | `start` timestamp + `source` (`audio` / `screen`) instead |

Filename-only matches have no `source_location`. AppKit form-feeds are best-effort `page N (approx.)`
locations; `embedded image N` identifies an embedded image, not a rendered `page N`. Findside does
not invoke Microsoft Word, `osascript`, external converters, or other apps. Single-page documents
show no `page 1` on approximate paths; rendered PDF documents show `page 1`. Extraction produces
one segment per PDF page, Office page, slide, embedded-image recovery, and non-empty spreadsheet,
CSV, or TSV row; still, results are collapsed to one hit per file, showing the best matching
location. This is schema v8; an existing index migrates in place. Migrations compress stored text,
move FTS to a contentless table, add watcher state, and add the plain-text token index; documents
re-extract when their extractor version changes.

## Performance

The scale target is under 10,000 files. On a synthetic tree of 10,000 small text files, using the
release binary:

| Operation | Time |
|---|---|
| First index (10,000 files, ~4.9M chars) | 1.4 s |
| Re-index with nothing changed | 0.1 s |
| Search with filters (`quarterly report -draft`) | 0.04 s |

The index was 7.3 MB. Text files are the easy case: OCR, PDF, and Speech dominate real-world runs,
which is why extraction happens once at index time and re-indexing skips unchanged files. Plain
text is not stored in `segments`; searches read those files live from disk with a bounded walk and
cache (see ADR-26), so edited text appears without a reindex. On a real 3,800-file corpus, 27.35 MB
of extracted text compressed to 5.33 MB (19.5%) and the whole database settled at **31.4 MB**;
decoding 200 blobs takes about 8 ms.

Media transcription runs in a short-lived helper process. That boundary contains a macOS Speech
bug where a failed request can retry its teardown forever and peg two cores even after indexing
finishes; the helper exits as soon as the transcript is written. Folder freshness is event-driven:
FSEvents streams reconcile changed paths within roughly a second, and a restart resumes from the
last persisted event ID. The plain-text token index is contentless,
so it costs postings but no duplicated text; `auto` only switches to it past 20,000 text files or
128 MB, where the one-second walk would otherwise return partial results.

## Why the bundled app matters

Speech recognition permission is granted per bundle identity. Running `target/debug/findside`
directly has no `Info.plist`, so the permission request has nothing to attach to. All permission
testing happens through the bundled app; see [docs/tcc-testing.md](docs/tcc-testing.md). The GUI
spawns the CLI as a child process, and macOS attributes the Speech request to the Findside bundle,
so the same grant covers probes and indexing started from the search window.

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
gui/
  Sources/Findside/      SwiftUI app, sidebar, results, indexing sheets
  Sources/FindsideCore/  process client, JSON models, highlight parsing
  Tests/                 highlight, launch, and decoding tests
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
