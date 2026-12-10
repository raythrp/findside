# Changelog

All notable user-facing changes are recorded here. This project uses semantic
versioning; trusted-beta builds are not notarized and are intended for testers
who explicitly trust the sender.

## Unreleased

### Added
- Native responsive result inspector, richer source/evidence display, search
  suggestions, expanded partial-scan retry, result paging, filters + scope.
- `Report Problem…`, local diagnostic log, reviewed + redacted problem-report
  generation. Nothing is uploaded automatically.
- App/version/build/commit + hardware + macOS diagnostic information.
- Trusted testing package script `scripts/package-trusted-beta.sh`
  (`make package-trusted-beta`), version + build + commit injection.
- Per-folder `.findsideignore`, app exclusions, safe folder removal + reset.

### Changed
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
