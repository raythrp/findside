# Changelog

All notable user-facing changes are recorded here. This project uses semantic
versioning; trusted-beta builds are not notarized and are intended for testers
who explicitly trust the sender.

## Unreleased

### Added
- Mixed-content PDF pages now render + run on-device Vision OCR; native text is
  retained + deduplicated OCR-only lines appended per `page N`. Image-only PDF
  pages + output caps unchanged. `PDF_EXTRACTOR_VERSION` bumped for reindex.
- Partial PDF extraction retains native + recovered + other-page output, marks
  whole file `error`, records page/stage/cause in `Problems`, never returns
  native + `[]` as complete. `record_error_with_retained`; `Probe` reports
  `partial_reason`. No per-page schema + no silently omitted matches.
- Native responsive result inspector, richer source/evidence display, search
  suggestions, expanded partial-scan retry, result paging, filters + scope.
- `Report Problem…`, local diagnostic log, reviewed + redacted problem-report
  generation. Nothing is uploaded automatically.
- App/version/build/commit + hardware + macOS diagnostic information.
- Trusted testing package script `scripts/package-trusted-beta.sh`
  (`make package-trusted-beta`), version + build + commit injection.
- Public GitHub pre-release distribution: versioned, unnotarized macOS arm64
  ZIP + SHA-256 checksum, with download + first-launch approval steps.
- Trusted beta ZIP excludes xattr/AppleDouble entries, so a command-line
  `unzip` preserves the sealed app signature for verification.
- Per-folder `.findsideignore`, app exclusions, safe folder removal + reset.

### Changed
- Removed the redundant **Index Folder…** button from the sidebar; folder
  indexing remains available from the File menu and the empty-state action.
- README rewritten around user outcomes and plain-language setup, including
  first-launch approval for the unnotarized beta, with the command-line,
  search-syntax, and architecture reference grouped for power users and
  developers.
- In-app engine process renamed `findside-engine`.
- macOS app icon safe area corrected.
- Filter bar pinned; Quick Look repeated trigger + focus handling corrected.
- Contained macOS Speech teardown bug in disposable `transcribe-one` helper.
- CI runner selection + reliability improvements.

### Known limitations
- No notarization; trusted testers must explicitly approve an unnotarized app.
- Latin-script tokenizer; CJK content is not segmented correctly.
- macOS 15+, Apple Silicon verified; no Universal binary.
- On-device Speech needs Dictation + local language assets.
- No auto-update, telemetry, or external renderer.
