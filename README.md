# pdftools-cli

**Local-first, Apple-accelerated PDF CLI toolkit for researchers, Zotero libraries, and AI Agents.**

Extract, verify, and write multi-level PDF bookmarks & logical `/PageLabels` **in-place in milliseconds**, scan & query your local **Zotero** library without database locks, split books into chapters with preserved sub-bookmarks, and let AI Agents read specific sections without burning tokens on full textbooks.

---

## Why v2.0?

- **Zero-Bloat In-Place Writes (ms-level)**: Uses PyMuPDF `doc.saveIncr()` incremental saves (writes ~50–100+ MB scanned textbooks in ~30–75 ms without duplicating the file), with automatic same-directory hidden-temp-file + `os.replace()` atomic fallback when xref tables disallow incremental save. No `*_toc.pdf` clutter unless `-o / --output` is passed.
- **Native-First + Apple Silicon ANE Local OCR (0 MB Extra Models)**: Reads native embedded PDF text directly when available. For scanned PDFs on macOS, automatically compiles and caches a tiny (~57 KB) Objective-C `Vision.framework` helper (`~/.cache/pdftools-cli/`) running on Apple Neural Engine with zero extra pip dependencies or downloaded weights. Cross-platform Windows/Linux support plugs cleanly into `RapidOcrBackend` (`pip install -e '.[windows]'`).
- **2D Geometric TOC Parser**: Filters running headers/footers and dot leaders, splits single- and two-column TOCs (including short continuation tail pages), merges 2–3 line wrapped titles, recovers thin `'1'` page digits missed by OCR, handles Roman front-matter numerals (`iv`, `vi`, ...) and `@N` absolute pages, and avoids false positives on year ranges (`2020-2025`).
- **Multi-Anchor Consensus Offset Voting & Verification Gate**: Samples 6–8 spread chapter anchors across the book to vote on the exact physical-vs-printed page offset, resolves Roman front-matter pages, writes PDF `/PageLabels`, and checks monotonicity & hit rate before modifying the file. Defaults to expanding Level-1 chapters (`collapse=2`) so hierarchy and expand/collapse arrows are immediately visible in Zotero / Preview.
- **Zero-Dependency Zotero Native Integration**: Queries `~/Zotero/zotero.sqlite` read-only via Python stdlib `sqlite3` (`?immutable=1` — zero extra packages, zero database locks even while Zotero Desktop is running). Pass `zotero:<key|keyword>` directly to any command (`auto`, `outline`, `read`, `split`, `inspect`, `audit`).
- **Token-Frugal AI Agent CLI**: Every subcommand supports `--json` compact output. `pdftools-cli read --section "2.1.6"` extracts only the requested section's pages on demand (via native text or local Vision OCR) so LLMs never read a 500-page book just to check one subsection.
- **Sparse-Diff LLM Compression & Ultra-Low Cost (~¥0.0016/book)**: Disabled by default (`--llm off`) for instant offline runs. When enabled (`--llm polish` / `polish-scanned`), replaces verbose JSON echoing with a **pipe-delimited input + sparse diff patch protocol** (`-40%` input tokens, **`-80%` output tokens**, **`3.8x` faster**, and zero truncation risk on 300-entry books) plus a hard **page-number anti-tamper lock**. With `qwen3.8-flash` (`enable_thinking=false`), polishing a full scanned textbook costs **~¥0.0016–0.0019 (~520–610 books per ¥1)** in ~1.9 s.

---

## Installation

Requires Python 3.10+ (macOS Apple Vision OCR uses system `clang` from Xcode Command Line Tools).

```bash
git clone https://github.com/zhufeng2/pdftools-cli.git
cd pdftools-cli
python3 -m venv venv
./venv/bin/pip install -e .

# Optional: Windows / Linux local OCR (RapidOCR ONNX)
./venv/bin/pip install -e '.[windows]'

# Optional: Web / FastAPI service wrapper dependencies
./venv/bin/pip install -e '.[web]'

# Optional: Dev / pytest
./venv/bin/pip install -e '.[dev]'
```

---

## Quick Start & CLI Reference

