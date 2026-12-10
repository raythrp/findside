# Decisions

Short architecture decision records. Each entry says what was chosen and what it costs, so the
trade-off does not have to be rediscovered later.

## ADR-1: macOS only, native frameworks first

**Decision.** Target macOS 15+ and build on `objc2-*` crates over Vision, Speech, PDFKit, AppKit,
AVFoundation, and UniformTypeIdentifiers. Pure-Rust crates are used only where no native text API
exists (`calamine` for spreadsheets, `zip` + `quick-xml` for PPTX) or for generic infrastructure.

**Why.** OCR and transcription quality is the product. Apple's on-device models are already
installed, require no model downloads, and keep content local.

**Cost.** No portability. Objective-C FFI means `unsafe` and autorelease pools, and the toolchain
must be tested on real macOS versions, not just in CI.

## ADR-2: CLI first, packaged as a real `.app`

**Decision.** The first interface is a CLI. The command on `PATH` is a shim that execs
`Findside.app/Contents/MacOS/findside`.

**Why.** Extraction quality and permissions are the risky parts; a GUI would hide them behind
more code. The `.app` wrapper is not optional cosmetic packaging: TCC attributes speech permission
to a bundle identity, and a bare binary has no `Info.plist` for `NSSpeechRecognitionUsageDescription`.

**Cost.** Two artifacts to keep in sync (shim + bundle), and a codesigning step in the dev loop.

## ADR-3: SQLite + FTS5 for storage and search

**Decision.** One SQLite database in `~/Library/Application Support/Findside/index.sqlite`, WAL
mode, FTS5 with an external-content table over `segments`.

**Why.** Metadata, extracted text, ranking, and snippets in one transactional file. Deletion and
incremental reindex are `DELETE`/`INSERT`, not index surgery. `rusqlite` bundles SQLite, so there
is nothing for the user to install. A future `sqlite-vec` extension can add embeddings without a
second store.

**Considered.** Tantivy gives better ranking features but needs a separate metadata store and
hand-written commit/delete/versioning logic. Plain-text sidecars are inspectable but have no
ranking or consistency guarantees.

**Cost.** FTS5's tokenizer choice is baked into the index; changing it later requires a reindex.

## ADR-4: Latin-script tokenization only

**Decision.** `unicode61 remove_diacritics 2`. English and other Latin-script content is the
supported target. CJK content is not segmented correctly.

**Why.** Smallest index and predictable bm25 behavior for the expected corpus.

**Cost.** If CJK becomes a requirement, switch to the `trigram` tokenizer (or a dual-index scheme)
and reindex from scratch. This was accepted knowingly.

## ADR-5: Extraction happens at index time, never during search

**Decision.** Selecting a folder starts a background indexing pipeline that extracts text, OCRs
images, and transcribes media. Search only queries the index.

**Why.** OCR and Speech are far too slow for query latency, and Speech tasks are rate-limited.
Index-time work also makes results stable and repeatable.

**Cost.** Results are only as fresh as the last index pass. There is no filesystem watcher;
freshness comes from incremental reindex on app open or an explicit reindex. Amended by ADR-26:
plain text is now read live at search time, while slow extraction (OCR, PDF, Office, Speech) still
happens only at index time.

## ADR-6: Video support is native containers only, with frame OCR

**Decision.** `mp4`, `mov`, and `m4v` contribute audio-track transcription *and* on-screen text.
`mkv`, `avi`, and `webm` are skipped with an explicit reason. Frame OCR is on by default and does
not require Speech; a silent video is indexed from frames alone. `mkv`/`avi`/`webm` are not routed
through any external decoder.

**Why.** AVFoundation can demux the supported containers with no external tooling. Adding ffmpeg
would break the native-frameworks constraint for a minority of files.

**Cost.** Matroska users get no coverage. Video OCR costs more CPU than audio-only and is bounded
(see ADR-16).

## ADR-7: On-device Speech, chunked

**Decision.** Export roughly 8-second M4A chunks with `AVAssetExportSession` and transcribe each
with `SFSpeechURLRecognitionRequest` using `requiresOnDeviceRecognition = true` when supported.
Chunk offsets are added back to timestamps. If a locale is not available on-device, the file is
skipped rather than sent to Apple's servers.

**Why.** On-device recognition keeps personal audio local. Testing a 2-minute cinema-listings MP3
showed that 50-second URL requests silently returned only the final utterance of each clip; 8
second clips captured the full recording. The shorter ceiling is empirical, not documented.

**Cost.** More moving parts (export, chunk, cleanup), more recognition tasks, and approximate
timestamps at boundaries. Transcribing hours of media is expensive; the pipeline needs a visible
queue and a duration cap.

## ADR-8: One global index, outside the selected folder

**Decision.** The database is global and lives in Application Support. Folders are rows, not
database locations. The app is unsandboxed for now; security-scoped bookmarks are a later concern.

**Why.** Indexing a read-only volume still works, the user's folder is not polluted, and multiple
folders are a schema row rather than a schema change.

**Cost.** The index is not portable with the folder. Sandboxing later requires bookmarks and
`startAccessingSecurityScopedResource`.

## ADR-9: Split Office backends

