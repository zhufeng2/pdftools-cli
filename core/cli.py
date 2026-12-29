"""Token-frugal headless CLI entry point for pdftools-cli."""
from __future__ import annotations

import argparse
import getpass
import json
import os
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any, Sequence

from core.backends.registry import list_ocr_capabilities
from core.config import (
    CONFIG_PATH,
    PROVIDER_PRESETS,
    get_default_llm_mode,
    get_llm_model,
    get_provider_api_key,
    infer_llm_provider,
    load_config,
    save_config,
)
from core.service import PdfTocService


def _parse_page_range(spec: str) -> tuple[int, int]:
    cleaned = spec.strip()
    if "-" in cleaned:
        parts = cleaned.split("-", 1)
        return int(parts[0].strip()), int(parts[1].strip())
    single = int(cleaned)
    return single, single


def _confirm_over_budget(est_tokens: int, threshold: int, model: str) -> bool:
    if not sys.stdin.isatty():
        return False
    est_in_cost = est_tokens * 0.8 / 1_000_000
    try:
        ans = input(
            f"[LLM Token Confirm] Estimated ~{est_tokens} input tokens (~¥{est_in_cost:.4f} input on {model}) "
            f"exceeds threshold {threshold}. Continue? [y/N]: "
        )
    except EOFError:
        return False
    return ans.strip().lower() in ("y", "yes")


def _open_in_editor(initial_text: str) -> str:
    editor = os.environ.get("VISUAL") or os.environ.get("EDITOR") or "vi"
    fd, tmp_name = tempfile.mkstemp(prefix="pdftools_edit_", suffix=".txt")
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(initial_text)
        cmd = shlex.split(editor) + [str(tmp_path)]
        proc = subprocess.run(cmd, check=False)
        if proc.returncode != 0:
            raise RuntimeError(f"Editor exited with code {proc.returncode}")
        return tmp_path.read_text(encoding="utf-8")
    finally:
        if tmp_path.exists():
            tmp_path.unlink()


def _emit(payload: dict[str, Any], *, as_json: bool, human_fn) -> None:
    if as_json:
        print(json.dumps(payload, ensure_ascii=False, separators=(",", ":")))
    else:
        human_fn(payload)


def _print_auto(data: dict[str, Any]) -> None:
    tp = data["toc_pages"]
    off = data["offset"]
    ver = data["verification"]
    llm_tag = ""
    if data.get("llm_used"):
        tok = (data.get("llm_usage") or {}).get("total_tokens")
        tok_part = f"/{tok}tok" if tok else ""
        llm_tag = f", llm={data['llm_model']}{tok_part}"
    print(
        f"[{data['status']}] {Path(data['pdf_path']).name} "
        f"({data['total_pages']}p, {'scanned' if data['is_scanned'] else 'digital'}, "
        f"source={data['extraction_source']}{llm_tag})"
    )
    print(
        f"  TOC pages: {tp[0]}-{tp[1]} | entries: {data['entry_count']} | "
        f"offset: {off['offset']} (votes={off['votes']}, conf={ver['confidence']}, "
        f"hit={ver['matched_anchors']}/{ver['sampled_anchors']})"
    )
    timings = data.get("timings_ms")
    if isinstance(timings, dict) and timings:
        ocr_ops = data.get("ocr_pages_count")
        ocr_tag = f", ocr_ops={ocr_ops}" if ocr_ops is not None else ""
        print(
            f"  Timings: probe={timings.get('toc_probe_ms', 0):.0f}ms, "
            f"toc_ocr={timings.get('toc_ocr_ms', 0):.0f}ms, "
            f"off_sample={timings.get('offset_sample_ms', 0):.0f}ms, "
            f"off_verify={timings.get('offset_verify_ms', 0):.0f}ms, "
            f"total={timings.get('total_ms', data.get('elapsed_ms', 0)):.0f}ms{ocr_tag}"
        )
    if data.get("write"):
        w = data["write"]
        print(
            f"  Written: {w['output_path']} ({w['save_mode']}, {w['elapsed_ms']} ms, "
            f"page_labels={w['page_labels_written']})"
        )
    if ver.get("warnings"):
        for warn in ver["warnings"]:
            print(f"  Warning: {warn}")


