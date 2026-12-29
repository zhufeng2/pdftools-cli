# pdftools-cli

**Local-first, Apple-accelerated PDF CLI toolkit for researchers, Zotero libraries, and AI Agents.**

- **In-Place Millisecond Writes**: PyMuPDF `saveIncr()` updates 50–100+ MB PDFs in ~12–75 ms with `/PageLabels` and expanded chapters (`collapse=2`), falling back atomically via `os.replace()` when needed — zero `*_toc.pdf` clutter.
- **Native-First + Zero-Weight OS-Native OCR**: Reads native text layers directly; on scanned PDFs, uses **0 MB model weights** on both platforms — macOS compiles a 57 KB `Vision.framework` ANE helper, and Windows 10/11 uses built-in **`Windows.Media.Ocr`** (zero-dependency batched PowerShell out of the box, or `< 2 MB` in-process 4x async WinRT bindings). No PyTorch, PaddlePaddle, or ONNX bloat.
- **Zero-Lock Zotero Integration**: Queries `~/Zotero/zotero.sqlite` read-only (`sqlite3 ?immutable=1`, 0 extra dependencies) while Zotero Desktop is open. Pass `zotero:<key|keyword>` to any subcommand.
- **Token-Frugal AI Agent CLI**: Every command outputs `--json`; `read --section "2.1.6"` extracts only that subsection's pages on demand, and `split` divides books into chapter PDFs with shifted sub-bookmarks.
- **Sparse-Diff LLM Compression & Token Confirmation Guard (~¥0.0016/book)**: Offline by default (`--llm off`). Opt-in sparse-diff polishing cuts output tokens by **80%** (`3.8x` faster, ~590 tok / 1.9 s on `qwen3.8-flash`), prompts for manual confirmation whenever estimated input exceeds a configurable threshold (`--max-llm-tokens`, default 6,000; `-y` to auto-approve; `0` for unlimited), locks valid page numbers against tampering, and auto-escalates unusual publisher layouts via a 5-signal quality gate.

---

## Installation

Requires Python 3.10+ (macOS Apple Vision OCR uses system `clang` from Xcode Command Line Tools).

```bash
git clone https://github.com/zhufeng2/pdftools-cli.git
cd pdftools-cli
python3 -m venv venv
./venv/bin/pip install -e .

# Optional: Windows fast in-process WinRT OCR (< 2 MB, 0 model weights), Web API, or Dev tests
./venv/bin/pip install -e '.[windows]'
./venv/bin/pip install -e '.[web]'
./venv/bin/pip install -e '.[dev]'
```

### Windows Ultra-Light Native OCR (`Windows.Media.Ocr`)

On **Windows 10/11**, `pdftools-cli` keeps the footprint minimal (0 MB ML model weights — no ONNX/OpenVINO/CUDA runtime downloads):

| Windows Mode | Install Command | Extra Disk | Runtime Behavior |
| --- | --- | ---: | --- |
| **In-Process Async WinRT (Recommended)** | `pip install -e ".[windows]"` | **< 2 MB** | Direct PyMuPDF `RGBA8` memory buffer → `Windows.Media.Ocr`, 4x async concurrent, 0 temp files, ~100–200 ms/page |
| **Zero-Dep Out-of-the-Box** | `pip install -e .` | **0 MB** | Single-process batched Windows PowerShell 5.1 `Windows.Media.Ocr` fallback |

> **Language Packs:** `Windows.Media.Ocr` uses Windows system OCR packs (`Settings → Time & language → Language & region`, or PowerShell `Add-WindowsCapability -Online -Name "Language.OCR~~~zh-CN~0.0.1.0"`).

```powershell
# Inspect active local OCR backend & mode
pdftools-cli config show

# Auto-detect TOC and write bookmarks in-place (uses Windows.Media.Ocr on scanned PDFs)
pdftools-cli auto book.pdf
```

---

## CLI Reference

Any PDF argument accepts a **file path**, a **single-PDF folder** (`~/Zotero/storage/WSS39PFH`), or **`zotero:<key|keyword>`**, and every command supports `--json`.