**Decision.** `.doc`/`.docx`/`.odt`/`.rtf` load through AppKit `NSAttributedString` on a
main-thread executor. `.xlsx`/`.xls`/`.ods` use `calamine`. `.pptx` uses `zip` + `quick-xml`.
Legacy `.ppt` is unsupported.

**Why.** `NSAttributedString` is the only reader that handles legacy `.doc`, and it is already
installed. Spreadsheets have no native text API. Slide XML is simple enough that a parser is
cheaper than any dependency.

**Cost.** AppKit document loading is not documented as thread-safe, so those calls need a main
thread hop. HTML is deliberately excluded from that path because it can fetch remote resources.

## ADR-10: Ad-hoc signing during development

**Decision.** `make bundle` assembles `dist/Findside.app` and signs it ad-hoc unless
`CODESIGN_IDENTITY` is set. Permission tests launch the bundle through
`open -a ... --args`, and the `scripts/findside` shim execs the bundled binary for normal use.

**Why.** No Apple Development identity is configured on the development machine, but the bundle is
still required: `NSSpeechRecognitionUsageDescription` must come from an `Info.plist`, and TCC needs
a bundle identifier to attach the grant to.

**Cost.** An ad-hoc signature changes on every rebuild, so a Speech grant can be forgotten between
builds. Pin a real identity before long indexing runs. Launching the binary directly from a terminal
is not a valid permission test; LaunchServices must start it as an app.

## ADR-11: Incremental index by size and modification time

**Decision.** A file is re-extracted only when its size or modification time differs from the last
run, unless `--force` is passed. Hidden files and directories are skipped. Rows for missing files
are deleted only after a walk with no directory errors.

**Why.** Re-OCRing and re-transcribing an unchanged tree is the expensive part of indexing, and the
file count target is small enough that a full walk is still cheap. Size plus nanosecond mtime is a
standard, dependency-free change check. Skipping hidden entries keeps `.git`, caches, and
`.DS_Store` out of the index. Deferring deletion avoids turning a transient permission error into a
mass prune, while a clean walk still converges after real deletions.

**Cost.** Editors that preserve both size and mtime can hide an edit until `--force`; a content hash
would catch that at the price of reading every file on every run. A file that is present but
unreadable is recorded as an error and retried on the next run.

## ADR-12: Small query grammar, bm25, one hit per file

**Decision.** Search accepts bare terms (all required), quoted phrases, alphanumeric prefixes, and
negated terms. Filters cover `type:`/`kind:`/`ext:`, `after:`, `before:` (UTC dates), and
`folder:` path fragments. Every user term is quoted before it reaches FTS5, so FTS operators cannot
be injected. Results are ranked with bm25, collapsed to the best segment per file, and rendered
with FTS5 snippets. The search window passes `--prefix-last`, which makes the final term a prefix
while the user is still typing; the CLI keeps exact terms by default.

**Why.** Most searches are a few words, and implicit AND plus phrases covers them without exposing
FTS5's operator grammar or its syntax errors. Quoting also makes punctuation-heavy searches such as
URLs safe. Collapsing to one hit per file matches how people think about documents, and bm25 ranks
the segment that best explains the match rather than the file's longest paragraph.

**Cost.** There is no `OR`, field-scoped search, or fuzzy matching in M2. Filters apply to file
metadata and folder path only; name search and regex are future work. Raw bm25 scores depend on
corpus statistics, so they are exposed in `--json` but never shown as a user-facing number.

## ADR-13: Failures are recorded, not fatal

**Decision.** Every file ends in one of four states: indexed, unchanged, skipped, or error.
`status --problems` lists the latter two with their reasons, errors first. Permission failures add a
hint about System Settings. Evicted iCloud files are detected from their hidden `.icloud` stubs and
recorded as skipped with a download hint. Media is skipped with one shared reason when Speech is
unavailable, checked once per run instead of once per file.

**Why.** A personal folder always contains something unreadable: a protected directory, a
half-downloaded document, a corrupt export. Aborting the run or silently dropping the file both
hide the problem. Recording a reason makes the gap visible and makes the next run self-healing,
because skipped and errored files are retried. Checking Speech once avoids thousands of identical
failures and keeps the run fast when media cannot be transcribed at all.

**Cost.** The index can contain rows with no searchable text, so counts and file totals differ. A
clean walk is still required before missing files are pruned, which means a directory that stays
unreadable keeps its old rows until access is restored. iCloud detection relies on the documented
stub naming convention rather than a framework query.

## ADR-14: Filenames live in the content FTS index

**Decision.** `segments_fts` indexes two columns, `name` and `text`. Every content segment carries
the file's basename, and skipped or failed files get one synthetic name-only segment. Bare query
terms match either column, so all terms may be spread across a filename and its content. Name
matches are ordered ahead of content-only matches. `name:term` scopes a term to the filename.

**Why.** A separate filename index would be simpler, but `invoice 2024` would fail to match a file
named `invoice.pdf` whose text mentions 2024. Keeping both fields in one FTS row preserves normal
AND semantics and lets bm25 weight the filename column. Name-only rows keep broken and skipped
files discoverable by name, which is usually what a user wants when a file cannot be parsed.
Amended by ADR-26: plain-text rows no longer get synthetic name-only segments; the live walker
matches their filenames instead.

