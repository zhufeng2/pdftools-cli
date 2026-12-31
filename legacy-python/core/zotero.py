"""Zero-dependency, read-only Zotero library resolver & PDF TOC scanner (stdlib sqlite3 only)."""
from __future__ import annotations

import contextlib
import os
import sqlite3
from pathlib import Path
from typing import Any
from urllib.parse import quote

import pymupdf


def find_zotero_dir(zotero_dir: str | Path | None = None) -> Path:
    """Resolve the local Zotero data directory (--zotero-dir, ZOTERO_DIR env, or ~/Zotero)."""
    if zotero_dir is not None:
        p = Path(zotero_dir).expanduser().resolve()
    else:
        env_dir = os.environ.get("ZOTERO_DIR", "").strip()
        p = Path(env_dir).expanduser().resolve() if env_dir else (Path.home() / "Zotero").resolve()
    if not (p / "zotero.sqlite").is_file():
        raise FileNotFoundError(f"Zotero database not found at {p / 'zotero.sqlite'}")
    return p


def _resolve_attachment_path(zotero_dir: Path, item_key: str, raw_path: str | None) -> Path | None:
    if not raw_path:
        return None
    if raw_path.startswith("storage:"):
        rel = raw_path[len("storage:") :]
        cand = zotero_dir / "storage" / item_key / rel
        return cand if cand.is_file() else None
    # Linked absolute file path
    cand = Path(raw_path).expanduser()
    if cand.is_file():
        return cand.resolve()
    return None


def list_zotero_pdfs(
    *,
    query: str | None = None,
    zotero_dir: str | Path | None = None,
    min_pages: int | None = None,
    missing_toc_only: bool = False,
    inspect_pdfs: bool = False,
    limit: int = 50,
) -> list[dict[str, Any]]:
    """Query non-deleted PDF attachments from local zotero.sqlite without locking the live Zotero app."""
    zdir = find_zotero_dir(zotero_dir)
    db_path = zdir / "zotero.sqlite"
    # ?immutable=1 guarantees zero writes and zero SQLite lock contention while Zotero desktop is open.
    db_uri = f"file:{quote(str(db_path))}?immutable=1"

    sql = """
    SELECT
        i.key AS attach_key,
        pi.key AS parent_key,
        ia.path AS raw_path,
        COALESCE(
            (SELECT v.value
             FROM itemData d
             JOIN fields f ON d.fieldID = f.fieldID
             JOIN itemDataValues v ON d.valueID = v.valueID
             WHERE d.itemID = COALESCE(ia.parentItemID, i.itemID)
               AND f.fieldName = 'title'
             LIMIT 1),
            ''
        ) AS title
    FROM items i
    JOIN itemAttachments ia ON i.itemID = ia.itemID
    LEFT JOIN items pi ON pi.itemID = ia.parentItemID
    LEFT JOIN deletedItems del ON del.itemID = i.itemID
    LEFT JOIN deletedItems pdel ON pdel.itemID = ia.parentItemID
    WHERE ia.contentType = 'application/pdf'
      AND del.itemID IS NULL
      AND pdel.itemID IS NULL
    ORDER BY i.dateModified DESC
    """

    q_low = query.strip().lower() if query else ""
    need_pdf_open = inspect_pdfs or missing_toc_only or (min_pages is not None)
    results: list[dict[str, Any]] = []

    with contextlib.closing(sqlite3.connect(db_uri, uri=True)) as conn:
        for attach_key, parent_key, raw_path, title in conn.execute(sql):
            pdf_path = _resolve_attachment_path(zdir, str(attach_key), raw_path)
            if pdf_path is None:
                continue

            title_str = str(title or "").strip() or pdf_path.stem
            if q_low:
                haystack = f"{attach_key} {parent_key or ''} {title_str} {pdf_path.name}".lower()
                if q_low not in haystack:
                    continue

            item: dict[str, Any] = {
                "key": str(attach_key),
                "parent_key": str(parent_key) if parent_key else None,
                "title": title_str,
                "pdf_path": str(pdf_path),
            }

            if need_pdf_open:
                try:
                    with pymupdf.open(str(pdf_path)) as doc:
                        total_pages = len(doc)
                        if min_pages is not None and total_pages < min_pages:
                            continue
                        toc = doc.get_toc()
                except Exception:
                    continue

                levels = sorted({int(e[0]) for e in toc})
                has_usable_toc = len(toc) >= 3 and (len(levels) >= 2 or total_pages < 40)
                if missing_toc_only and has_usable_toc:
                    continue

                item["total_pages"] = total_pages
                item["bookmark_count"] = len(toc)
                item["levels"] = levels
                item["needs_toc"] = not has_usable_toc

            results.append(item)
            if limit > 0 and len(results) >= limit:
                break

    return results


def resolve_zotero_pdf(query: str, *, zotero_dir: str | Path | None = None) -> Path:
    """Resolve a Zotero attachment key (e.g. 'WSS39PFH') or title/filename keyword to a single PDF path."""
    q = query.strip()
    if not q:
        raise ValueError("Empty Zotero query; pass an attachment key or title keyword after 'zotero:'")

    matches = list_zotero_pdfs(query=q, zotero_dir=zotero_dir, inspect_pdfs=False, limit=0)
    if not matches:
        raise FileNotFoundError(f"No Zotero PDF attachment matched '{q}'")

    # Prefer exact attachment key match first, then unique parent key match
    q_up = q.upper()
    exact_attach = [m for m in matches if m["key"].upper() == q_up]
    if len(exact_attach) == 1:
        return Path(exact_attach[0]["pdf_path"]).resolve()

    exact_parent = [m for m in matches if m["parent_key"] and m["parent_key"].upper() == q_up]
    if len(exact_parent) == 1:
        return Path(exact_parent[0]["pdf_path"]).resolve()
    if len(exact_parent) > 1:
        preview = "\n".join(
            f"  - zotero:{m['key']}  {m['title']} ({Path(m['pdf_path']).name})"
            for m in exact_parent[:8]
        )
        raise ValueError(
            f"Parent key '{q}' has {len(exact_parent)} PDF attachments. Specify an exact attachment key:\n{preview}"
        )

    if len(matches) == 1:
        return Path(matches[0]["pdf_path"]).resolve()

    preview = "\n".join(
        f"  - zotero:{m['key']}  {m['title']} ({Path(m['pdf_path']).name})"
        for m in matches[:8]
    )
    raise ValueError(
        f"Multiple Zotero PDFs matched '{q}' ({len(matches)} matches). Specify an exact key:\n{preview}"
    )