def _print_inspect(data: dict[str, Any]) -> None:
    mb = data["file_size_bytes"] / (1024 * 1024)
    print(
        f"{Path(data['pdf_path']).name}: {data['total_pages']} pages, {mb:.1f} MB, "
        f"{'scanned' if data['is_scanned'] else 'digital'}, "
        f"bookmarks={data['bookmark_count']}, page_labels={len(data['page_labels'])}, "
        f"can_save_incr={data['can_save_incrementally']}"
    )


def _print_outline(data: dict[str, Any]) -> None:
    print(f"Outline ({data['count']} entries, {data['total_pages']} pages):")
    for item in data["entries"]:
        indent = "  " * max(0, item["level"] - 1)
        span = (
            f"p.{item['pdf_page']}-{item['pdf_end']}"
            if item["pdf_end"] > item["pdf_page"]
            else f"p.{item['pdf_page']}"
        )
        print(f"{indent}{item['title']}  [{span}]")


def _print_read(data: dict[str, Any]) -> None:
    sec = data["section"]
    print(
        f"Section: {sec['title']} (p.{sec['pdf_page']}-{sec['pdf_end']}, "
        f"read={len(data['pages_read'])}/{data['total_section_pages']} pages, source={data['source']})"
    )
    for pg in data["pages"]:
        print(f"\n--- Page {pg['pdf_page']} ---")
        print(pg["text"])


def _print_split(data: dict[str, Any]) -> None:
    print(
        f"Split {Path(data['source_pdf']).name} at level {data['level']} -> "
        f"{data['chapters_created']} files in {data['output_dir']}"
    )
    for item in data["files"]:
        sp, ep = item["source_pages"]
        print(
            f"  {item['index']:02d}. {Path(item['path']).name} "
            f"(p.{sp}-{ep}, {item['page_count']}p, {item['sub_bookmarks']} bookmarks)"
        )


def _print_apply(data: dict[str, Any]) -> None:
    w = data["write"]
    print(
        f"[written] {w['output_path']} ({w['bookmark_count']} bookmarks, "
        f"offset={data['offset']}, {w['save_mode']}, {w['elapsed_ms']} ms)"
    )


def _print_audit(data: dict[str, Any]) -> None:
    if "results" in data:
        print(
            f"Audit {data['directory']}: {data['healthy_pdfs']}/{data['total_pdfs']} healthy "
            f"({data['unhealthy_pdfs']} need attention)"
        )
        for r in data["results"]:
            flag = "OK" if r["healthy"] else "ISSUES"
            print(
                f"  [{flag}] {Path(r['pdf_path']).name}: {r['total_pages']}p, "
                f"bookmarks={r['bookmark_count']}, issues={r['issues']}"
            )
    else:
        flag = "OK" if data["healthy"] else "ISSUES"
        print(
            f"[{flag}] {Path(data['pdf_path']).name}: {data['total_pages']}p, "
            f"{'scanned' if data['is_scanned'] else 'digital'}, "
            f"bookmarks={data['bookmark_count']}, levels={data['levels']}, "
            f"page_labels={data['page_label_count']}, issues={data['issues']}"
        )