**Cost.** The basename is repeated once per content segment, which is negligible at the 10k-file
scale. The FTS table is rebuilt during the v1 → v2 migration instead of incrementally altered.
Search results expose raw highlight markers (`\u0001` and `\u0002`) so the CLI and GUI can render
them without confusing brackets in filenames for match boundaries.

## ADR-15: The SwiftUI app drives the CLI as a child process

**Decision.** The bundle has two executables: `Contents/MacOS/FindsideApp` is the SwiftUI app and
`Contents/MacOS/findside` is the existing CLI. The app owns no extraction or SQL logic. It starts
the CLI for `search` and `status`, and streams `index --json` events from a long-lived child
process. Launch arguments that name a CLI command are forwarded and their exit status is
propagated, so `open -a Findside --args probe …` continues to test the CLI path. The GUI composes
filters as ordinary query terms (`type:pdf`, `folder:"…"`), which keeps one query grammar.

**Why.** Reimplementing extraction in Swift would duplicate every framework call and every failure
mode. A process boundary is cheap at the 10k-file scale, keeps the engine testable from the
terminal, and makes a hung extraction killable by terminating one child. The distinct executable
names avoid a collision on case-insensitive volumes.

**Cost.** Each keystroke starts a process after a debounce, which is acceptable at this scale but
rules out incremental result streaming from a single search. Index cancellation terminates the
child, so a partially written SQLite transaction rolls back; already committed files remain.
The app is unsandboxed and ad-hoc signed. A TCC spike confirmed that the CLI child inherits the
Findside bundle's Speech attribution; a future sandbox or helper redesign must re-check that,
because a separately registered helper would get its own grant.

## ADR-16: Video on-screen text via sampled frame OCR, timestamped playback

**Decision.** Video gets its own extractor. `AVAssetImageGenerator` samples frames across the whole
duration at ~2-second intervals, applies preferred track transform, downscales to 1920px, and runs
the same Vision OCR used for images (`recognize_cgimage`). Consecutive frames whose normalized text
is unchanged are merged; only distinct text is stored. Each segment keeps `start` set to the actual
frame time and `source = 'screen'`; audio transcripts keep `source = 'audio'`. Audio transcription is
retained when a video has an audio track; a silent video is not an error. A per-file frame cap
(~600) bounds cost and spreads samples to cover the duration. A video with neither audio text nor
on-screen text is recorded `skipped: no extractable text`. On-device only; no new permissions.

**Why.** On-screen text is often the only content in screencasts and silent recordings. Reusing
Vision OCR avoids a second OCR backend. Sampling every ~2s is a practical recall/cost tradeoff;
dedup keeps static screens from filling the index. `start` already existed for audio timestamps.

**Cost.** OCR per frame is CPU-heavy; coverage is approximate and can miss brief text between
samples. OCR errors on busy frames are tolerated; a frame that cannot be decoded is skipped, and
only a video where no frame can be read at all errors.

## ADR-17: Database v3, per-extractor version, segment source

**Decision.** Schema v3 adds `segments.source` (`audio` / `screen` / empty) and a per-file
`files.extractor_version`. A migration chain runs v1→v2→v3. Each kind has its own extractor
version; the document and audio versions are unchanged from v2, while video is bumped, so existing
unchanged videos re-extract once on the next run without re-OCRing documents or re-transcribing
audio. `--force` still forces a full re-extract. `source` is exposed in `search --json`; ranking is
unchanged.

**Why.** A new extractor must invalidate only the kind it affects. A schema migration is safer than
asking users to rebuild the index, and re-extracting everything would waste Speech budget.

**Cost.** One-time re-OCR of existing videos on upgrade. Source is a flat label; per-segment
confidence is not stored.

## ADR-18: In-app AVKit timestamp playback

**Decision.** Timed media results show `0:50 · On screen` or `0:50 · Spoken`. Double-click (or
**Play**) opens a native AVKit `VideoPlayer` sheet that seeks to `max(0, start - 2s)` and plays.
**Open in Default App** remains in the context menu; the CLI still has `--open`/`--reveal`.
`NSWorkspace.open` cannot seek, so in-app playback is used for the precise moment.

**Why.** Precise timestamps are only useful if the user can land on them. Native AVKit needs no
extra permission and no bundled player.

**Cost.** Two playback paths to maintain; the sheet does not share state with an external app.

## ADR-19: Persistent `findside serve` daemon, per-folder cancellation

**Decision.** The GUI keeps one `findside serve` child alive and speaks NDJSON JSON-RPC over
stdio. `search`, `status`, `indexFolder`, `addFolder`, `cancelIndex`, `removeFolder`, `ping`, and
`shutdown` share the process. Requests carry numeric ids; indexing replies with `start`,
`discovered`, `file`, `warning`, `removed`, and `done` events under the same id and finishes with a
summary `result`. `addFolder` acknowledges immediately and continues in the background. Each
folder owns a task keyed by its canonical path, so adding or removing one folder never cancels
another. Pause cancels the request id (not the whole folder) before resuming; a stale pause can
therefore not kill a newer resume. All connections share a process-wide SQLite write gate: opens,
file transactions, folder removal, WAL checkpoint, and `VACUUM` serialize, while extraction still
runs in parallel. If the daemon is unavailable or exits, the GUI falls back to the one-shot CLI.