Every command that takes a PDF accepts a **file path**, a **single-PDF folder** (e.g. `~/Zotero/storage/WSS39PFH`), or **`zotero:<key|keyword>`**, and supports **`--json`** for programmatic / AI Agent workflows.

| Command | Purpose | Example |
| --- | --- | --- |
| `pdftools-cli auto` | Auto-detect TOC, vote offset, verify, and write bookmarks & `/PageLabels` in-place | `pdftools-cli auto book.pdf` |
| `pdftools-cli zotero` | Search local Zotero PDFs read-only (no DB lock) & find books missing bookmarks | `pdftools-cli zotero --missing-toc --min-pages 80` |
| `pdftools-cli inspect` | Show pages, size, scanned vs digital, bookmark count, and `/PageLabels` | `pdftools-cli inspect zotero:WSS39PFH --json` |
| `pdftools-cli outline` | Print multi-level bookmark tree with inclusive physical page spans `[p.start-end]` | `pdftools-cli outline book.pdf --max-level 2` |
| `pdftools-cli read` | Extract text only for a matched outline section (native or on-demand local OCR) | `pdftools-cli read book.pdf --section "2.1.6" --max-pages 2 --json` |
| `pdftools-cli split` | Split PDF into per-chapter PDFs at level `L`, preserving shifted sub-bookmarks | `pdftools-cli split book.pdf -L 1 -d ./chapters` |
| `pdftools-cli apply` | Write a manually authored/edited TOC file or stdin directly to a PDF | `pdftools-cli apply book.pdf --toc-file toc.txt --offset 15` |
| `pdftools-cli audit` | Audit a single PDF or directory recursively for bookmark & page-label health | `pdftools-cli audit ~/Zotero/storage --json` |
| `pdftools-cli config` | Manage local API keys (`0600` in `~/.pdftools-cli.json`, outside Git) & inspect status | `pdftools-cli config set-key qwen` / `pdftools-cli config show` |

### Common Workflows

```bash
# 1. Pure local auto-TOC (0 network calls, in-place incremental write)
pdftools-cli auto book.pdf

# Review/edit parsed TOC in $EDITOR before writing, or preview without modifying disk
pdftools-cli auto book.pdf --edit
pdftools-cli auto book.pdf --dry-run --json

# Write to a separate copy, override offset, or specify TOC pages manually
pdftools-cli auto book.pdf -o book_with_toc.pdf --offset 15 --toc-pages 7-15

# 2. Native Zotero workflows (safe while Zotero Desktop is open)
pdftools-cli zotero --missing-toc --min-pages 80
pdftools-cli zotero "Fourier Optics" --inspect
pdftools-cli auto zotero:WSS39PFH
pdftools-cli outline "zotero:现代光学镜头" --max-level 2
pdftools-cli read "zotero:Fourier Optics" --section "2.1.6" --max-pages 2 --json
pdftools-cli split zotero:WSS39PFH -L 1 -d ./chapters

# 3. Opt-in LLM OCR typo polish (locks valid page numbers against tampering)
pdftools-cli auto --llm polish --llm-provider qwen zotero:WSS39PFH
pdftools-cli auto --llm polish zotero:WSS39PFH   # defaults to free glm-4-flash
```

> **Note for Zotero Desktop users**: If a PDF is already open in Zotero's built-in reader when `pdftools-cli auto` updates it on disk, close and reopen that PDF tab once so PDF.js reloads the updated bookmark tree.

---

## Opt-In LLM Configuration & Benchmark

For fresh installs, LLM calls are **disabled by default** (`--llm off`) so normal runs stay 100% local and fast. API keys are read strictly from environment variables or `~/.pdftools-cli.json` (`0600` owner-only permissions, outside Git — never committed to GitHub).

```bash
# Store keys locally (hidden prompt, 0600 permissions)
pdftools-cli config set-key qwen   # Alibaba Cloud DashScope (default model: qwen3.8-flash)
pdftools-cli config set-key glm    # Zhipu BigModel free fallback (default model: glm-4-flash)
pdftools-cli config show
```

