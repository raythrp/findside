# Mixed-page PDF OCR benchmarks (PR3)

Measured **2026-12-10** on **macOS 15.8.3 arm64, Apple M3, 16 GiB RAM**. Both
variants are release builds. **Baseline** = committed `HEAD` before PR1 + PR2;
**patched** = working tree with render-every-mixed-page append + partial-error
retention + `PDF_EXTRACTOR_VERSION=3`. No benchmark artifacts are committed.

## Method

```text
operation: findside probe <pdf>
runs per variant/case shown in output
timing: /usr/bin/time -l
memory: maximum resident set size
input: local synthetic + repository + real-world scratch PDFs
source documents not modified
no Internship/
no external renderer + no network
no claimed warm cache unless separately measured
```

Peak RSS includes Apple PDFKit + Vision framework startup, which can dominate
small documents. **Cold** here means a new `probe` process per run, not
“no system cache”; filesystem/Vision model caches may be warm. Patched + baseline
runs are interleaved per case, but system load isn’t controlled. Results are
**measured observations, not acceptance thresholds.**

## Corpus

| Case | Content | Size/pages |
|---|---|---|
| `native` | `fixtures/generated/sample.pdf`, native-only sample | 1 page |
| `mixed` | `TOR PFF 2 2025.pdf`, native + embedded image headers | 7 pages |
| `image` | `fixtures/scanned-sample.pdf`, scanned sample | 1 page |
| `large-native` | repeated native sample | 50 pages |
| `large-mixed` | repeated PDF page 2 from `TOR PFF` | 50 pages |
| `large-image` | repeated scanned sample page | 50 pages |

Large PDFs are synthetic repetitions of real pages to test scale + rendering,
not unique real documents. `mixed` contains image header content already
verified on PDF page 2 + repeated appended content elsewhere; it doesn’t prove
accuracy on every document.

## `probe` results

Times in seconds. `Peak RSS` = MiB. `Output chars` = full extracted character
count printed by `probe`, not truncated preview length. `Partial` = whether
`partial_reason` was printed. **Image-only `image` case in baseline `chars=47`;
patched `chars=47`, because output unchanged.**

| Case | Variant | Real s | User s | Sys s | Peak RSS | Output chars | Partial |
|---|---|---:|---:|---:|---:|---:|---|
| native | baseline | 0.46 | 0.01 | 0.01 | 16.6 | 133 | no |
| native | patched | 0.83 | 0.16 | 0.05 | 110.2 | 179 | no |
| mixed | baseline | 0.05 | 0.01 | 0.00 | 21.3 | 6646 | no |
| mixed | patched | 2.62 | 2.27 | 0.18 | 330.5 | 8338 | no |
| image | baseline | 0.35 | 0.13 | 0.03 | 106.6 | 47 | no |
| image | patched | 0.35 | 0.13 | 0.03 | 107.0 | 47 | no |
| large-native | baseline | 0.09 | 0.06 | 0.00 | 43.6 | 6740 | no |
| large-native | patched | 4.70 | 2.44 | 0.66 | 939.7 | 9040 | no |
| large-mixed | baseline | 0.19 | 0.13 | 0.02 | 191.3 | 89840 | no |
| large-mixed | patched | 25.26 | 26.03 | 1.38 | 1149.6 | 102940 | no |
| large-image | baseline | 3.77 | 2.30 | 0.46 | 1038.1 | 2440 | no |
| large-image | patched | 3.80 | 2.31 | 0.45 | 1037.4 | 2440 | no |

## Indexing + no-change reindex

`mixed`, one unchanged PDF in scratch folder + scratch SQLite:

| Variant | Run | Real s | User s | Sys s | Result |
|---|---|---:|---:|---:|---|
| baseline | cold | 0.05 | 0.01 | 0.00 | indexed 1, 7 segments, 6535 chars |
| baseline | no-change | 0.04 | 0.00 | 0.00 | unchanged 1, no segments |
| patched | cold | 2.81 | 2.32 | 0.19 | indexed 1, 7 segments, 8227 chars |
| patched | no-change | 0.03 | 0.00 | 0.00 | unchanged 1, no segments |

**No-change reindex cost is unchanged.** First changed PDFs pay once.

### Existing baseline DB upgrade

Baseline `HEAD` built + indexed `mixed`; patched run on **same unchanged scratch
DB + folder**. `PDF_EXTRACTOR_VERSION` bump triggers re-extraction:

```text
real 2.61
user 2.26
sys 0.19
indexed 1 · unchanged 0 · errors 0
7 segments · 8227 chars
```

A second no-change run wasn’t needed because `no-change` was tested separately.

## Interpretation

1. **Correctness first + measured cost.** Rendering every mixed page satisfies
   PR1, but pays render + OCR + append for pages that might contain no image.
2. **Native-only PDFs pay supplemental OCR.** In `native`, one-page cold `probe`
   real time rose **0.46 → 0.83 s**; in synthetic `large-native`, **0.09 →
   4.70 s** + peak RSS **43.6 → 939.7 MiB**. **No-change reindex remains
   cheap.**
3. **Mixed PDFs pay OCR + append + possibly recovered content.** `mixed`
   **0.05 → 2.62 s**, output chars **6646 → 8338**. Synthetic repeated
   `large-mixed` **0.19 → 25.26 s**, output chars **89840 → 102940**, peak
   RSS **191.3 → 1149.6 MiB**.
4. **Image-only PDFs unchanged.** `image` + `large-image` real time, user,
   sys + output + RSS essentially identical. Image-only rendering + output caps
   stay in place.
5. **OCR duplicate filtering doesn’t erase recall.** Appended OCR-only output
   increases extracted output; exact + normalized duplicates are filtered.
   Synthetic `large-mixed` repeats image header per page; appended lines are
   page-local + output per page, not global cross-page dedup.
6. **Memory** can be dominated by Apple frameworks + per-page rendered image;
   peak RSS is per-process high water, not per-page steady state. Current
   **5,000 px per side + 200 DPI + scale reduction** caps rendered page size.
   No per-page memory leak claim is made.
7. **No numeric speed or memory acceptance budget was pre-set.** Therefore
   slowdown alone doesn’t prove image detection is worth its correctness risk.
   **Don’t add image detection without a chosen budget + tests proving no
   false negatives.**
8. **Choosing a later optimization** requires separating rendering + OCR +
   merge time + testing **native-only pages known not to contain images**,
   pages containing **native + embedded image**, pages containing **image
   header + native body**, **vector-only** + **blank** + **scanned** + **CJK**
   + **rotation** + large rendered page output. A future image detector must
   render + OCR anything it cannot prove has no image; false negatives violate
   “no silently omitted matches.”

## Possible later PRs, not approved/implemented

- Choose measured `max_real_seconds_per_page`, `max_memory`, `min_slowdown`
  + `recall` targets, then test a content-stream `Do`/embedded-image detector.
- Reduce Vision startup + rendering + OCR cost only after profiling.
- Add per-page `Partial` + `Problems`, only if whole-file incomplete isn’t
  enough.
- Run multi-trial + warm + cold + no-change + incremental + real corpus
  measurements.

## Correctness + verification

```sh
cargo test --all-targets
make check
xcodebuild -scheme FindsideApp -destination 'platform=macOS' build
```