**Why.** Starting `findside search` for every keystroke was simple but paid process startup on each
query and made cancellation coarse. A single daemon keeps the SQLite page cache warm, lets status
and search overlap an indexing run, and gives cancellation a folder granularity. A per-folder key is
required because onboarding adds several folders at once. The write gate removes
`database is locked` races during schema creation and `VACUUM` without serializing the expensive
extraction step.

**Cost.** The daemon is another lifecycle to manage: the GUI must fail hung requests, route events
by id, and restart after Reset. The protocol is internal, so it can change with the GUI. A crashed
daemon falls back to one-shot CLI behavior until relaunch. Live filesystem watching is deliberately
not implemented: the app is expected to be closed between sessions, so a watcher would have nothing
to observe. Freshness still comes from incremental reindex on open or explicit Reindex.

## ADR-20: Exclusions use a small gitignore subset, applied before the walk

**Decision.** The walk always skips hidden entries and unsupported extensions, then applies
exclusion globs from built-in project directories, app-wide Settings patterns (or repeated
`--exclude` flags), and a per-folder `.findsideignore`. Later rules win, so `!pattern` can re-include
an earlier match. A pattern without `/` matches any path component; a pattern with `/` (or a
leading `/` anchor) is relative to the folder. `*` and `?` stay within one component and `**` spans
components. Directories are matched before `WalkDir` descends, so excluded trees are not traversed.
Excluded rows are pruned on the next clean walk; an unreadable `.findsideignore` is reported as a
walk error and disables pruning for that pass.

**Why.** Content indexes over real folders otherwise drown in dependency and build output.
Reusing `.gitignore` habits makes the rules predictable without taking on a full gitignore parser
or a new dependency. Pruning at the directory level is what keeps `node_modules` cheap.

**Cost.** The syntax is intentionally incomplete: no `[abc]` classes, no nested ignore files, and a
negated file cannot be rescued if its parent directory was already pruned. Patterns are
case-insensitive, matching the usual macOS volume. There is no persistent count of excluded files;
`status` reports the effective rules and each run reports how many entries were skipped.

## ADR-21: Problem retries are explicit, filtered passes

**Decision.** Problem rows (`skipped` or `error`) are retried only by an explicit user action:
**Retry Problems**, **Retry Failed**, or **Retry Skipped** in the app, or
`index --only-problems`, `--only-failed`, `--only-skipped`. The pass reads the selected relative
paths from the database, filters the scan to exactly those rows, and visits nothing else. It does
not prune missing rows and does not update the folder's last-indexed timestamp. Normal and
background passes keep `skip_problems` on, so they never revisit a recorded problem. `status
--problems` reports each row with its owning folder so the app can group retries per folder.

**Why.** Automatic retries would reintroduce the cost and noise that made `skip_problems` useful:
an evicted iCloud stub or a denied permission would be re-attempted on every app launch, and a
corrupt PDF would fail forever. Separating "never retry" from "retry only these rows" keeps the
background pass cheap while giving the user a deliberate repair action. Scoping to problem rows
also means retrying cannot accidentally index a new file or delete a healthy row.

**Cost.** A retry cannot discover files that were never recorded, and it cannot fix a skip whose
cause has not changed. The UI must reload `status` to see the new result. Retry buttons are per
run, not queued: if a folder is already indexing, that folder is skipped with a note. The CLI
exposes the same three filters, which are mutually exclusive with `--skip-problems`.

## ADR-22: Per-segment source locations (provenance)

**Decision.** Segments carry an optional `source_location` string recording where in a file the content
came from. Extractors populate it as follows: PDFs emit one segment per non-empty page with
`page N`; word-processing documents split on form-feed page breaks from AppKit with `page N (approx.)` when
more than one page has text; `.docx` embedded images are OCR'd in scanned + mixed documents and
reported as `embedded image N`, including supported PNG/JPEG/… images and EMF-wrapped PDFs; `.pptx` emits one segment per slide with `slide N` from the native
slide number; spreadsheets emit one segment per non-empty row with `SheetName, row N`, where `N`
is the native 1-based row number in the sheet. CSV and TSV, which are plain-text kinds, emit one
segment per non-empty row with `Sheet1, row N`, keeping quoted multi-line cells and native blank-row
numbers. Other plain text, images, and media leave `source_location`
empty. Timed media already carry `start` + `source`. Schema v4 adds `segments.source_location`; existing
indexes migrate in place. `IMAGE`, `AUDIO`, and `VIDEO` extractor versions are unchanged; `TEXT`, `PDF`, `WORD`, `SHEET`, and `SLIDES` are bumped so a single re-extraction backfills locations (`TEXT` for CSV/TSV per-row extraction).

**Propagation.** `search` returns `source_location` on hits whose best matching segment is content (not a
filename-only match); the CLI prints it on content hits in text mode and emits `source_location` in
`--json`; `serve` includes `source_location`; the app shows it as a badge on the result. Results remain
one hit per file, still collapsed to the best matching segment.

