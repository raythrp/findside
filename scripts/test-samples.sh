#!/usr/bin/env bash
# Run every extractor against the generated fixtures and the local
# "Test Samples" folder, then write a markdown report next to the samples.
#
# Audio and video run through the app bundle via `open`, because Speech
# permission is keyed to the bundle identity. Everything else runs the
# bundled binary directly. Media uses `--allow-network` by default so the
# harness still produces transcripts on a Mac without Dictation; set
# FINDSIDE_ON_DEVICE=1 to force the on-device path.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="$ROOT/dist/Findside.app"
BIN="$APP/Contents/MacOS/findside"
FIXTURES="$ROOT/fixtures/generated"
SAMPLES="${1:-$ROOT/Test Samples}"
LOGS="$SAMPLES/logs"
REPORT="$SAMPLES/RESULTS.md"

if [ ! -x "$BIN" ]; then
	echo "error: bundle not found ($BIN). Run 'make bundle' first." >&2
	exit 1
fi

mkdir -p "$LOGS"
rm -f "$REPORT"

MEDIA_ARGS=()
if [ "${FINDSIDE_ON_DEVICE:-0}" != "1" ]; then
	MEDIA_ARGS+=(--allow-network)
fi

is_media() {
	case "$(printf '%s' "${1##*.}" | tr '[:upper:]' '[:lower:]')" in
	m4a | mp3 | wav | aiff | aif | caf | flac | ogg | mp4 | mov | m4v) return 0 ;;
	*) return 1 ;;
	esac
}

append_section() {
	local title="$1" path="$2" out="$3" err="$4" status="$5"
	{
		printf '### `%s`\n\n' "$title"
		printf 'Status: %s\n\n' "$status"
		if [ -s "$out" ]; then
			printf '~~~text\n'
			cat "$out"
			printf '\n~~~\n\n'
		fi
		if [ -s "$err" ]; then
			printf 'stderr:\n\n~~~text\n'
			cat "$err"
			printf '\n~~~\n\n'
		fi
	} >>"$REPORT"
}

run_one() {
	local path="$1" name out err status
	name="$(basename "$path")"
	out="$LOGS/$name.out"
	err="$LOGS/$name.err"
	rm -f "$out" "$err"

	if is_media "$name"; then
		# `open -W` waits for the app to exit, but returns its own status.
		open -n -W -a "$APP" --stdout "$out" --stderr "$err" \
			--args probe "$path" "${MEDIA_ARGS[@]}"
		if [ -s "$err" ]; then
			status="launched via open (see stderr)"
		else
			status="launched via open"
		fi
	else
		set +e
		"$BIN" probe "$path" >"$out" 2>"$err"
		status="exit $?"
		set -e
	fi

	local display="${path#"$ROOT"/}"
	append_section "$display" "$path" "$out" "$err" "$status"
}

{
	printf '# Findside extraction test results\n\n'
	printf 'Generated: %s\n\n' "$(date '+%Y-%m-%d %H:%M:%S %Z')"
	printf 'Host: %s\n\n' "$(sw_vers -productVersion) ($(uname -m))"
	printf 'Bundle: `%s`\n\n' "$APP"
	if [ "${FINDSIDE_ON_DEVICE:-0}" = "1" ]; then
		printf 'Media mode: on-device recognition only\n\n'
	else
		printf 'Media mode: `--allow-network` (testing escape hatch)\n\n'
	fi
	printf 'Inputs are local and are not committed; `Test Samples/` is git-ignored.\n\n'
	printf '`corrupt.*` fixtures are intentional error cases, not regressions.\n\n'
} >"$REPORT"

printf '## Generated fixtures\n\n' >>"$REPORT"
if [ -d "$FIXTURES" ]; then
	while IFS= read -r -d '' path; do
		run_one "$path"
	done < <(find "$FIXTURES" -maxdepth 1 -type f ! -name '.*' -print0 | sort -z)
else
	printf '_No fixtures found. Run `make fixtures`._\n\n' >>"$REPORT"
fi

printf '## Real-world samples\n\n' >>"$REPORT"
if [ -d "$SAMPLES" ]; then
	while IFS= read -r -d '' path; do
		run_one "$path"
	done < <(find "$SAMPLES" -maxdepth 1 -type f ! -name '.*' ! -name 'RESULTS.md' -print0 | sort -z)
else
	printf '_No samples folder found._\n\n' >>"$REPORT"
fi

echo "report: $REPORT"
echo "logs:   $LOGS"