| Command | Purpose | Example |
| --- | --- | --- |
| `pdftools-cli auto` | Detect TOC, vote offset, verify, and write bookmarks + `/PageLabels` in-place | `pdftools-cli auto book.pdf` |
| `pdftools-cli zotero` | Search local Zotero PDFs read-only (no DB lock) & find books missing bookmarks | `pdftools-cli zotero --missing-toc --min-pages 80` |
| `pdftools-cli inspect` | Show pages, size, scanned vs digital, bookmarks, and `/PageLabels` | `pdftools-cli inspect zotero:WSS39PFH --json` |
| `pdftools-cli outline` | Print multi-level bookmark tree with inclusive physical page spans | `pdftools-cli outline book.pdf --max-level 2` |
| `pdftools-cli read` | Extract text only for a matched section (native or on-demand local OCR) | `pdftools-cli read book.pdf --section "2.1.6" --max-pages 2 --json` |
| `pdftools-cli split` | Split PDF into per-chapter PDFs at level `L`, preserving shifted sub-bookmarks | `pdftools-cli split book.pdf -L 1 -d ./chapters` |
| `pdftools-cli apply` | Write an edited TOC text file or stdin directly to a PDF | `pdftools-cli apply book.pdf --toc-file toc.txt --offset 15` |
| `pdftools-cli audit` | Audit a PDF or directory recursively for bookmark & page-label health | `pdftools-cli audit ~/Zotero/storage --json` |
| `pdftools-cli config` | Manage local API keys (`0600` in `~/.pdftools-cli.json`, outside Git) | `pdftools-cli config set-key qwen` / `pdftools-cli config show` |

```bash
# Pure local auto-TOC, editor review, or dry-run
pdftools-cli auto book.pdf
pdftools-cli auto book.pdf --edit
pdftools-cli auto book.pdf --dry-run --json

# Native Zotero workflows (close & reopen an already-open Zotero PDF tab to refresh outline)
pdftools-cli zotero --missing-toc --min-pages 80
pdftools-cli auto zotero:WSS39PFH
pdftools-cli read "zotero:Fourier Optics" --section "2.1.6" --max-pages 2 --json
pdftools-cli split zotero:WSS39PFH -L 1 -d ./chapters

# Opt-in LLM OCR typo polish (valid page numbers locked locally)
pdftools-cli auto --llm polish --llm-provider qwen zotero:WSS39PFH
pdftools-cli auto --llm polish zotero:WSS39PFH   # free glm-4-flash fallback
```

---

## Opt-In LLM, Token Compression & Cost Breakdown

Fresh installs default to `--llm off` (0 network calls). API keys live strictly outside Git in `~/.pdftools-cli.json` (`0600`) or environment variables:

```bash
pdftools-cli config set-key qwen   # Alibaba Cloud DashScope (default: qwen3.8-flash; DASHSCOPE_API_KEY)
pdftools-cli config set-key glm    # Zhipu BigModel free fallback (default: glm-4-flash; ZHIPU_API_KEY)
```

Optional personal auto-polish preference in `~/.pdftools-cli.json` (polishes scanned books automatically, keeps clean digital PDFs offline at 0 ms, and auto-escalates unusual publisher layouts to compact LLM parsing):

```json
{
  "default_llm_mode": "polish-scanned",
  "llm_provider": "qwen",
  "qwen_model": "qwen3.8-flash"
}
```

### 3-Layer Sparse-Diff Compression & Budget Guard

1. **Pipe-Delimited Input (`-40%` input tokens)**: Sends `id|level|page|title` instead of repeated JSON keys; structural fallback pre-assembles reading-order lines (`indent|text`) to cut raw coordinate spam by ~70%.
2. **Sparse Diff Patch Output (`-80%` output tokens, `3.8x` faster)**: Returns **only modified entries** (`{"p":[[id,level,page,"fixed_title"],...]}`), eliminating output truncation on 300-entry books.
3. **Thinking-Off + Configurable Token Confirmation + Page Lock**: Forces `enable_thinking=false` on `qwen3*` models, prompts `[y/N]` with estimated tokens/cost if input exceeds `--max-llm-tokens` (default 6,000; override via `--max-llm-tokens N`, `0` for unlimited, or `-y/--yes`), and locks every valid `book_page` locally.