**Why.** "Which page/slide/row was that?" is the first question a content match raises, especially
in long documents and large sheets, and provenance is cheap metadata stored once at extraction
time. Storing a human-readable label per segment keeps schema, FTS contract, CLI, and GUI simple;
structured sub-fields (sheet vs row vs column, printed page numbers, OCR regions) can be added
later if needed. Recording per-row segments improves match locality as well as provenance.

**Cost.** Spreadsheets index one segment per row instead of one per sheet, which increases segment
counts for large workbooks. `.docx` page numbers are AppKit form-feed estimates, not verified rendered-page
provenance; embedded-image provenance is separate. Single-page approximate documents show no `page 1`.
Re-extraction is required once to populate locations on existing indexes.

## ADR-23: Scanned PDF OCR, off-main Office reads, and `~$` lock exclusion

**Decision.** Three corrections keep native document indexing reliable.

1. **Word extraction no longer imposes `MainThreadMarker`.** Findside `serve` indexes each folder on
   a worker thread. AppKit document reading used by `.doc`, `.docx`, `.odt`, `.rtf`, and `.wordml`
   does not require Findside to pre-reject those workers. `read_word_processing()` remains inside an
   autorelease pool. The existing per-page `source_location` pipeline remains in use; `.docx` uses `page N (approx.)`
   form-feeds plus `embedded image N`; no renderer-owned document is opened. Tests cover extraction off the main thread and a real `serve` `indexFolder` request.

   The earlier `AppKit document loading must run on the main thread` failures were caused by this
   Findside check, not by corrupt documents. On a scan of `Internship`, removing only the check
   recovered all previously failed word files whose pages contained extractable content; the rest
   were `no extractable text`, not read errors.

2. **Image-only + mixed PDF pages use Vision OCR.** Every page is rendered. PDFKit native text is
   retained. Pages whose `page.string()` is empty use OCR output; mixed pages append OCR-only lines
   after native text. Conservative exact + normalized duplicate filtering avoids repeating lines
   already present; appended OCR does not replace correct native output. Rendering uses PDFKit
   `CropBox`, Core Graphics, **200 DPI**, a **white background**, `page.transformContext_forBox`, and
   `page.drawWithBox_toContext`; output per side is capped at **5,000 px** to bound memory. The
   rendered `CGImage` goes to existing on-device `macos::ocr::recognize_image`. Lines retain `page N`
   source location + PDF reading order. Truly blank pages still produce no text. Locked/corrupt PDFs
   fail. **Rendering + OCR failure on any page marks whole file `error`, records `page N` + stage +
   cause, retains native + already-recovered + other-page output, exposes `Problems`, and requires
   explicit retry; it is not recorded as complete.** No per-page `Problems` schema is added.

3. **Microsoft Office `~$*` temporary locks are excluded.** `scan::collect` rejects entries whose
   file name starts with `~$`. These 165-byte or shorter owner-lock stubs are not source documents;
   `.xlsx` locks otherwise fail as invalid ZIP, and `.docx`/`.doc`/`.rtf` locks otherwise add noise.
   Because `~$` files are no longer discovered, a normal clean rescan prunes previously indexed or
   problem rows. A retry-only pass cannot remove them.

**Why.** The first issue blocked hundreds of valid Office documents in normal app-driven indexing.
The second makes scanned PDFs searchable without external tools while preserving provenance. The
third removes false problems created by Office temporary files, not by Findside. All processing
remains local; no network OCR or external converter is added. Scanned + mixed `.docx` OCR is documented in
ADR-24.

**Cost.** Every mixed page pays rendering + OCR + merge time in addition to native extraction;
image-only pages retain rendering + OCR; native-only pages incur supplemental OCR. Per-page memory
remains bounded + render scale reduced. Appended lines can contain OCR noise; native lines are not
lost. OCR quality depends on scan quality, fonts, language, rotation + Vision recognition. Multi-page
documents + scans take substantially longer; measured PR3 benchmark results determine whether an
image-detection optimization is justified. Scanned + mixed Word pages use native embedded-image OCR;
rendered-page accuracy is not required. Findside does not infer `OCR` vs `text layer` in
`source_location`; it records location, not extraction method. CJK-specific changes are not included.

**Recovery.** Back up `~/Library/Application Support/Findside/index.sqlite`, rebuild Findside, run a
normal rescan of affected folders, or use **Retry Failed** for existing `error` rows and
**Retry Skipped** for scanned `no extractable text` PDFs. Normal `skip_problems` passes do not retry
problems implicitly. **Retry Failed** alone does not prune `~$`; run a normal clean rescan.

## ADR-24: Native scanned + mixed DOCX, embedded images, honest provenance

**Decision.** `.docx` extraction remains entirely inside Findside + macOS. It does **not** invoke
Microsoft Word, `osascript`, LibreOffice, `textutil`, external converters, network services, or any
other application, and it requires no permission grant for another app.

### Content coverage

Every DOCX package is read natively:

1. AppKit `NSAttributedString` supplies native Word text when present; native and embedded content
   are retained for mixed documents.