Supported providers & environment variables:
- **`qwen`** (`DASHSCOPE_API_KEY` / `QWEN_API_KEY` or `dashscope_api_key`): Alibaba Cloud DashScope compatible endpoint (`qwen3.8-flash` default, `qwen3.7-flash`, `qwen-plus`, `qwen-turbo`). Explicitly passes `enable_thinking=false` on `qwen3*` models to avoid hidden CoT token burn.
- **`glm`** (`ZHIPU_API_KEY` / `GLM_API_KEY` or `zhipu_api_key`): Zhipu BigModel (`glm-4-flash` default).
- **`openai`** (`OPENAI_API_KEY` or `openai_api_key`): Standard OpenAI-compatible chat completions endpoint (customizable via `PDFTOOLS_LLM_BASE_URL`).

### Personal Auto-Polish Default (Local Only)

If you want scanned PDFs to automatically trigger fast OCR typo polishing without passing `--llm` every time (while keeping native digital PDFs at 0 ms offline), add these local preferences to `~/.pdftools-cli.json`:

```json
{
  "default_llm_mode": "polish-scanned",
  "llm_provider": "qwen",
  "qwen_model": "qwen3.8-flash"
}
```

Override anytime on the CLI with `--llm off`.

### Sparse-Diff Compression Algorithm, Token Usage & Real-World Cost

Naive LLM TOC correction sends verbose JSON objects and forces the model to echo every entry back — wasting tokens, taking 7–15+ seconds, and risking output truncation on 300-entry textbooks. `pdftools-cli` solves this with a 3-layer **Sparse-Diff Compression Protocol** (`core/backends/glm_llm.py`):

1. **Pipe-Delimited Input (`-40%` input tokens)**: Strips repeated JSON keys and sends 1 compact line per entry (`id|level|page|title`, using `r` prefix for Roman pages):
   ```text
   0|1|1|第1章 光学镜头优化设计概述
   1|2|1|1.1 5言
   ...
   ```
2. **Sparse Diff Patch Output (`-80%` output tokens, `3.8x` speedup)**: The model returns **only entries that actually need fixing** in minified single-line JSON (`{"p":[[1,2,1,"1.1 引言"],...]}`), omitting clean entries completely (`{"p":[]}` if clean). Because untouched entries are preserved locally by `id`, even a 300-entry textbook can never suffer output truncation.
3. **Thinking-Off + Page-Number Anti-Tamper Lock**: Explicitly passes `enable_thinking=false` on `qwen3*` models to prevent hidden reasoning token burn, and locks every valid `book_page` locally (the LLM can only repair a page number when local checks already flagged it as out-of-range or non-monotonic).

#### Protocol Compression Impact (`qwen3.8-flash`, 4 adversarial test cases)

| Protocol | Input Tokens | Output Tokens | Total Tokens | Case 1 `polish` Latency | 5x Concurrent Burst |
| --- | ---: | ---: | ---: | ---: | ---: |
| Verbose JSON (echo all entries) | 2,842 | 2,368 | 5,210 | 7.24 s | 9.13 s |
| **Sparse Diff Patch (current)** | **1,693 (-40.4%)** | **468 (-80.2%)** | **2,161 (-58.5%)** | **1.93 s (3.8x faster)** | **2.72 s (3.4x faster)** |

#### Real-World Cost Breakdown (`qwen3.8-flash`, DashScope pricing: ¥0.8 / 1M input, ¥2.7 / 1M output, `enable_thinking=false`)

| Workload | Input Tokens | Output Tokens | Exact Cost | Volume per ¥1 RMB |
| --- | ---: | ---: | ---: | ---: |
| **Native digital PDF** (`off` / `polish-scanned`) | 0 | 0 | **¥0.00** | Unlimited |
| **Benchmark Case 1** (14-entry scanned TOC, 8 typos) | 424 | 169 | **¥0.00080** | ~1,257 calls |
| **Typical scanned textbook** (~50 entries, e.g. Chinese optics book) | ~1,200 | ~250–350 | **¥0.0016–0.0019** | **~520–610 books** |
| **Large scanned textbook** (~300 entries, e.g. Goodman 561p) | ~5,500 | ~400 | **¥0.0055** | **~180 books** |

