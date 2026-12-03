#!/usr/bin/env bash
# Generate synthetic fixtures with known content and unique tokens.
#
# Everything here is produced on the machine; no downloads, no personal data.
# The output directory is git-ignored.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/fixtures/generated}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

TOKEN="zebracorn-$(date +%s)"
VOICE="${FINDSIDE_FIXTURE_VOICE:-Samantha}"
SPOKEN="The quick brown fox jumps over the lazy dog. Findside transcribes spoken audio locally on this Mac. The secret token is zebra corn seven."

echo "fixtures: $OUT"
echo "token:    $TOKEN"

cat >"$OUT/sample.txt" <<EOF
Findside sample text.
The quick brown fox jumps over the lazy dog.
Second line with unique token $TOKEN.
EOF

# RTF, DOC, DOCX, and ODT through the system text converter.
for ext in rtf doc docx odt; do
	textutil -convert "$ext" -output "$OUT/sample.$ext" "$OUT/sample.txt"
done

# PDF through the CUPS text filter.
cupsfilter -m application/pdf "$OUT/sample.txt" >"$OUT/sample.pdf" 2>/dev/null

# Spreadsheet with multiple sheets and numeric cells.
python3 - "$OUT/sample.xlsx" "$TOKEN" <<'PY'
import sys
from openpyxl import Workbook

path, token = sys.argv[1], sys.argv[2]
wb = Workbook()
sales = wb.active
sales.title = "Sales"
sales.append(["Quarter", "Revenue"])
sales.append(["Q1", 1200])
sales.append(["Q2", 1500])
notes = wb.create_sheet("Notes")
notes.append(["Unique token", token])
wb.save(path)
PY

# Image with rendered text for Vision OCR.
swift "$ROOT/scripts/gen-ocr-image.swift" "$OUT/sample.png" "$TOKEN"

# Spoken audio; the same recording is muxed into the video below.
say -v "$VOICE" -r 160 -o "$OUT/sample.aiff" "$SPOKEN"
afconvert -f m4af -d aac "$OUT/sample.aiff" "$OUT/sample.m4a"
rm -f "$OUT/sample.aiff"

# A recording long enough to cross the 50-second chunk boundary.
LONG=""
for _ in $(seq 1 18); do
	LONG+="Findside indexes the contents of this folder so the words inside can be searched later. "
done
say -v "$VOICE" -r 170 -o "$OUT/sample-long.aiff" "$LONG"
afconvert -f m4af -d aac "$OUT/sample-long.aiff" "$OUT/sample-long.m4a"
rm -f "$OUT/sample-long.aiff"

# MP4 with an H.264 video track and the spoken audio track.
swift "$ROOT/scripts/gen-video.swift" "$OUT/sample.mp4" "$OUT/sample.m4a"

# Deliberately broken inputs. These are expected to appear as errors or
# skipped files in the sample report; they exercise the failure paths.
printf 'this is not a PDF\n' >"$OUT/corrupt.pdf"
printf 'this is not a DOCX package\n' >"$OUT/corrupt.docx"
printf 'this is not a PNG image\n' >"$OUT/corrupt.png"
printf 'this is not an MP4 container\n' >"$OUT/corrupt.mp4"
printf '\377\376invalid utf-8\n' >"$OUT/corrupt.txt"

ls -lh "$OUT"