def _print_zotero(data: dict[str, Any]) -> None:
    print(f"Zotero ({data['zotero_dir']}): {data['count']} matched PDF(s)")
    for item in data["items"]:
        extra = ""
        if "total_pages" in item:
            tag = "NEEDS_TOC" if item.get("needs_toc") else "OK"
            extra = f" [{tag}, {item['total_pages']}p, bookmarks={item['bookmark_count']}]"
        print(f"  zotero:{item['key']}  {item['title']}{extra}")


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="pdftools-cli",
        description="Local-first PDF CLI toolkit: TOC extractor, verifier, in-place writer, Zotero integration, reader, and splitter.",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    # auto
    p_auto = sub.add_parser("auto", help="Auto-detect TOC, vote offset, verify, and write bookmarks in-place")
    p_auto.add_argument("pdf", help="PDF path, single-PDF folder, or zotero:<key|keyword>")
    p_auto.add_argument("-o", "--output", default=None, help="Explicit output PDF path (default: in-place)")
    p_auto.add_argument("--offset", type=int, default=None, help="Manual page offset (pdf_page = book_page + offset)")
    p_auto.add_argument("--toc-pages", default=None, help="Explicit 1-based TOC page range, e.g. 7-15")
    p_auto.add_argument(
        "--ocr",
        choices=("auto", "apple", "winrt"),
        default=None,
        help="OS-native local OCR backend for scanned PDFs (default: auto; macOS=apple, Windows=winrt)",
    )
    p_auto.add_argument(
        "--llm",
        choices=("off", "polish", "polish-scanned", "auto", "always", "never"),
        default=None,
        help="LLM policy (default: ~/.pdftools-cli.json default_llm_mode or 'off'). "
        "Use polish, polish-scanned, auto, always, or off",
    )
    p_auto.add_argument(
        "--llm-provider",
        choices=("glm", "qwen", "openai"),
        default=None,
        help="LLM provider (default: glm; optional paid: qwen / openai; auto-inferred from --llm-model)",
    )
    p_auto.add_argument(
        "--llm-model",
        default=None,
        help="LLM model ID (default: glm-4-flash for glm; qwen-turbo/qwen-plus for qwen)",
    )
    p_auto.add_argument(
        "--llm-fallback-model",
        default=None,
        help="Optional fallback model on rate/concurrency limits",
    )
    p_auto.add_argument(
        "--max-llm-tokens",
        type=int,
        default=None,
        help="Soft input-token confirmation threshold before calling LLM (default: 6000; 0 = unlimited)",
    )
    p_auto.add_argument(
        "-y",
        "--yes",
        action="store_true",
        help="Auto-approve LLM calls that exceed --max-llm-tokens without prompting",
    )
    p_auto.add_argument("--edit", action="store_true", help="Review/edit parsed TOC in $EDITOR before writing")
    p_auto.add_argument("--dry-run", action="store_true", help="Extract and verify without modifying PDF")
    p_auto.add_argument("--force", action="store_true", help="Write bookmarks even if verification confidence is low")
    p_auto.add_argument("--no-page-labels", action="store_true", help="Skip writing PDF logical /PageLabels")
    p_auto.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # inspect
    p_insp = sub.add_parser("inspect", help="Inspect PDF metadata, text layer, outline, and page labels")
    p_insp.add_argument("pdf", help="Path to PDF file")
    p_insp.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # outline
    p_out = sub.add_parser("outline", help="Display structured PDF outline with physical page spans")
    p_out.add_argument("pdf", help="Path to PDF file")
    p_out.add_argument("--max-level", type=int, default=None, help="Limit maximum outline depth displayed")
    p_out.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # read
    p_read = sub.add_parser("read", help="Read text only for a matched outline section (token-frugal)")
    p_read.add_argument("pdf", help="Path to PDF file")
    p_read.add_argument("--section", required=True, help="Section number or title keyword (e.g. '2.1.6')")
    p_read.add_argument("--max-pages", type=int, default=10, help="Maximum pages to extract (default: 10)")
    p_read.add_argument(
        "--ocr",
        choices=("auto", "apple", "winrt"),
        default=None,
        help="OS-native local OCR backend for scanned PDFs (default: auto)",
    )
    p_read.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # split
    p_split = sub.add_parser("split", help="Split PDF by bookmark level and preserve shifted sub-bookmarks")
    p_split.add_argument("pdf", help="Path to PDF file")
    p_split.add_argument("-L", "--level", type=int, default=1, help="Bookmark level to split at (default: 1)")
    p_split.add_argument("-d", "--dir", dest="output_dir", default=None, help="Output directory for chapter PDFs")
    p_split.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # apply
    p_apply = sub.add_parser("apply", help="Apply an edited TOC text file or stdin directly to a PDF")
    p_apply.add_argument("pdf", help="Path to PDF file")
    src_group = p_apply.add_mutually_exclusive_group(required=True)
    src_group.add_argument("--toc-file", help="Path to indented TOC text file")
    src_group.add_argument("--stdin", action="store_true", help="Read indented TOC text from stdin")
    p_apply.add_argument("--offset", type=int, default=0, help="Page offset to add to non-absolute entries")
    p_apply.add_argument("-o", "--output", default=None, help="Explicit output PDF path (default: in-place)")
    p_apply.add_argument("--no-page-labels", action="store_true", help="Skip writing PDF logical /PageLabels")
    p_apply.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # audit
    p_audit = sub.add_parser("audit", help="Audit a PDF or directory of PDFs for bookmark & label health")
    p_audit.add_argument("path", help="Path to a PDF file, directory, or zotero:<key|keyword>")
    p_audit.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # zotero
    p_zot = sub.add_parser("zotero", help="Search local Zotero PDF attachments read-only without DB locks")
    p_zot.add_argument("query", nargs="?", default=None, help="Optional attachment key or title/filename keyword")
    p_zot.add_argument("--zotero-dir", default=None, help="Custom Zotero data directory (default: ~/Zotero)")
    p_zot.add_argument("--min-pages", type=int, default=None, help="Filter to PDFs with at least N pages (e.g. 80)")
    p_zot.add_argument("--missing-toc", action="store_true", help="Show only PDFs missing usable multi-level bookmarks")
    p_zot.add_argument("--inspect", action="store_true", help="Include page count and bookmark status for each match")
    p_zot.add_argument("--limit", type=int, default=50, help="Max results to display (default: 50)")
    p_zot.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    # config
    p_cfg = sub.add_parser("config", help="Manage local API keys in ~/.pdftools-cli.json (0600, outside git)")
    cfg_sub = p_cfg.add_subparsers(dest="cfg_action", required=True)
    p_set = cfg_sub.add_parser("set-key", help="Prompt and save an API key locally for glm, qwen, or openai")
    p_set.add_argument("provider", choices=("glm", "qwen", "openai"), help="LLM provider name")
    p_show = cfg_sub.add_parser("show", help="Show configured provider key status (never prints secrets)")
    p_show.add_argument("--json", action="store_true", help="Emit compact JSON summary")

    return parser