*Compared to full-echo JSON (~¥0.022+/book on 300-entry textbooks), sparse-diff compression reduces real API spend by **70%–75%** — polishing 100 scanned Zotero textbooks costs roughly **¥0.20** total.*

#### Model Comparison Benchmark (Active & Eliminated Models)

Tested on the same 4 fault-injection cases (real Chinese optical textbook OCR typos + Greek/optical symbols, deliberate page spikes `430` & dropped digit `14`, dirty 2-column 3-line wrap + `2020-2025` year trap, Roman `iv` + missing thin `'1'`) plus a 5-way concurrent burst:

| Model | Status | Accuracy (27 checks) | Case 1 `polish` (Speed / Tokens) | 5x Burst Wall Time | Cost / Book (`polish-scanned`) | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| **`qwen3.8-flash`** | **Recommended (Paid)** | **23–25 / 27** | **1.93 s / 593 tok** | **2.72 s (5/5, 0 retry)** | ~¥0.0016–0.0055 | Best overall; restores optical symbols (`P₀, Q₀`), cleans dirty headers (`6/6` Case 3), repairs page spikes. |
| **`qwen3.7-flash`** | **Fast Polish Option** | 21–22 / 27 | **1.84 s / 597 tok** | **2.47 s (5/5, all 10/10)** | ~¥0.0016–0.0055 | Fastest 5x burst & 6/6 perfect scores on pure typo `polish`; weaker on raw dirty-layout fallback. |
| **`glm-4-flash`** | **Free Default Fallback** | 18 / 27 | 30.4 s (pre-diff) | 30.2 s (5/5, 0 retry) | Free | Reliable free concurrency & JSON stability; slower and weaker on domain symbols / page spikes. |
| `qwen3.5-flash` | *Eliminated* | 22 / 27 | 6.9–9.0 s (pre-diff) | 9.3–10.7 s (5/5) | — | Slower than 3.7/3.8 and dropped chapter number prefixes in Case 4; strictly dominated. |
| `glm-4.7-flash` | *Eliminated* | 16 / 27 | Frequent `429 / 1305` | 18.3 s (2/3 raw) / 55.1 s (serial) | — | Free tier enforces 1-concurrency with frequent `1305` overload; `thinking=disabled` failed raw page-tag parsing. |

---

## Architecture

```text
core/
├── models.py              # LineBox (normalized top-left [0,1]), TocNode, OffsetResult, VerifyReport
├── config.py              # ~/.pdftools-cli.json (0600), provider presets (glm / qwen / openai)
├── backends/
│   ├── base.py            # OcrBackend & LlmFallbackBackend Protocols
│   ├── apple_vision.py    # macOS Vision.framework ANE OCR (auto-compiled & cached ObjC helper)
│   ├── rapid_ocr.py       # Cross-platform Windows/Linux RapidOCR ONNX backend
│   ├── glm_llm.py         # OpenAI-compatible sparse-diff polisher & fallback with retry/semaphore
│   └── registry.py        # Platform-aware backend resolution
├── toc_parser.py          # 2D geometric noise filter, 1/2-column splitter, wrap merger, hierarchy rules
├── offset_verifier.py     # Multi-anchor consensus offset voting, Roman resolution, verification gate
├── pdf_engine.py          # PyMuPDF native text, TOC detection, incremental/atomic write, split, read, audit
├── zotero.py              # Zero-dependency read-only Zotero SQLite resolver (?immutable=1)
├── service.py             # Stateless PdfTocService (shared by CLI and future FastAPI/Web adapters)
└── cli.py                 # pdftools-cli CLI entry point
tests/                     # Hermetic pytest suite (21 tests, zero external network required)
```

---

## Development & Testing

```bash
./venv/bin/pytest tests -v
```

All unit tests run hermetically (isolated from `~/.pdftools-cli.json` and API keys) in `<1 s`.

---

## Roadmap

- Heading inference (`pdftools-cli infer`) for TOC-less short academic papers using font-size/boldness/section-numbering heuristics.
- Searchable invisible OCR text layer overlay (`pdftools-cli ocr-layer`) for scanned PDFs.
- FastAPI / Web service wrapper directly mounting stateless `PdfTocService`.