2. Supported embedded `word/media/*` images are extracted to temporary files and OCR'd with existing
   on-device Vision. Supported formats include **PNG, JPEG, TIFF, GIF, BMP, WebP, HEIC, HEIF**.
3. **Scanned-only** DOCX, where no native `<w:t>` text exists, are supported when text-bearing
   images are embedded. **Mixed** DOCX retain native text and add newly recovered image text.
4. Some Office EMF files contain a complete rendered PDF payload. Native extraction finds `%PDF`
   through final `%%EOF`, extracts it to a temporary `.pdf`, and uses Findside’s PDFKit + scanned
   PDF OCR pipeline. Plain EMF / WMF / SVG / OLE payloads without such a payload are skipped, not
   rendered through another app.
5. Originals are read-only; temporary images/PDFs/artifacts are removed on success and failure.

### Location + extraction version

- Native approximate location: `page N (approx.)` from AppKit form-feeds when multi-page.
- Embedded-image location: `embedded image N`, package order; **not** `page N`.
- No accurate rendered `page N` is invented. Accurate rendered-page accuracy is explicitly not a
  blocker; currently printed/approximate page numbering may be wrong.
- Source location remains `source_location`, propagated through FTS, CLI `source_location`, serve
  `source_location`, and the app. No schema change.
- `WORD_EXTRACTOR_VERSION` **1 → 2** triggers one re-extraction so existing image-only `.docx`
  rows are backfilled. Filename-only matches still have no `source_location`.
- Truly empty documents remain `no extractable text`; corrupt packages report errors only when
  neither native nor embedded content can be recovered; unsupported embedded payloads do not discard
  native content.

### Findings from native verification

- Generated scanned `.docx` + OCR test.
- Generated mixed `.docx` test: native + embedded phrase both found.
- Real scanned `.docx` samples + actual image-only test cases in `Internship`.
- Census of **810 `.docx`** files: **265** no-native-text documents; all **265** have embedded media;
  **1,375** supported images across those documents all produced Vision OCR output in scratch tests.
- Across all DOCX, embedded formats were PNG + JPEG + EMF; every currently no-native-text `.docx`
  has supported embedded image content (including EMF in documents with other content).
- Two EMF payloads in one DOCX contain complete PDF; sample inner PDF extraction produces output.
- A patched scratch clone with renderer invocation removed verified scanned + mixed `.docx`; original
  repository was not modified during investigation. No Internship source backups are used.

### Long per-file work + progress

Large image-only/mixed DOCX can contain hundreds of embedded screenshots. Extraction is CPU-bound;
**not all pages or images can safely be skipped**. A file-level progress event cannot advance until
native + embedded extraction for that DOCX returns. Findside therefore also emits
`subProgress { done, total, path, unit: "embedded image" }` after each embedded supported image
(including skipped unsupported EMF payloads), plus `done: 0`. CLI `subProgress`, serve
`subProgress`, and app `embedded image N/N` show motion **without changing output**.

For standalone embedded DOCX images, Findside uses accurate Vision recognition + language correction
but disables **automatic per-image language detection**. Sampling showed ~1.7× faster processing on
a screenshot with full sampled word recall; no OCR content is skipped. Automatic language detection
remains enabled for other Findside OCR callers. A test on a **464-image DOCX** measured ~128 s;
two/four-way parallel testing showed no speedup because Vision is CPU-bound. Single slow files can
still take minutes; progress makes that visible. Native reindex + explicit retry can resume;
unchanged completed files are not reprocessed.

### Cancellation

Indexing checks cancellation before extraction and after slower extraction returns; output produced
during cancellation during extraction is discarded. Existing committed files stay committed;
cancellation triggered at a file boundary preserves prior semantics. Cancellation cannot interrupt
an individual native OCR call midway; no external renderer conversion exists.

### Recovery + verification

Back up only the Findside index if desired; no Internship source backup is needed. Run normal
reindex or explicitly retry skipped `.docx`, relying on `WORD_EXTRACTOR_VERSION`. Verify no Microsoft
Word process or AppleEvents permission prompt appears.

```sh
killall 'Microsoft Word' 2>/dev/null || true
make check
make test-samples
make bundle
```

Tests include scanned + mixed DOCX, PNG + JPEG where available, supported extension filtering,
EMF-wrapped PDF detection, temporary cleanup, blank + corrupt behavior, native + embedded ordering
where available, no renderer invocation, cancellation regression, FTS/CLI/serve/GUI unchanged.

## ADR-25: Step 7 UX + release verification

**Decision.** Keep Finder-style **Quick Look** and add completion verification without replacing
existing actions.

- Quick Look uses shared `QLPreviewPanel`; selected + ordered results; single click selects; double
  click opens; Space toggles; context menu; source apps unaffected.
- **Open Page** opens matching PDF `page N` / `page N (approx.)` in Findside native PDFKit viewer;
  clamps to rendered page count; requires positive `page N`, existing PDF. PPTX slides, spreadsheet
  rows, `embedded image N`, and Office `page N (approx.)` are displayed but not jumped to without a
  rendered-location backend. `Open Page` shortcut **⇧⌘P**.
