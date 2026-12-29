"""Patch upstream RapidOcrNcnn sources for single-process multithreaded Vulkan GPU inference."""
from __future__ import annotations

import sys
from pathlib import Path


def _replace_once(content: str, old: str, new: str, label: str) -> str:
    count = content.count(old)
    if count != 1:
        raise RuntimeError(f"Patch '{label}' expected 1 match, found {count}")
    return content.replace(old, new, 1)


def patch_crnn_net(src_dir: Path) -> None:
    path = src_dir / "CrnnNet.cpp"
    text = path.read_text(encoding="utf-8").replace("\r\n", "\n")

    text = _replace_once(
        text,
        '#include "CrnnNet.h"\n',
        (
            '#include "CrnnNet.h"\n'
            "#include <algorithm>\n"
            "#include <atomic>\n"
            "#include <thread>\n"
            "#include <utility>\n"
            "\n"
            "thread_local int g_rapidocr_crnn_threads = 1;\n"
        ),
        "CrnnNet includes and thread_local",
    )

    old_fn = (
        "std::vector<TextLine> CrnnNet::getTextLines(std::vector<cv::Mat> &partImg, const char *path, const char *imgName) {\n"
        "    int size = partImg.size();\n"
        "    std::vector<TextLine> textLines(size);\n"
        "    for (int i = 0; i < size; ++i) {\n"
        "        //OutPut DebugImg\n"
        "        if (isOutputDebugImg) {\n"
        '            std::string debugImgFile = getDebugImgFilePath(path, imgName, i, "-debug-");\n'
        "            saveImg(partImg[i], debugImgFile.c_str());\n"
        "        }\n"
        "\n"
        "        //getTextLine\n"
        "        double startCrnnTime = getCurrentTime();\n"
        "        TextLine textLine = getTextLine(partImg[i]);\n"
        "        double endCrnnTime = getCurrentTime();\n"
        "        textLine.time = endCrnnTime - startCrnnTime;\n"
        "        textLines[i] = textLine;\n"
        "    }\n"
        "    return textLines;\n"
        "}"
    )

    new_fn = (
        "std::vector<TextLine> CrnnNet::getTextLines(std::vector<cv::Mat> &partImg, const char *path, const char *imgName) {\n"
        "    int size = static_cast<int>(partImg.size());\n"
        "    std::vector<TextLine> textLines(size);\n"
        "    if (isOutputDebugImg || size < 4 || g_rapidocr_crnn_threads <= 1) {\n"
        "        for (int i = 0; i < size; ++i) {\n"
        "            if (isOutputDebugImg) {\n"
        '                std::string debugImgFile = getDebugImgFilePath(path, imgName, i, "-debug-");\n'
        "                saveImg(partImg[i], debugImgFile.c_str());\n"
        "            }\n"
        "            double startCrnnTime = getCurrentTime();\n"
        "            TextLine textLine = getTextLine(partImg[i]);\n"
        "            double endCrnnTime = getCurrentTime();\n"
        "            textLine.time = endCrnnTime - startCrnnTime;\n"
        "            textLines[i] = std::move(textLine);\n"
        "        }\n"
        "        return textLines;\n"
        "    }\n"
        "\n"
        "    const int workers = (std::min)(g_rapidocr_crnn_threads, size);\n"
        "    std::atomic<int> nextIdx(0);\n"
        "    std::vector<std::thread> pool;\n"
        "    pool.reserve(workers);\n"
        "    for (int w = 0; w < workers; ++w) {\n"
        "        pool.emplace_back([&]() {\n"
        "            for (;;) {\n"
        "                int i = nextIdx.fetch_add(1);\n"
        "                if (i >= size) break;\n"
        "                double t0 = getCurrentTime();\n"
        "                TextLine tl = getTextLine(partImg[i]);\n"
        "                tl.time = getCurrentTime() - t0;\n"
        "                textLines[i] = std::move(tl);\n"
        "            }\n"
        "        });\n"
        "    }\n"
        "    for (auto &t : pool) {\n"
        "        t.join();\n"
        "    }\n"
        "    return textLines;\n"
        "}"
    )

    text = _replace_once(text, old_fn, new_fn, "CrnnNet::getTextLines parallel loop")
    path.write_text(text, encoding="utf-8", newline="\n")
    print(f"Patched {path}")


def patch_ocr_lite(src_dir: Path) -> None:
    path = src_dir / "OcrLite.cpp"
    text = path.read_text(encoding="utf-8").replace("\r\n", "\n")

    text = _replace_once(
        text,
        "    cv::Mat textBoxPaddingImg = src.clone();",
        "    cv::Mat textBoxPaddingImg;\n    if (isOutputResultImg) {\n        textBoxPaddingImg = src.clone();\n    }",
        "OcrLite guard textBoxPaddingImg clone",
    )
    text = _replace_once(
        text,
        "    drawTextBoxes(textBoxPaddingImg, textBoxes, thickness);",
        "    if (isOutputResultImg) {\n        drawTextBoxes(textBoxPaddingImg, textBoxes, thickness);\n    }",
        "OcrLite guard drawTextBoxes",
    )
    text = _replace_once(
        text,
        (
            "    cv::Mat textBoxImg;\n"
            "\n"
            "    if (originRect.x > 0 && originRect.y > 0) {\n"
            "        textBoxPaddingImg(originRect).copyTo(textBoxImg);\n"
            "    } else {\n"
            "        textBoxImg = textBoxPaddingImg;\n"
            "    }"
        ),
        (
            "    cv::Mat textBoxImg;\n"
            "    if (isOutputResultImg) {\n"
            "        if (originRect.x > 0 && originRect.y > 0) {\n"
            "            textBoxPaddingImg(originRect).copyTo(textBoxImg);\n"
            "        } else {\n"
            "            textBoxImg = textBoxPaddingImg;\n"
            "        }\n"
            "    }"
        ),
        "OcrLite guard textBoxImg crop copy",
    )

    path.write_text(text, encoding="utf-8", newline="\n")
    print(f"Patched {path}")


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit(f"Usage: {sys.argv[0]} <RapidOcrNcnn-root>")
    src_dir = Path(sys.argv[1]) / "src"
    if not src_dir.is_dir():
        raise SystemExit(f"Source directory not found: {src_dir}")
    patch_crnn_net(src_dir)
    patch_ocr_lite(src_dir)
    print("All RapidOcrNcnn upstream patches applied cleanly.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
