# Trusted beta guide

Findside is distributed as a **public pre-release on GitHub** for testers who
understand that it is **unnotarized** and not an App Store release.
**Notarization, paid Developer ID, automatic updates, telemetry, and
external-tester support are intentionally omitted.** Only run a build you trust
or built yourself.

## Scope

- macOS **15.0+**
- Apple Silicon verified; no Universal Intel + ARM build
- Native local content search + extraction
- Folder selection + indexing + FSEvents + reindex
- Text, PDF, Office, images + scanned content, audio + video
- Speech uses on-device recognition only. It requires macOS **Dictation** +
  language assets. Audio + video otherwise remain name-searchable + reported as
  skipped.
- Original source files are not modified.
- Content is local. Extracted text + transcripts are stored in Findside's local
  SQLite + FTS database; “local-only” does not mean “not retained.”

Known limitations:
- Latin-script tokenizer; **CJK content is not segmented correctly.**
- OCR + transcription accuracy varies by source + macOS language assets.
- Unsupported + hidden files are not indexed. `.findsideignore`, app exclusions,
  built-in exclusions, and inaccessible/iCloud problems are reported where
  possible. Nothing is silently guaranteed.
- No rendered + accessibility verification is claimed unless separately tested.
- No CJK + multi-language testing unless separately tested.

## Get a build