- **Open at Timestamp** preserves in-app AVKit `play`, `source_location=audio/screen` not confused
  with page location; `start` in seconds; matching content only; `max(0, start - 2)`; shortcut
  **⇧⌘Return**; previously **Play Selected** / **Play from N** actions remain `play` + `playSelected`.
  Audio + video; source `audio` spoken + `screen` on-screen.
- **Focus Search** **⌘F**.
- **Global shortcut** **⇧⌘Space**; activates Findside + focuses search. Both app-local + OS-global
  `NSEvent` monitors installed. App-local consumes event; OS-global does not consume original event;
  avoids double trigger when app active. OS-global requires user-granted macOS keyboard-monitoring /
  Accessibility permission; Findside doesn't request it. App-local always works. Stop removes monitors.
- **GUI tests:** source-location parsing, rejection cases, PDF kind + location gate, global shortcut
  matching + extra modifiers + wrong key, timestamp `start - 2s` + clamp + invalid values. Existing
  Quick Look tests + full FindsideCore + Findside app test targets.
- **Release verification:** `make check`, `make test-samples`, `make bundle`, ad-hoc signing
  `codesign --verify --deep --strict`, launch smoke + no orphan `FindsideApp` / `findside serve`.


### Problems menu placement

The **Problems (N)** action has moved out of the sidebar footer into **Help → Problems (N)** in the
macOS menu bar. `N = model.problemCount`; action = `model.showProblems()`. It remains visible when
no problems exist and opens the same **Problems** sheet; `ProblemsSheet` shows **No problems** and
offers Refresh. Sidebar status + indexing summaries remain in the footer. Existing sheet retry,
scope, filtering, cancellation + problem behavior is unchanged. `CommandGroup(after: .help)` adds
without removing system Help items.

## ADR-26: Plain text is searched live; only extracted media is stored

**Decision.** Plain-text files (`.txt`, Markdown, source code, logs, CSV/TSV metadata) stay in
`files` for counts and freshness, but their contents are no longer copied into `segments`. Every
search walks the indexed folder roots, reusing the indexer's exclusions (hidden, `~$*`, built-ins,
Settings globs, `.findsideignore`, no symlinks), and matches text files from disk. Matches from the
walk are merged with the stored FTS hits for PDF, Office, image, audio, and video content.

The live matcher mirrors the FTS grammar: case- and diacritic-insensitive tokens, AND terms,
phrases, a prefix on the final term, negations, `name:` scoping, `type:`, `after:`/`before:`, and
`folder:`. `name:`-only queries still walk for filenames but do not read file bodies.

A per-query budget bounds the walk: **64 MB read or 1 second**, whichever comes first, with a
64 MB process-local cache keyed by `(path, size, mtime_ns)`. Cache contents never persist. When a
budget, unreadable file, or oversized file truncates the walk, the CLI prints an explicit note and
`--json`/RPC responses set `live_text_partial` plus `live_text_note`; the app shows a **Partial
text search** warning. Matches are never dropped silently.

Schema v5 deletes stored text segments, rebuilds the external-content FTS table, and vacuums once.
`TEXT_EXTRACTOR_VERSION` moves to 2 so existing text rows are reconciled without re-reading.
Search RPC/CLI accept exclude patterns so live walks honor Settings; the daemon runs searches in a
cancellable worker so a long walk does not block `ping` or `status`.

**Why.** On a representative index, 223 plain-text files held 7.9 MB of duplicated content and
18 MB of FTS postings. The filesystem is already the authority for that text, so copying it adds
staleness (edited files need a reindex) and disk use. Extracted OCR/transcripts must stay stored
because reproducing them is slow and permission-bound.

**Cost.** Search now touches the filesystem, so first-query latency depends on folder size and
disk state; the cache and budget bound it. A live text hit has no stored `source_location`.
Very large folders can exceed the walk budget, which is reported instead of hidden.

## ADR-27: Stored segment text is compressed; FTS is contentless

**Decision.** Extracted text is still stored, but not as plain rows. Each file writes one deflate
blob to `segment_blobs`, and `segments` keeps only metadata plus a `(text_start, text_len)` range
into that file's blob. Compression uses `flate2` with the pure-Rust `rust_backend`
(`miniz_oxide`), level 6; when compression does not shrink a payload the raw bytes are stored
instead and flagged by the blob header.

The full-text table becomes FTS5 `content=''` with `contentless_delete=1`. Postings are deleted
explicitly before their segments, files, or folders are removed. Because a contentless table cannot
answer `snippet()`, `highlight()`, or `'rebuild'`, snippets and filename highlighting are produced
in Rust by the same matcher used for live text. Stored content still uses SQL `bm25` for ranking;
name matches rank first, then score. Schema v6 migrates v5 in place, converting existing rows and
vacuuming once.

**Why.** Measured on a real index, 27.35 MB of raw extracted text compressed to 5.33 MB (19.5%),
with spreadsheets at 7.9×, word processing at 3.1×, PDF at 3.7×, and OCR/image at 1.7×. Decoding
200 blobs takes about 8 ms. The old layout also duplicated text into the FTS table, so both copies
grew together. One blob per file keeps writes atomic and bounds decompression to a single file's
text when building a snippet.