def main(argv: Sequence[str] | None = None, *, service: PdfTocService | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    svc = service or PdfTocService()

    try:
        if args.command == "auto":
            toc_range = _parse_page_range(args.toc_pages) if args.toc_pages is not None else None
            edit_cb = _open_in_editor if args.edit else None
            confirm_cb = (lambda *_: True) if args.yes else (None if args.json else _confirm_over_budget)
            data = svc.auto(
                args.pdf,
                output_path=args.output,
                offset=args.offset,
                toc_pages=toc_range,
                ocr_backend=args.ocr,
                llm_mode=args.llm,
                llm_provider=args.llm_provider,
                llm_model=args.llm_model,
                llm_fallback_model=args.llm_fallback_model,
                max_llm_tokens=args.max_llm_tokens,
                llm_confirm_callback=confirm_cb,
                dry_run=args.dry_run,
                force=args.force,
                write_page_labels=not args.no_page_labels,
                edit_callback=edit_cb,
            )
            _emit(data, as_json=args.json, human_fn=_print_auto)
            return 0 if data["status"] in ("written", "dry_run") else 2

        if args.command == "inspect":
            data = svc.inspect(args.pdf)
            _emit(data, as_json=args.json, human_fn=_print_inspect)
            return 0

        if args.command == "outline":
            data = svc.outline(args.pdf, max_level=args.max_level)
            _emit(data, as_json=args.json, human_fn=_print_outline)
            return 0

        if args.command == "read":
            data = svc.read(
                args.pdf,
                section=args.section,
                max_pages=args.max_pages,
                ocr_backend=args.ocr,
            )
            _emit(data, as_json=args.json, human_fn=_print_read)
            return 0

        if args.command == "split":
            data = svc.split(args.pdf, level=args.level, output_dir=args.output_dir)
            _emit(data, as_json=args.json, human_fn=_print_split)
            return 0

        if args.command == "apply":
            toc_text = (
                sys.stdin.read()
                if args.stdin
                else Path(args.toc_file).read_text(encoding="utf-8")
            )
            data = svc.apply(
                args.pdf,
                toc_text=toc_text,
                offset=args.offset,
                output_path=args.output,
                write_page_labels=not args.no_page_labels,
            )
            _emit(data, as_json=args.json, human_fn=_print_apply)
            return 0

        if args.command == "audit":
            data = svc.audit(args.path)
            _emit(data, as_json=args.json, human_fn=_print_audit)
            return 0

        if args.command == "zotero":
            data = svc.zotero_list(
                query=args.query,
                zotero_dir=args.zotero_dir,
                min_pages=args.min_pages,
                missing_toc_only=args.missing_toc,
                inspect_pdfs=args.inspect,
                limit=args.limit,
            )
            _emit(data, as_json=args.json, human_fn=_print_zotero)
            return 0

        if args.command == "config":
            if args.cfg_action == "set-key":
                prov = args.provider
                cfg_key = PROVIDER_PRESETS[prov]["cfg_keys"][0]
                if sys.stdin.isatty():
                    secret = getpass.getpass(f"Enter {prov} API key (hidden): ").strip()
                else:
                    secret = sys.stdin.read().strip()
                if not secret:
                    raise ValueError("Empty API key; nothing saved.")
                cfg = load_config()
                cfg[cfg_key] = secret
                saved = save_config(cfg)
                print(f"Saved {prov} key ({cfg_key}) to {saved} (0600)")
                return 0
            if args.cfg_action == "show":
                status = {
                    prov: bool(get_provider_api_key(prov))
                    for prov in ("glm", "qwen", "openai")
                }
                def_mode = get_default_llm_mode(default="off")
                def_prov = infer_llm_provider()
                def_model = get_llm_model(provider=def_prov)
                ocr_info = list_ocr_capabilities()
                payload = {
                    "config_path": str(CONFIG_PATH),
                    "default_llm_mode": def_mode,
                    "default_provider": def_prov,
                    "default_model": def_model,
                    "configured": status,
                    "ocr": ocr_info,
                }
                def _print_cfg(d: dict[str, Any]) -> None:
                    ocr_d = d["ocr"]
                    mode_tag = f" ({ocr_d['active_mode']})" if ocr_d.get("active_mode") else ""
                    print(
                        f"Config ({d['config_path']}): "
                        f"mode={d['default_llm_mode']}, provider={d['default_provider']} ({d['default_model']}) | "
                        f"ocr={ocr_d.get('active_backend') or 'none'}{mode_tag} | "
                        + ", ".join(f"{k}={'set' if v else 'unset'}" for k, v in d["configured"].items())
                    )
                _emit(payload, as_json=args.json, human_fn=_print_cfg)
                return 0

        parser.error(f"Unknown command: {args.command}")
        return 2
    except Exception as exc:
        err_payload = {"error": type(exc).__name__, "message": str(exc)}
        if getattr(args, "json", False):
            print(json.dumps(err_payload, ensure_ascii=False, separators=(",", ":")))
        else:
            print(f"Error ({type(exc).__name__}): {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