Download the latest macOS arm64 ZIP from
[GitHub Releases](https://github.com/raythrp/findside/releases). Each release
includes a `.sha256` checksum; verify it before opening:

```sh
shasum -a 256 -c Findside-0.1.0-1-trusted-macos-arm64.zip.sha256
```

## Build + package a trusted test

```sh
make check
make test-samples       # optional extraction regression
make bundle             # build + sign locally
```

To create a versioned ZIP:

```sh
FINDSIDE_VERSION=0.1.0 FINDSIDE_BUILD=1 make package-trusted-beta
```

Output:

```text
dist/Findside-0.1.0-1-trusted-macos-arm64.zip
```

Optional environment:
- `FINDSIDE_VERSION`, `FINDSIDE_BUILD`, `FINDSIDE_COMMIT`
- `CODESIGN_IDENTITY` — existing **Apple Development** or stable self-signed
  identity; default is **ad-hoc**. A stable identity reduces repeated Speech
  permission resets across rebuilds.
- `OUTPUT_DIR`
- `SKIP_BUILD=1`, only when `dist/Findside.app` was just built.

Verify locally:

```sh
codesign --verify --deep --strict dist/Findside.app
unzip -q Findside-*.zip -d /tmp/findside-beta-check
```

No `sudo` is needed. Source documents are not included in the package.

## Install on a Mac

1. Unzip the release ZIP.
2. Move `Findside.app` to `Applications` or `~/Applications`.
3. Open Findside.
4. If macOS blocks the **unnotarized** app:
   - **System Settings → Privacy & Security → Security → Open Anyway**, if shown; or
   - For a trusted + verified build, run:
     ```sh
     xattr -dr com.apple.quarantine "/Applications/Findside.app"
     open "/Applications/Findside.app"
     ```
   - Use `$HOME/Applications/Findside.app` if the app is in `~/Applications`.
   - Exact prompts vary by macOS version. Do not bypass Gatekeeper for an app
     from an unknown source.

A tester who would rather avoid any Gatekeeper workaround can build locally:

```sh
git clone <trusted repository> findside
cd findside
CODESIGN_IDENTITY="Apple Development: your existing identity" make bundle
open dist/Findside.app
```

Use **ad-hoc** only if no stable identity exists.

## First run

- macOS version + processor architecture.
- Findside + version + build. **Help → About Findside**, or generated problem
  report. Bundle injection includes app version + build + commit when packaged
  with `make package-trusted-beta`.
- First run + **Onboarding** + **Skip**.
- Choose a **scratch folder**, not real documents, for first verification.
- `FINDSIDE_DB="$HOME/.../scratch.sqlite"` only if launching the app in a way
  that passes environment through; for app testing prefer a scratch `Reset App`
  + scratch folder. CLI scratch testing uses global `--db`.
- Review `docs/tcc-testing.md`. Findside requests **Speech Recognition** only
  when audio + video transcription is reached; folder reading uses permissions
  granted through macOS folder selection + app Full Disk Access only if needed.
- Check **Dictation** + local language assets. Denial leaves audio/video + other
  content searchable where possible; per-file reasons appear in **Problems**.

## Scenario checklist

### Install + onboarding
- [ ] Clean macOS user + app download + quarantined ZIP.
- [ ] Explicitly approve unnotarized app only because source + sender are trusted.
- [ ] App icon + name + version + About + menu + keyboard **Cmd-,** + **Cmd-Q**.
- [ ] Skip + folder + suggestions + time estimate + back + next + start.
- [ ] No required permission until it is needed + explanation is accurate.
- [ ] Source files unchanged.

### Folder + indexing
- [ ] Add scratch folder + add another + remove safely.
- [ ] Create + edit + rename + delete + move + restore a file.
- [ ] Exclude hidden + unsupported + `~$*` + `.findsideignore`.
- [ ] App exclusions + folder exclusions + reindex prune.
- [ ] Incremental + unchanged + changed + cancel + pause + resume + retry.
- [ ] Skipped + error + retry problems + no silently omitted matches.
- [ ] iCloud evicted + inaccessible + corrupt + permission + large file.
- [ ] Restart replay + FSEvents + reopen + watcher catch-up.
- [ ] Real documents later, starting with a copy.

### Search
- [ ] Filename + content + match highlight + snippet + ranking.
- [ ] Exact phrase + prefix + exclusion + `name:` + type + folder + date.
- [ ] PDF + slide + sheet + approximate page + embedded + source location.
- [ ] Audio + screen + timestamp + spoken + source location.
- [ ] Filter + folder + kind + active scope + clear + no match + partial.
- [ ] Retry + **Scan Deeper** + **Show More Results** + 250+ results.
- [ ] Quick Look + force press + repeated press + selection + inspector.
- [ ] Open + reveal + default app + PDF + timestamp + copy.

### Interface + accessibility
- [ ] Light + Dark + Increased Contrast + Dynamic Type + VoiceOver + keyboard.
- [ ] Reduced Motion + Reduced Transparency + hover + focus + scroll.
- [ ] Sidebar + inspector + filters + compact + normal + wide + min + large.
- [ ] Filter + Quick Look + sheets + confirmation + reset + error + empty.
- [ ] Keyboard **Space** in query vs result + `Cmd` shortcuts + global **Shift-Cmd-Space**.

### Data + reset
- [ ] Settings + exclusions + auto reindex.
- [ ] Index location + size + `Problems`.
- [ ] Reset + reindex + remove + source safety.
- [ ] Scratch query + search history + user + tester cleanup.

## Report a problem

**Help → Report Problem…**. Describe:
- What happened
- Steps to reproduce
- Expected
- Actual
- Contact optional
- Screenshots only after checking private content

Generate with **Copy Report** or **Save Report…**. Choose:
- Include Findside problem entries
- Include full file paths, only if needed
- Include local engine diagnostic log

Diagnostic output includes app version + build + commit + bundle + `macOS` +
hardware + index counts + problem status + local `findside-engine` output.
Home directory prefixes are shortened. Real file paths are hidden unless opted
in; in-app `Problems` paths are shown inside Findside.

Not included:
- Source documents + screenshots automatically
- Extracted text + transcripts
- Search queries + query history
- `index.sqlite`
- `.findsideignore` contents
- File contents + OCR + transcription output
- Secrets + credentials

**Review generated output before sharing.** User-entered problem text + saved
screenshots can contain anything you type + capture. Nothing is uploaded.

## Reset

**Settings → Reset App…** or **Findside → Settings → Reset App…**. Reset deletes
local indexed data + app testing state; it does not delete source files.
Remove test scratch + app data separately only after confirming source safety.