| Protocol (`qwen3.8-flash`, 4 adversarial cases) | Input Tokens | Output Tokens | Total Tokens | Case 1 `polish` Latency | 5x Concurrent Burst |
| --- | ---: | ---: | ---: | ---: | ---: |
| Verbose JSON (echo all entries) | 2,842 | 2,368 | 5,210 | 7.24 s | 9.13 s |
| **Sparse Diff Patch (current)** | **1,693 (-40.4%)** | **468 (-80.2%)** | **2,161 (-58.5%)** | **1.93 s (3.8x faster)** | **2.72 s (3.4x faster)** |

### Real-World Cost (`qwen3.8-flash`, DashScope: ¥0.8 / 1M in, ¥2.7 / 1M out, thinking off)

| Workload | Input Tokens | Output Tokens | Exact Cost | Volume per ¥1 RMB |
| --- | ---: | ---: | ---: | ---: |
| **Native digital PDF** (`off` / `polish-scanned`) | 0 | 0 | **¥0.00** | Unlimited |
| **Benchmark Case 1** (14-entry scanned TOC, 8 typos) | 424 | 169 | **¥0.00080** | ~1,257 calls |
| **Typical scanned textbook** (~50 entries) | ~1,200 | ~250–350 | **¥0.0016–0.0019** | **~520–610 books** |
| **Large scanned textbook** (~300 entries, 561p) | ~5,500 | ~400 | **¥0.0055** | **~180 books** |

### Model Benchmark (Active & Eliminated)

Evaluated on 4 fault-injection cases (real Chinese optics OCR typos + Greek/optical symbols, deliberate page spikes `430` & dropped digit `14`, dirty 2-column 3-line wrap + `2020-2025` year trap, Roman `iv` + missing `'1'`) plus a 5x burst:

| Model | Status | Accuracy (27 checks) | Case 1 `polish` (Speed / Tokens) | 5x Burst | Notes |
| --- | --- | --- | --- | --- | --- |
| **`qwen3.8-flash`** | **Recommended (Paid)** | **23–25 / 27** | **1.93 s / 593 tok** | **2.72 s (5/5)** | Best overall; restores optical symbols (`P₀, Q₀`), cleans dirty headers (`6/6`), repairs page spikes. |
| **`qwen3.7-flash`** | **Fast Polish Option** | 21–22 / 27 | **1.84 s / 597 tok** | **2.47 s (5/5)** | Fastest burst & 6/6 perfect typo `polish`; weaker on raw dirty-layout fallback. |
| **`glm-4-flash`** | **Free Fallback** | 18 / 27 | 30.4 s (pre-diff) | 30.2 s (5/5) | Free with solid concurrency; slower and weaker on domain symbols / page spikes. |
| `qwen3.5-flash` | *Eliminated* | 22 / 27 | 6.9–9.0 s (pre-diff) | 9.3–10.7 s (5/5) | Slower than 3.7/3.8 and dropped chapter number prefixes in Case 4. |
| `glm-4.7-flash` | *Eliminated* | 16 / 27 | Frequent `429 / 1305` | 18.3 s (2/3 raw) | Free tier 1-concurrency limit caused frequent `1305` overload; failed raw page-tag parsing. |

---

## Architecture & Testing

```text
core/
├── models.py              # LineBox, TocNode, OffsetResult, VerifyReport
├── config.py              # ~/.pdftools-cli.json (0600), glm / qwen / openai presets
├── backends/              # Protocols + apple_vision.py, windows_ocr.py, glm_llm.py, registry.py
├── toc_parser.py          # Universal 2D geometric parser & compact visual-line builder
├── offset_verifier.py     # Multi-anchor consensus offset voting & closed-loop verification
├── pdf_engine.py          # PyMuPDF native text, TOC detection, saveIncr/atomic write, split, read, audit
├── zotero.py              # Zero-dependency read-only Zotero SQLite resolver (?immutable=1)
├── service.py             # Stateless PdfTocService (CLI + future FastAPI/Web) + 5-signal quality gate
└── cli.py                 # pdftools-cli entry point
```

```bash
./venv/bin/pytest tests -v   # Hermetic offline suite (isolated from ~/.pdftools-cli.json), <1 s
```

**Roadmap**: TOC-less short paper heading inference (`infer`), searchable OCR overlay (`ocr-layer`), FastAPI service wrapper.
