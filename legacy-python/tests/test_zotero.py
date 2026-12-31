"""Unit tests for zero-dependency read-only Zotero SQLite integration."""
from __future__ import annotations

import json
import sqlite3
from pathlib import Path

import pymupdf
import pytest

from core.cli import main as cli_main
from core.zotero import list_zotero_pdfs, resolve_zotero_pdf


def _make_mock_zotero(tmp_path: Path) -> Path:
    zdir = tmp_path / "Zotero"
    (zdir / "storage" / "BOOK0001").mkdir(parents=True)
    (zdir / "storage" / "BOOK0002").mkdir(parents=True)
    (zdir / "storage" / "TRASH001").mkdir(parents=True)

    # Book 1: 60 pages, NO bookmarks (needs TOC)
    p1 = zdir / "storage" / "BOOK0001" / "Modern Optics.pdf"
    doc = pymupdf.open()
    for _ in range(60):
        doc.new_page()
    doc.save(str(p1))
    doc.close()

    # Book 2: 50 pages, already has multi-level bookmarks
    p2 = zdir / "storage" / "BOOK0002" / "Fourier Optics.pdf"
    doc = pymupdf.open()
    for _ in range(50):
        doc.new_page()
    doc.set_toc([[1, "1 Intro", 1], [2, "1.1 Sub", 2], [1, "2 Next", 10]])
    doc.save(str(p2))
    doc.close()

    # Book 3: trashed item (must be excluded)
    p3 = zdir / "storage" / "TRASH001" / "Deleted Book.pdf"
    doc = pymupdf.open()
    doc.new_page()
    doc.save(str(p3))
    doc.close()

    db = zdir / "zotero.sqlite"
    conn = sqlite3.connect(str(db))
    conn.executescript(
        """
        CREATE TABLE items (itemID INTEGER PRIMARY KEY, key TEXT, dateModified TEXT);
        CREATE TABLE itemAttachments (
            itemID INTEGER PRIMARY KEY, parentItemID INTEGER, contentType TEXT, path TEXT
        );
        CREATE TABLE deletedItems (itemID INTEGER PRIMARY KEY);
        CREATE TABLE fields (fieldID INTEGER PRIMARY KEY, fieldName TEXT);
        CREATE TABLE itemDataValues (valueID INTEGER PRIMARY KEY, value TEXT);
        CREATE TABLE itemData (itemID INTEGER, fieldID INTEGER, valueID INTEGER);

        INSERT INTO fields VALUES (1, 'title');

        INSERT INTO items VALUES (10, 'PARENT01', '2026-01-01');
        INSERT INTO items VALUES (11, 'BOOK0001', '2026-01-02');
        INSERT INTO itemAttachments VALUES (11, 10, 'application/pdf', 'storage:Modern Optics.pdf');
        INSERT INTO itemDataValues VALUES (100, 'Modern Optical Lens Design');
        INSERT INTO itemData VALUES (10, 1, 100);

        INSERT INTO items VALUES (20, 'PARENT02', '2026-01-03');
        INSERT INTO items VALUES (21, 'BOOK0002', '2026-01-04');
        INSERT INTO itemAttachments VALUES (21, 20, 'application/pdf', 'storage:Fourier Optics.pdf');
        INSERT INTO itemDataValues VALUES (200, 'Introduction to Fourier Optics');
        INSERT INTO itemData VALUES (20, 1, 200);

        INSERT INTO items VALUES (31, 'TRASH001', '2026-01-05');
        INSERT INTO itemAttachments VALUES (31, NULL, 'application/pdf', 'storage:Deleted Book.pdf');
        INSERT INTO deletedItems VALUES (31);
        """
    )
    conn.commit()
    conn.close()
    return zdir


def test_zotero_list_and_resolve_read_only(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]) -> None:
    zdir = _make_mock_zotero(tmp_path)
    monkeypatch.setenv("ZOTERO_DIR", str(zdir))

    all_items = list_zotero_pdfs(inspect_pdfs=True)
    assert len(all_items) == 2
    assert {i["key"] for i in all_items} == {"BOOK0001", "BOOK0002"}

    missing = list_zotero_pdfs(missing_toc_only=True, min_pages=40)
    assert len(missing) == 1
    assert missing[0]["key"] == "BOOK0001"
    assert missing[0]["needs_toc"] is True

    # Resolve by attachment key, parent key, and title keyword
    assert resolve_zotero_pdf("BOOK0001").name == "Modern Optics.pdf"
    assert resolve_zotero_pdf("PARENT02").name == "Fourier Optics.pdf"
    assert resolve_zotero_pdf("Lens Design").name == "Modern Optics.pdf"

    # Ambiguous query raises clear ValueError
    with pytest.raises(ValueError, match="Multiple Zotero PDFs"):
        resolve_zotero_pdf("Optics")

    # End-to-end CLI via zotero: URI prefix & pdftoc zotero command
    rc = cli_main(["inspect", "zotero:BOOK0001", "--json"])
    assert rc == 0
    insp = json.loads(capsys.readouterr().out)
    assert insp["total_pages"] == 60
    assert insp["bookmark_count"] == 0

    rc = cli_main(["zotero", "--missing-toc", "--min-pages", "40", "--json"])
    assert rc == 0
    zout = json.loads(capsys.readouterr().out)
    assert zout["count"] == 1
    assert zout["items"][0]["key"] == "BOOK0001"
