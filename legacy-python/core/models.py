"""Core data models for pdftools-cli."""
from __future__ import annotations

from dataclasses import asdict, dataclass, field
from typing import Any


@dataclass(slots=True)
class LineBox:
    """A single recognized or extracted text box in top-left normalized [0, 1] coordinates."""

    text: str
    x: float
    y: float
    w: float
    h: float
    page: int
    confidence: float = 1.0

    @property
    def x_right(self) -> float:
        return self.x + self.w

    @property
    def y_bottom(self) -> float:
        return self.y + self.h

    @property
    def y_center(self) -> float:
        return self.y + self.h * 0.5

    def to_dict(self) -> dict[str, Any]:
        return {
            "text": self.text,
            "x": round(self.x, 4),
            "y": round(self.y, 4),
            "w": round(self.w, 4),
            "h": round(self.h, 4),
            "page": self.page,
            "confidence": round(self.confidence, 4),
        }


@dataclass(slots=True)
class TocNode:
    """A structured table-of-contents node with both printed and physical PDF page spans."""

    level: int
    title: str
    book_page: int | None
    pdf_page: int = 0
    pdf_end: int = 0
    is_absolute: bool = False
    is_roman: bool = False
    roman_label: str = ""
    source_page: int = 0

    def to_dict(self) -> dict[str, Any]:
        return {
            "level": self.level,
            "title": self.title,
            "book_page": self.book_page,
            "pdf_page": self.pdf_page,
            "pdf_end": self.pdf_end,
            "is_absolute": self.is_absolute,
            "is_roman": self.is_roman,
            "roman_label": self.roman_label,
        }


@dataclass(slots=True)
class OffsetResult:
    """Result of multi-anchor consensus offset voting."""

    offset: int
    votes: dict[int, int] = field(default_factory=dict)
    matched_anchors: list[dict[str, Any]] = field(default_factory=list)
    total_anchors: int = 0
    confidence: str = "low"
    method: str = "consensus_vote"

    def to_dict(self) -> dict[str, Any]:
        return {
            "offset": self.offset,
            "votes": {str(k): v for k, v in sorted(self.votes.items(), key=lambda kv: (-kv[1], kv[0]))},
            "matched_anchors": self.matched_anchors,
            "total_anchors": self.total_anchors,
            "confidence": self.confidence,
            "method": self.method,
        }


@dataclass(slots=True)
class VerifyReport:
    """Closed-loop self-verification report for a parsed/resolved TOC."""

    confidence: str
    total_nodes: int
    monotonicity_issues: list[dict[str, Any]] = field(default_factory=list)
    out_of_range_issues: list[dict[str, Any]] = field(default_factory=list)
    level_jumps_fixed: int = 0
    sampled_anchors: int = 0
    matched_anchors: int = 0
    hit_rate: float = 0.0
    warnings: list[str] = field(default_factory=list)
    ok: bool = True

    def to_dict(self) -> dict[str, Any]:
        d = asdict(self)
        d["hit_rate"] = round(self.hit_rate, 4)
        return d