**Cost.** A snippet requires reading and inflating that file's blob, so the query path now decodes
instead of reading plain columns. The matcher is shared code, which keeps live and stored
highlighting consistent but means FTS cannot generate snippets for us. Contentless tables require
disciplined deletion: a missed posting would resurface a deleted row, which the schema and tests
guard against.

## ADR-28: Folder freshness comes from FSEvents, not polling

**Decision.** The daemon keeps one FSEvents stream per indexed folder. It uses only the minimal
`fsevent-sys` C binding and the CoreFoundation declarations that crate re-exports; there is no
separate `core-foundation` dependency. Streams request file-level events, `WatchRoot`, and
`NoDefer`, with 500 ms latency.

Events are coalesced by a 500 ms debounce worker, then reconciled as a batch of changed paths.
Deletions are detected by `stat` failing with `NotFound`. A full scoped rescan is forced when
FSEvents reports `MustScanSubDirs`, user- or kernel-dropped events, wrapped event IDs, or a root
change, and whenever a directory event arrives (a removed directory does not enumerate its
children). Any `.findsideignore` change also triggers a full reconciliation. Each folder persists
its last event ID; at startup the stream resumes from it, replaying changes made while the daemon
was stopped. The effective `--exclude` globs are persisted on the folder so the watcher can rebuild
`Options` without the original request. Removing a folder stops its stream.

**Why.** Polling a large tree costs stat calls proportional to file count on every interval and
still misses short-lived files. FSEvents is the native mechanism, delivers after-the-fact changes,
and its persisted event ID makes restart replay exact. Reusing the existing index walk and
per-file extraction means the watcher adds freshness without a second extraction pipeline.

**Cost.** FSEvents can drop or wrap events under heavy load, so the fallback rescan must exist and
be tested. Watcher state is per folder, and a stream that fails to start degrades to the prior
manual-reindex behavior with a warning rather than blocking the daemon. Tests set
`FINDSIDE_NO_WATCH=1` where a real stream would make request/event ordering flaky; the dedicated
macOS integration test runs the real stream in CI.

## ADR-29: A persistent, contentless token index for large text corpora

**Decision.** Plain text keeps its ADR-26 behavior: contents are not copied into `segments`. In
addition, indexing records each text file in `live_files` and writes its tokens to a contentless
`live_fts` table. No text is stored in either table, only filename, size, mtime, and postings.

Search has three text modes:

- `walk` — always read plain text from disk, as in ADR-26;
- `index` — always use the persistent token index;
- `auto` (default) — walk until the corpus reaches **20,000 text files or 128 MB** of live text,
  then use the index.

The CLI exposes `--text-index auto|walk|index`; the RPC accepts `textMode`; the GUI inherits the
default. Indexed results rank by `bm25`, then name matches first, and read only the top hits from
disk to build snippets, bounded by the existing byte budget. Removed files delete their postings;
the clean-walk prune removes live rows that were not rediscovered. Upgrading from an earlier schema
backfills the index during the next pass without re-extracting media: a text file whose metadata
matches but whose live row is missing or stale is re-read and tokenized.

**Why.** The live walk is honest but bounded: on a very large or cold corpus the one-second budget
returns partial results. A contentless index makes those terms findable in milliseconds while
still avoiding the staleness and disk cost of storing text. The `auto` threshold keeps small
corpora on the simpler, always-fresh path, so the index only exists where it pays for itself.

**Cost.** The token index is roughly the size of the text it indexes and must be kept in sync by
every path that adds, edits, removes, or excludes a text file. It is rebuilt on demand rather than
trusted blindly: snippets and highlights are recomputed from the file, so a stale posting can
surface a file but cannot fabricate matching text. The walk mode remains the fallback and the
definition of correctness.

## ADR-30: Speech transcription runs in a disposable helper process

**Decision.** Audio and video transcription no longer runs inside the daemon. `pipeline` spawns the
same executable with the hidden `transcribe-one <file>` command, reads its JSON segments, and
enforces a deadline derived from the media duration (capped at 30 minutes per file). The helper
writes its result and calls `exit(0)` immediately; the parent kills it if it overruns. Unit tests
keep the in-process path because the test harness cannot re-enter itself as the helper.

**Why.** On current macOS, a `SFSpeechURLRecognitionRequest` whose local service reports
`kAFAssistantErrorDomain 1101` can leave the Speech client retrying `stopSpeech` forever. It logs
the same error tens of thousands of times per second and pins two cores, long after the folder is
marked indexed. Skipping `cancel()` after a final result, cancelling only unfinished tasks, and the
recognizer's lifetime were each tested and did not stop it. A process boundary does: the long-lived
daemon stays at 0% CPU while idle, and `_exit` reclaims the leaked Speech threads. The same boundary
keeps a wedged recognition from blocking `ping`/`status` or the next folder.

**Cost.** One short-lived process per media file; extraction is already the slow part, and the
helper is reaped immediately. The parent must drain stdout/stderr and reap on timeout, and the
executable path must resolve back to the bundled binary so Speech permission still applies. A
legitimate transcript larger than a pipe buffer is safe because both streams are drained
concurrently.
