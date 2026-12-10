# Findside

**Search inside your files, without sending them anywhere.**

Findside is a private search app for macOS. Choose the folders you already use, and Findside
makes the words inside your documents, scans, images, and recordings searchable. There is no
account to create, no cloud library to maintain, and nothing is uploaded by default. Your files
stay where they are; Findside builds a local index beside them.

It is built for people with more files than time: students, researchers, writers, admins, small
teams, and anyone who has ever known a phrase was "in one of those PDFs somewhere."

**New here?** [Start here](#start-here) · [See what it can search](#what-findside-can-search) ·
[Read the privacy notes](#privacy-permissions-and-limits) · [Jump to the power-user guide](#power-user-guide)

## Why people choose Findside

- **It searches inside files, not just filenames.** Find a sentence in a report, a name in a
  scanned form, a line from a lecture recording, or a value buried in a spreadsheet.
- **It handles the awkward formats.** PDFs with scanned pages, Word documents, spreadsheets,
  presentations, screenshots, photos, audio, and video are all searchable in the same place.
- **It works with your existing folders.** No importing, renaming, or tagging. Point Findside at
  Documents, Downloads, a project archive, or an external drive and keep working normally.
- **It keeps up as files change.** Indexed folders are watched, so new, edited, renamed, and
  deleted files reconcile automatically. Plain-text edits appear without a reindex.
- **It takes you to the exact spot.** Results point to a PDF page, slide, spreadsheet row, or
  media timestamp, and open in the right place.
- **It is private by design.** Recognition and extraction run on your Mac with Apple's
  frameworks. No account, no telemetry, and no uploads in normal use.

## Who it's for

Findside is for anyone who keeps too much in files:

- students and researchers collecting papers, notes, and lecture recordings;
- writers, administrators, and small teams with years of documents and meeting media;
- people who scan receipts, contracts, forms, or paper documents and still need to find them;
- developers and IT folks who want a searchable local archive plus a scriptable command line.

You do not need to be technical to use the app. The command line is there when you want it.

## Start here

### Install a trusted test build

Findside is currently a **public trusted beta**, distributed as a pre-release on GitHub — not
through the App Store. Because the beta is **not notarized**, macOS may block the first launch
until you approve it.

Download the latest macOS arm64 build from
[GitHub Releases](https://github.com/raythrp/findside/releases), then:

1. Unzip the build.
2. Move `Findside.app` to your Applications folder (or `~/Applications` if you prefer not to use the
   system folder).
3. Open Findside from there.

If macOS says it cannot verify the app:

1. Click **Done** to dismiss the warning.
2. Open **System Settings → Privacy & Security**.
3. Scroll to **Security** and click **Open Anyway** next to Findside.
4. Authenticate if asked, then click **Open** in the confirmation dialog.

Only approve a build from someone you trust. macOS is right to warn you about an app it cannot
verify, and Findside is not notarized. If you prefer the command line, and you trust the build, you
can remove the quarantine flag instead:

```sh
xattr -dr com.apple.quarantine /Applications/Findside.app
open /Applications/Findside.app
```

If the app is in `~/Applications`, use `$HOME/Applications/Findside.app` in both commands. Do not
bypass Gatekeeper for a build from an unknown source.

Once the app opens:

1. Choose the folders you want to search. Documents, Downloads, Desktop, and similar folders are
   offered as suggestions.
2. Let the first index run in the background. The app stays usable while it works.
3. Type what you remember into the search field.

Indexing time depends on how much you selected. Text files are quick; scans, OCR, and long
recordings take longer. After the first pass, unchanged files are skipped, so later runs are much
faster.

You do not need Xcode, Rust, or any developer tools to use a released build. Release assets
include a SHA-256 checksum. The full tester checklist is in
[docs/trusted-beta.md](docs/trusted-beta.md).

### Build from source (optional)

Only needed if you are developing Findside or did not receive a build.

```sh
make bundle
open dist/Findside.app
```

Requirements: macOS 15 or later, Xcode command line tools, and a current stable Rust toolchain.
See [Build and test](#build-and-test) for the full set of commands.

## What Findside can search

| You have | Findside finds |
|---|---|
| **PDFs** | Text from native PDFs, plus on-device OCR for scanned, image-only, and mixed pages. Matches carry a `page N` location. |
| **Word documents** (`.docx`) | Native text, approximate page locations, and text inside embedded images. No Microsoft Word installation required. |
| **Other word-processing files** (`.doc`, `.odt`, `.rtf`, `.wordml`) | Native text and approximate page locations. |
| **Spreadsheets** (`.xls`, `.xlsx`, `.ods`) | Cell text with sheet name and row number. |
| **Presentations** (`.pptx`) | Slide text with the native slide number. |
| **Images** (PNG, JPEG, HEIC/HEIF, TIFF, BMP, GIF, WebP) | Recognized text from screenshots, photos, and scans. |
| **Audio** (MP3, M4A, WAV, AIFF, CAF, FLAC, OGG) | On-device speech transcripts with timestamps. |
| **Video** (MP4, MOV, M4V) | Speech transcripts with timestamps. |
| **Text and code** (TXT, Markdown, CSV/TSV, JSON, YAML, source files) | Full text, read directly from disk when you search. |

Scanned PDFs do not need a separate OCR step. Findside renders pages at index time and uses
Apple's on-device Vision OCR, so the words become searchable alongside the rest of your library.

## A few searches to try

```text
"lease renewal"
type:pdf after:2025-01-01 contract
name:invoice 2025
"meeting notes" -draft
type:media budget
```

The same syntax works in the app's search field and in the command line. Quotes keep a phrase
together, `name:` looks in filenames, `type:` filters by kind, `after:` and `before:` filter by
date, and a leading `-` excludes a word.

## Using Findside

The sidebar lists the folders you have indexed, and the toolbar filters results by kind. Each
result shows the filename, a content snippet with highlights, and a page, slide, row, or timestamp
badge when Findside knows where the match came from. Filename matches rank above content-only
matches. While you type, the last word is treated as a prefix, so `Scream for L` already finds
`Scream for Lulu`; the CLI exposes the same mode as `--prefix-last`.

Removing a folder from the sidebar removes Findside's index data for it. The files on disk are
never deleted.

Double-click a result to open it, or use:

| To | Press |
|---|---|
| Focus the search field | ⌘F |
| Bring Findside forward and focus search from anywhere | ⇧⌘Space |
| Quick Look the selected result | Space |
| Open the selected result | ⌘↩ or double-click |
| Open the matching PDF page | ⇧⌘P |
| Open audio or video at the matching time | ⇧⌘↩ |
| Reveal the file in Finder | ⇧⌘R |

**Open Page** shows the matching PDF page in Findside's built-in viewer, and **Open at Timestamp**
starts audio or video two seconds before the match so you hear the context. **Open Page**, **Open
at Timestamp**, **Quick Look**, and **Open in Default App** are also available from the result's
context menu. The global **⇧⌘Space** shortcut uses macOS event monitoring, so macOS may ask for
Accessibility or keyboard-monitoring permission. The in-app **⌘F**, **⇧⌘Space**, and Quick Look
shortcuts need no extra permission.

Indexing runs in the background with progress and cancellation. **Help → Problems** opens a sheet
that mirrors the command-line problem report.

## When indexing needs a little help

An indexing run reports four outcomes: indexed, unchanged, skipped, and error. One bad file never
stops the rest of the run. Open **Help → Problems** (or run `findside status --problems`) to see
what was skipped or failed and why.

- **A permission denial** includes a hint for System Settings → Privacy & Security. The walk
  continues, and unfinished runs do not prune files that merely could not be read.
- **An evicted iCloud file** appears as a hidden `.<name>.icloud` placeholder. It is recorded as
  skipped until you download it; the next pass sees the real file.
- **A corrupt or unreadable file** is recorded as an error with the framework's message. Fix the
  file, then retry it explicitly.
- **A partly readable PDF** keeps its native text plus any recovered pages, is marked as an error
  with a page and reason, and appears in Problems. Findside does not pretend the extraction was
  complete or quietly drop the file's matches.
- **Media is skipped** with one shared reason when Speech recognition is unavailable, rather than
  retried once per file.

Normal and automatic reindex passes never retry problem rows. Retrying is always explicit: use
**Retry Problems**, **Retry Failed**, or **Retry Skipped** in the app, or the matching
`--only-problems`, `--only-failed`, and `--only-skipped` command-line flags. A retry visits only
the selected problem rows in folders that have them; it does not walk, prune, or mark the rest of
the folder as freshly indexed.

## Privacy, permissions, and limits

- The index lives in `~/Library/Application Support/Findside/`, outside the folders you index.
- Extracted text and transcripts never leave the machine by default. Vision OCR, PDFKit, AppKit,
  and speech recognition run locally.
- There is no account, telemetry, or automatic upload. Problem reports are local too.
- Speech recognition uses on-device transcription. It requires macOS Dictation and language
  assets; if a language cannot be recognized locally, media is skipped rather than sent to
  Apple's servers.
- `--allow-network` is a testing escape hatch that can allow Apple's speech servers. The app never
  sets it during normal use.
- Findside never modifies your source files.

A few honest limits:

- **macOS 15 or later.** Apple Silicon is verified; Intel builds are not tested yet.
- **Scans, OCR, and media take time.** The first index of a large scanned or recorded archive can
  be slow. Unchanged files are skipped on later runs.
- **Recognition quality varies.** OCR and transcription depend on the source and installed
  language assets. Search is strongest for Latin-script text; CJK segmentation is a known gap.
- **Unsupported and hidden files are not indexed.** `.findsideignore` and built-in exclusions
  keep project trees and temporary files out of the way.
- **The beta is not notarized.** macOS may ask you to confirm the first launch.

## Power-user guide

If you just want to use the app, you can stop here. The rest is reference material for the
command line, filters, exclusions, and development.

### Command line

The CLI is bundled alongside the app and works without the GUI:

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
findside probe path/to/file         # inspect one file without touching the index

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

These examples assume `findside` is on your `PATH`. From a local build, use
`dist/Findside.app/Contents/MacOS/findside`, or add that folder to your `PATH`.

Use `--db PATH` on any command to point at a different database, which keeps tests and throwaway
indexes away from the real one. Set `FINDSIDE_DB` to point the app at a throwaway index.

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

Filenames and contents share one index, so a query can match one term in a filename and another
in the document. Multi-term queries are AND: `invoice 2024` finds a file named `invoice.pdf`
whose contents mention 2024. Use `name:` when a term must be in the filename.

Results are ranked by bm25 and collapsed to one hit per file, showing the best matching snippet.
`--json` emits `{query, count, elapsed_ms, results}`; each result has `path`, `name`, `kind`,
`modified`, `match` (`name` or `content`), `start` for transcripts, an optional `snippet`,
`name_highlight`, an optional `source_location`, and the raw `score` (lower is better). Highlighted
text is wrapped in `\u0001` and `\u0002` control characters so filenames containing brackets are
not corrupted.

### Exclusions

The walk always skips hidden entries and unsupported extensions. On top of that, Findside applies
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

### Where a match came from

A content match carries a `source_location` saying where inside the file it came from. Both the
CLI (`source_location` in text and JSON) and the app (a badge on the result) show it:

| File kind | Location |
|---|---|
| PDF | `page N` (1-based page number; native PDF text or on-device OCR for scanned and mixed pages) |
| `.docx` | `page N (approx.)` from AppKit form-feeds; `embedded image N` for recoverable embedded images |
| Other word-processing files | `page N (approx.)` from AppKit form-feeds |
| Presentations | `slide N` (native slide number) |
| Spreadsheets | `SheetName, row N` (native sheet + 1-based row) |
| CSV / TSV | `Sheet1, row N` (native 1-based row; quoted multi-line cells supported) |
| Plain text, images, other documents | none |
| Audio / video | `start` timestamp + `source` (`audio` / `screen`) |

Filename-only matches have no `source_location`. AppKit form-feeds are best-effort approximate
pages; `embedded image N` identifies an embedded image, not a rendered page. Findside does not
invoke Microsoft Word, `osascript`, or external converters. Results are collapsed to one hit per
file, showing the best matching location.

### Keeping the index fresh and fast

The index is incremental: a file whose size and modification time are unchanged is not re-read.
An interrupted run resumes from the previous state, so completed files are not redone unless they
changed. FSEvents keeps each indexed folder current; created, edited, renamed, and deleted files
reconcile within about a second, `.findsideignore` changes trigger a full rescan, and a restart
replays persisted event IDs. `index --force` re-extracts everything.

Files that disappear are removed from the index only when the whole folder walk completed without
errors, so an unreadable directory never looks like a mass deletion. Existing indexes migrate in
place. A file whose extractor version changes is re-extracted once; `PDF_EXTRACTOR_VERSION` is
bumped when PDF extraction changes.

Extracted PDF, Office, image, audio, and video text lives compressed in the index (one deflate
blob per file). Plain-text files are not stored; they are read from disk on every search by
default, so new and edited files match immediately without reindexing. That walk honors the same
exclusions, uses a process-local cache, and stops after 64 MB or one second, whichever comes
first. A truncated walk is never silent: the CLI prints a note, `--json` adds
`live_text_partial` / `live_text_note` / `live_text_scanned_bytes` / `live_text_candidates`, and
the app shows a **Partial results** warning.

Indexing also writes each text file's tokens to a contentless `live_fts` table (filename, size,
mtime, and postings only; never the text). `--text-index auto` (the default) walks small corpora
and switches to that persistent index at **20,000 text files or 128 MB**; `walk` and `index` force
one path. Indexed searches still read the top hits from disk to build snippets, bounded by the same
byte budget, and keep name matches ahead of content matches.

## For developers

### Build and test

```sh
make hooks      # one-time: install the pre-push guard for main
make check      # fmt + clippy + Rust tests + Swift tests
make build      # release CLI binary
make gui        # release SwiftUI app, without bundling
make bundle     # native app + strict ad-hoc/stable codesigning
make fixtures   # synthetic inputs in fixtures/generated/
make test-samples
```

`make test-samples` runs every extractor over the fixtures plus any files in `Test Samples/` and
writes `Test Samples/RESULTS.md`. Drop your own documents into `Test Samples/` to exercise real
inputs; the folder and its output are git-ignored. `fixtures/generated/corrupt.*` exercises the
error and skip paths and is expected to appear in the results, not as a regression.

For small trusted testers, see [docs/trusted-beta.md](docs/trusted-beta.md).
`make package-trusted-beta` builds a versioned, unnotarized ZIP; no paid release services are
required. Changes are recorded in [CHANGELOG.md](CHANGELOG.md).

### Architecture

Findside is a Rust command-line engine plus a native SwiftUI app. The app starts one persistent
`Contents/MacOS/findside-engine serve` child for search, status, and indexing. There is no FFI and
no second extraction path. Launch arguments that name a CLI command are forwarded, so
`open -a dist/Findside.app --args probe …` still exercises the CLI and its TCC attribution.

Extraction uses Apple's own frameworks: Vision for OCR, Speech for transcription, PDFKit for PDFs,
AppKit for legacy Office formats, and AVFoundation for media. Text lives in SQLite with FTS5
ranking, compressed segment blobs, and a contentless live-text token index. The index is
incremental and event-driven, not rebuilt from scratch on every search.

The bundled app matters for permissions: Speech recognition is granted per bundle identity.
Running `target/debug/findside` directly has no `Info.plist`, so the permission request has
nothing to attach to. All permission testing happens through the bundled app; see
[docs/tcc-testing.md](docs/tcc-testing.md).

### Performance

The scale target is under 10,000 files. On a synthetic tree of 10,000 small text files, using the
release binary:

| Operation | Time |
|---|---|
| First index (10,000 files, ~4.9M chars) | 1.4 s |
| Re-index with nothing changed | 0.1 s |
| Search with filters (`quarterly report -draft`) | 0.04 s |

The index was 7.3 MB. Text files are the easy case: OCR, PDF, and Speech dominate real-world runs,
which is why extraction happens once at index time and re-indexing skips unchanged files. On a
real 3,800-file corpus, 27.35 MB of extracted text compressed to 5.33 MB (19.5%) and the whole
database settled at **31.4 MB**; decoding 200 blobs takes about 8 ms.

Media transcription runs in a short-lived helper process. That boundary contains a macOS Speech
bug where a failed request can retry its teardown forever and peg two cores even after indexing
finishes; the helper exits as soon as the transcript is written. Mixed-page PDF benchmarking is
documented in [docs/pdf-mixed-ocr-benchmarks.md](docs/pdf-mixed-ocr-benchmarks.md).

### Project layout

```text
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

### Project status and docs

Findside is in trusted beta. Core indexing, search, the native app, compressed storage, and
event-driven freshness are implemented; it is not notarized and is not distributed through the
App Store. Use `make check` before sending changes.

- [Design decisions (ADRs)](docs/decisions.md)
- [Trusted beta guide](docs/trusted-beta.md)
- [TCC and permission testing](docs/tcc-testing.md)
- [Mixed-page PDF OCR benchmarks](docs/pdf-mixed-ocr-benchmarks.md)
- [Changelog](CHANGELOG.md)
