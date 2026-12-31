# InkMark PDF (`pdftools-cli`)

纯 Rust 重构的跨平台单文件 PDF 目录工具（`6.49 MiB`，含极简 `egui` 桌面 GUI 与全量 9 命令 CLI）。支持电子版原生解析、扫描版 Vulkan RapidOCR、可选 LLM 稀疏差分润色、Zotero 零锁直连、章节拆分与健康体检。

## 目录结构

```text
pdftools-cli/
├── Cargo.toml                 # Rust 工作区（主版本）
├── Cargo.lock
├── crates/
│   ├── pdftools-core/         # 核心引擎（PDF 懒加载/解密/书签/拆分/体检/OCR/LLM/Zotero）
│   └── pdftools-app/          # InkMark PDF 桌面 GUI + 全量 CLI 入口
├── target/release/
│   ├── inkmark-pdf.exe        # Windows 桌面端 + CLI 单文件成品（双击即用）
│   └── pdftools.exe           # 同上 CLI 别名
├── legacy-python/             # Python 原版对照旧档（保留作算法参考与回归基准）
├── tools/rapidocr-ncnn-json/  # 本地 C++ Vulkan OCR 辅助工具源码
├── android/                   # Android Material 3 主题骨架（待接入 Compose 页面与 JNI）
└── .github/workflows/         # RapidOcrNcnn-json 构建工作流
```

## 快速使用

- **桌面端**：直接双击 `target/release/inkmark-pdf.exe`（支持浅色/深色模式、单文件双栏对比、全自动批量、PDF 按章拆分、目录健康体检、Zotero 本地书库直连）。
- **命令行（全量 9 命令，均支持 `--json` 与 `zotero:<KEY|关键词>`）**：

```powershell
# 自动识别并写入目录与 /PageLabels（加 --dry-run 仅预览不改文件）
.\target\release\pdftools.exe auto book.pdf --dry-run --json

# 常用子命令
.\target\release\pdftools.exe inspect book.pdf --json
.\target\release\pdftools.exe outline book.pdf --max-level 2
.\target\release\pdftools.exe read book.pdf --section "2.1" --max-pages 3
.\target\release\pdftools.exe split book.pdf -L 1 --out .\chapters
.\target\release\pdftools.exe apply book.pdf --toc-file toc.txt --offset 12
.\target\release\pdftools.exe audit .\books --json
.\target\release\pdftools.exe zotero --missing-toc --inspect --limit 20
.\target\release\pdftools.exe config show
.\target\release\pdftools.exe config test
```

## 本地构建与测试（Windows MinGW）

```powershell
# 为避免 MinGW 链接器受中文路径影响，将 CARGO_TARGET_DIR 指向纯 ASCII 路径
$env:CARGO_TARGET_DIR = "$env:USERPROFILE\.cache\pdftools-rs-core-fix"
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

## Python 对比旧档

原 Python 实现已完整归档至 `legacy-python/`，如需与 Rust 做精度/耗时对照：

```powershell
cd legacy-python
.\venv\Scripts\python.exe -m core.cli auto book.pdf --dry-run --llm off --json
```
