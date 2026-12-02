# findside

Local content search for macOS. You pick a folder, findside indexes what is inside it — text,
PDFs, Office documents, images, audio, and video — and then searches file *contents*, not just names.

Everything runs on the machine. Text extraction uses Apple's own frameworks: Vision for OCR,
Speech for transcription, PDFKit for PDFs, AppKit for legacy Office formats. There is no network
path in the extraction pipeline.

## Status

Schema and architecture are settled; implementation starts with the M0 spike. Nothing is usable yet.

| Milestone | Scope |
|---|---|
| M0 — spike | Bundled app, folder picker, Speech auth, OCR, PDF, DOCX/XLSX, MP4 audio |
| M1 — index core | Scanner, classifiers, all extractors, SQLite/FTS5, resume and rescan |
| M2 — search | Query parser, bm25 ranking, snippets, filters, `--json`, open/reveal |
| M3 — hardening | Permission denial, corrupt media, evicted iCloud files, fixtures, perf |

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
fixtures/       synthetic test inputs (generated); private/ is ignored
```

## Privacy

- The index lives in `~/Library/Application Support/Findside/`, outside any folder you index.
- Extracted text and transcripts never leave the machine. Speech is on-device only; if a locale
  cannot be recognized locally, audio is skipped rather than sent to Apple's servers.
- `fixtures/private/` is ignored so real documents cannot be committed by accident.

Design decisions and their rationale are recorded in [docs/decisions.md](docs/decisions.md).
