#!/usr/bin/env python3
"""Static quality gate and audit report generator for Xiya Browser.

The gate is intentionally deterministic and dependency-free so it can run on
GitHub-hosted runners without building the desktop or server binaries.
"""

from __future__ import annotations

import argparse
import collections
import hashlib
import json
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Iterable

ROOT = Path(__file__).resolve().parents[2]
CONFIG_PATH = ROOT / "tools" / "quality" / "baseline.json"

SOURCE_ROOTS = (
    "apps/desktop/src",
    "apps/desktop/src-tauri/src",
    "apps/team-server/src",
    "apps/team-server/tests",
    "tools/local-api",
)
SOURCE_SUFFIXES = {".rs", ".ts", ".tsx", ".mjs", ".js"}
TEXT_SUFFIXES = SOURCE_SUFFIXES | {
    ".py",
    ".md",
    ".json",
    ".yml",
    ".yaml",
    ".toml",
    ".sh",
    ".ps1",
    ".css",
    ".html",
}
SKIP_DIRS = {".git", "node_modules", "target", "dist", ".venv", "__pycache__"}

CONFLICT_START_RE = re.compile(r"^<<<<<<<(?:[ \t].*)?$")
CONFLICT_MIDDLE_RE = re.compile(r"^=======$")
CONFLICT_END_RE = re.compile(r"^>>>>>>>(?:[ \t].*)?$")
TODO_RE = re.compile(r"\b(?:TODO|FIXME|HACK|XXX)\b")
OK_DISCARD_RE = re.compile(r"\.ok\s*\(\s*\)\s*\?")
UNSAFE_RE = re.compile(r"\bunsafe\b")
INLINE_TEST_MODULE_RE = re.compile(
    r"(?m)^[ \t]*#\[cfg\([^\]]*test[^\]]*\)\][ \t]*\r?\n"
    r"(?:[ \t]*//[^\r\n]*\r?\n)*"
    r"[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?mod[ \t]+[A-Za-z_]\w*"
)
RUST_FN_RE = re.compile(
    r"(?m)^[ \t]*(?:pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?fn[ \t]+"
    r"([A-Za-z_]\w*)[ \t]*(?:<[^>{};]*>)?[ \t]*\("
)
RUST_TEST_RE = re.compile(r"#\[(?:tokio::)?test\]")
NODE_TEST_RE = re.compile(r"(?m)^\s*(?:it|test)\s*\(")
TS_EXPORT_RE = re.compile(
    r"(?m)^\s*export\s+(?:async\s+)?(?:function|const|class)\s+([A-Za-z_$][\w$]*)"
)
RUST_PRIVATE_FN_RE = re.compile(
    r"(?m)^[ \t]*(pub(?:\([^)]*\))?[ \t]+)?(?:async[ \t]+)?fn[ \t]+([A-Za-z_]\w*)"
)
IDENTIFIER_RE = re.compile(r"[A-Za-z_$][\w$]*")
BRANCH_RE = re.compile(r"\b(?:if|match|for|while|loop)\b|&&|\|\||\?")
PUNCTUATION_ONLY = {
    "{",
    "}",
    "};",
    ");",
    "],",
    "},",
    "else {",
    "} else {",
    "};",
    "}),",
    "))",
    "}",
}


@dataclass(frozen=True)
class SourceFile:
    rel: str
    path: Path
    text: str
    lines: list[str]
    is_test: bool


@dataclass(frozen=True)
class FunctionMetric:
    rel: str
    name: str
    line: int
    lines: int
    branches: int


def load_config() -> dict:
    with CONFIG_PATH.open("r", encoding="utf-8") as handle:
        config = json.load(handle)
    if config.get("schema_version") != 1:
        raise SystemExit(f"Unsupported baseline schema_version in {CONFIG_PATH}")
    return config


def is_test_path(rel: Path) -> bool:
    parts = {part.lower() for part in rel.parts}
    name = rel.name.lower()
    return (
        "tests" in parts
        or name in {"tests.rs", "test.rs"}
        or name.endswith("_tests.rs")
        or ".test." in name
        or ".spec." in name
    )


def read_source_files() -> list[SourceFile]:
    files: list[SourceFile] = []
    for root_name in SOURCE_ROOTS:
        root = ROOT / root_name
        if not root.exists():
            continue
        for path in sorted(root.rglob("*")):
            if not path.is_file() or path.suffix.lower() not in SOURCE_SUFFIXES:
                continue
            rel_path = path.relative_to(ROOT)
            if any(part in SKIP_DIRS for part in rel_path.parts):
                continue
            text = path.read_text(encoding="utf-8", errors="replace")
            files.append(
                SourceFile(
                    rel=rel_path.as_posix(),
                    path=path,
                    text=text,
                    lines=text.splitlines(),
                    is_test=is_test_path(rel_path),
                )
            )
    return files


def production_text(source: SourceFile) -> str:
    """Remove an inline #[cfg(test)] module from Rust production files."""
    if source.is_test or not source.rel.endswith(".rs"):
        return source.text
    match = INLINE_TEST_MODULE_RE.search(source.text)
    return source.text[: match.start()] if match else source.text


def scan_conflict_markers() -> list[str]:
    """Detect real conflict blocks without flagging Markdown setext underlines."""
    findings: list[str] = []
    for path in sorted(ROOT.rglob("*")):
        if not path.is_file() or path.suffix.lower() not in TEXT_SUFFIXES:
            continue
        rel_path = path.relative_to(ROOT)
        if any(part in SKIP_DIRS for part in rel_path.parts):
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        open_start: tuple[int, str] | None = None
        middle_lines: list[tuple[int, str]] = []
        for number, line in enumerate(text.splitlines(), 1):
            if CONFLICT_START_RE.match(line):
                if open_start is not None:
                    findings.append(
                        f"{rel_path.as_posix()}:{open_start[0]}: merge conflict marker"
                    )
                open_start = (number, line)
                middle_lines = []
            elif open_start is not None and CONFLICT_MIDDLE_RE.match(line):
                middle_lines.append((number, line))
            elif open_start is not None and CONFLICT_END_RE.match(line):
                findings.append(
                    f"{rel_path.as_posix()}:{open_start[0]}: merge conflict marker"
                )
                findings.extend(
                    f"{rel_path.as_posix()}:{item[0]}: merge conflict marker"
                    for item in middle_lines
                )
                findings.append(
                    f"{rel_path.as_posix()}:{number}: merge conflict marker"
                )
                open_start = None
                middle_lines = []
            elif open_start is None and CONFLICT_END_RE.match(line):
                findings.append(f"{rel_path.as_posix()}:{number}: merge conflict marker")
        if open_start is not None:
            findings.append(
                f"{rel_path.as_posix()}:{open_start[0]}: merge conflict marker"
            )
            findings.extend(
                f"{rel_path.as_posix()}:{item[0]}: merge conflict marker"
                for item in middle_lines
            )
    return findings


def count_pattern_by_file(
    sources: Iterable[SourceFile], pattern: re.Pattern[str], *, rust_only: bool
) -> dict[str, int]:
    counts: dict[str, int] = {}
    for source in sources:
        if source.is_test or (rust_only and not source.rel.endswith(".rs")):
            continue
        count = len(pattern.findall(production_text(source)))
        if count:
            counts[source.rel] = count
    return counts


def compare_baseline(
    label: str,
    actual: dict[str, int],
    baseline: dict[str, int],
    errors: list[str],
    warnings: list[str],
) -> None:
    for rel, count in sorted(actual.items()):
        allowed = int(baseline.get(rel, 0))
        if count > allowed:
            errors.append(
                f"{rel}: {label} increased to {count} (baseline {allowed}); "
                "remove the new occurrence or document a reviewed baseline change"
            )
    for rel, allowed in sorted(baseline.items()):
        if allowed and rel not in actual:
            warnings.append(f"{rel}: stale {label} baseline entry ({allowed} -> 0)")
        elif int(actual.get(rel, 0)) < int(allowed):
            warnings.append(
                f"{rel}: {label} ratcheted down ({allowed} -> {actual.get(rel, 0)}); "
                "lower the baseline after review"
            )


def normalize_lines(lines: list[str]) -> list[tuple[int, str]]:
    normalized: list[tuple[int, str]] = []
    for number, raw in enumerate(lines, 1):
        value = re.sub(r"\s+", " ", raw.strip())
        if not value or value in PUNCTUATION_ONLY:
            continue
        normalized.append((number, value))
    return normalized


def duplicate_analysis(
    sources: list[SourceFile], window: int
) -> tuple[int, float, list[tuple[int, str, str]], int]:
    buckets: dict[str, list[tuple[str, int, int]]] = collections.defaultdict(list)
    eligible_lines: dict[str, set[int]] = collections.defaultdict(set)
    for source in sources:
        if source.is_test:
            continue
        normalized = normalize_lines(source.lines)
        eligible_lines[source.rel] = {number for number, _ in normalized}
        for index in range(len(normalized) - window + 1):
            sequence = tuple(value for _, value in normalized[index : index + window])
            digest = hashlib.sha1("\n".join(sequence).encode("utf-8")).hexdigest()
            buckets[digest].append(
                (source.rel, normalized[index][0], normalized[index + window - 1][0])
            )

    duplicate_windows = 0
    covered_lines: set[tuple[str, int]] = set()
    pair_counts: collections.Counter[tuple[str, str]] = collections.Counter()
    for occurrences in buckets.values():
        distinct_files = sorted({item[0] for item in occurrences})
        if len(distinct_files) < 2:
            continue
        duplicate_windows += 1
        for rel, start, end in occurrences:
            for number in range(start, end + 1):
                covered_lines.add((rel, number))
        for left_index, left in enumerate(distinct_files):
            for right in distinct_files[left_index + 1 :]:
                pair_counts[(left, right)] += 1

    total_eligible = sum(len(lines) for lines in eligible_lines.values())
    coverage = (100.0 * len(covered_lines) / total_eligible) if total_eligible else 0.0
    top_pairs = [(count, left, right) for (left, right), count in pair_counts.most_common(10)]
    return duplicate_windows, coverage, top_pairs, len(covered_lines)


def clean_rust_for_complexity(text: str) -> str:
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    text = re.sub(r"//[^\n]*", "", text)
    text = re.sub(r'r#*"[\s\S]*?"#*', '""', text)
    text = re.sub(r'"(?:\\.|[^"\\])*"', '""', text)
    return text


def find_matching_brace(text: str, open_index: int) -> int | None:
    depth = 0
    index = open_index
    length = len(text)
    state = "code"
    raw_hashes = 0
    while index < length:
        char = text[index]
        nxt = text[index + 1] if index + 1 < length else ""
        if state == "code":
            if char == "/" and nxt == "/":
                state = "line_comment"
                index += 2
                continue
            if char == "/" and nxt == "*":
                state = "block_comment"
                index += 2
                continue
            if char == '"':
                state = "string"
                index += 1
                continue
            if char == "r":
                match = re.match(r'r(#*)"', text[index:])
                if match:
                    raw_hashes = len(match.group(1))
                    state = "raw_string"
                    index += match.end()
                    continue
            if char == "{":
                depth += 1
            elif char == "}":
                depth -= 1
                if depth == 0:
                    return index
        elif state == "line_comment":
            if char == "\n":
                state = "code"
        elif state == "block_comment":
            if char == "*" and nxt == "/":
                state = "code"
                index += 2
                continue
        elif state == "string":
            if char == "\\":
                index += 2
                continue
            if char == '"':
                state = "code"
        elif state == "raw_string":
            closing = '"' + ("#" * raw_hashes)
            if text.startswith(closing, index):
                state = "code"
                index += len(closing)
                continue
        index += 1
    return None


def rust_function_metrics(sources: list[SourceFile]) -> list[FunctionMetric]:
    metrics: list[FunctionMetric] = []
    for source in sources:
        if source.is_test or not source.rel.endswith(".rs"):
            continue
        text = production_text(source)
        for match in RUST_FN_RE.finditer(text):
            open_index = text.find("{", match.end())
            if open_index == -1:
                continue
            semicolon_index = text.find(";", match.end(), open_index)
            if semicolon_index != -1:
                continue
            close_index = find_matching_brace(text, open_index)
            if close_index is None:
                continue
            body = clean_rust_for_complexity(text[open_index : close_index + 1])
            line_count = text[match.start() : close_index + 1].count("\n") + 1
            line_number = text[: match.start()].count("\n") + 1
            metrics.append(
                FunctionMetric(
                    rel=source.rel,
                    name=match.group(1),
                    line=line_number,
                    lines=line_count,
                    branches=len(BRANCH_RE.findall(body)),
                )
            )
    return metrics


def test_inventory(sources: list[SourceFile]) -> tuple[int, int, int, int, int]:
    rust_tests = 0
    node_tests = 0
    dedicated_files = 0
    dedicated_lines = 0
    inline_rust_files = 0
    inline_cfg_re = re.compile(r"#\[cfg\([^\]]*test[^\]]*\)\]")
    for source in sources:
        if source.is_test:
            dedicated_files += 1
            dedicated_lines += len(source.lines)
        elif source.rel.endswith(".rs") and (
            RUST_TEST_RE.search(source.text) or inline_cfg_re.search(source.text)
        ):
            inline_rust_files += 1
        if source.rel.endswith(".rs"):
            rust_tests += len(RUST_TEST_RE.findall(source.text))
        elif source.rel.endswith((".mjs", ".js")):
            node_tests += len(NODE_TEST_RE.findall(source.text))
    return rust_tests, node_tests, dedicated_files, dedicated_lines, inline_rust_files


def unreferenced_symbols(sources: list[SourceFile]) -> tuple[list[str], list[str]]:
    token_counts: collections.Counter[str] = collections.Counter()
    for source in sources:
        token_counts.update(IDENTIFIER_RE.findall(source.text))

    rust_unused: list[str] = []
    ts_unused: list[str] = []
    for source in sources:
        if source.is_test:
            continue
        text = production_text(source)
        if source.rel.endswith(".rs"):
            for match in RUST_PRIVATE_FN_RE.finditer(text):
                if match.group(1):
                    continue
                name = match.group(2)
                if token_counts[name] <= 1:
                    line = text[: match.start()].count("\n") + 1
                    rust_unused.append(f"{source.rel}:{line} `{name}`")
        elif source.rel.endswith((".ts", ".tsx", ".mjs", ".js")):
            for match in TS_EXPORT_RE.finditer(text):
                name = match.group(1)
                if token_counts[name] <= 1:
                    line = text[: match.start()].count("\n") + 1
                    ts_unused.append(f"{source.rel}:{line} `{name}`")
    return rust_unused, ts_unused


def evaluate(
    config: dict, sources: list[SourceFile]
) -> tuple[list[str], list[str], dict]:
    errors: list[str] = []
    warnings: list[str] = []

    errors.extend(scan_conflict_markers())

    production = [source for source in sources if not source.is_test]
    soft_limit = int(config["source_file_soft_limit"])
    review_threshold = int(
        config.get("source_file_review_threshold", config.get("source_file_new_file_limit", 1200))
    )
    references = {
        key: int(value)
        for key, value in config.get(
            "file_line_references", config.get("file_budgets", {})
        ).items()
    }

    large_files: list[tuple[int, str, int | None]] = []
    for source in production:
        line_count = len(source.lines)
        reference = references.get(source.rel)
        if reference is not None:
            if line_count > reference:
                warnings.append(
                    f"{source.rel}: {line_count} lines is above advisory reference {reference} "
                    "(non-blocking); review whether a focused extraction is warranted"
                )
            large_files.append((line_count, source.rel, reference))
        elif line_count > review_threshold:
            warnings.append(
                f"{source.rel}: {line_count} lines is above advisory review threshold "
                f"{review_threshold} (non-blocking)"
            )
            large_files.append((line_count, source.rel, None))
        elif line_count > soft_limit:
            warnings.append(
                f"{source.rel}: {line_count} lines exceeds advisory soft limit {soft_limit}; "
                "consider a focused module split when touching this file"
            )
            large_files.append((line_count, source.rel, None))
    large_files.sort(reverse=True)

    ok_discards = count_pattern_by_file(production, OK_DISCARD_RE, rust_only=True)
    unsafe_blocks = count_pattern_by_file(production, UNSAFE_RE, rust_only=True)
    todo_markers = count_pattern_by_file(production, TODO_RE, rust_only=False)

    compare_baseline(
        "silent `.ok()?` discards",
        ok_discards,
        {k: int(v) for k, v in config.get("silent_discard_baselines", {}).items()},
        errors,
        warnings,
    )
    compare_baseline(
        "unsafe blocks",
        unsafe_blocks,
        {k: int(v) for k, v in config.get("unsafe_baselines", {}).items()},
        errors,
        warnings,
    )
    compare_baseline(
        "TODO/FIXME markers",
        todo_markers,
        {k: int(v) for k, v in config.get("todo_baselines", {}).items()},
        errors,
        warnings,
    )

    duplicate_windows, duplicate_coverage, top_pairs, duplicate_lines = duplicate_analysis(
        sources, int(config["duplicate_window_lines"])
    )
    functions = rust_function_metrics(sources)
    rust_tests, node_tests, test_files, test_lines, inline_rust_files = test_inventory(sources)
    rust_unused, ts_unused = unreferenced_symbols(sources)

    stats = {
        "production_files": len(production),
        "production_lines": sum(len(source.lines) for source in production),
        "test_files": test_files,
        "test_lines": test_lines,
        "inline_rust_files": inline_rust_files,
        "rust_tests": rust_tests,
        "node_tests": node_tests,
        "large_files": large_files,
        "ok_discards": ok_discards,
        "unsafe_blocks": unsafe_blocks,
        "todo_markers": todo_markers,
        "duplicate_windows": duplicate_windows,
        "duplicate_coverage": duplicate_coverage,
        "duplicate_lines": duplicate_lines,
        "top_pairs": top_pairs,
        "functions": functions,
        "rust_unused": rust_unused,
        "ts_unused": ts_unused,
    }
    return errors, warnings, stats


def project_version() -> str:
    package_path = ROOT / "apps" / "desktop" / "package.json"
    try:
        value = json.loads(package_path.read_text(encoding="utf-8")).get("version")
    except (OSError, ValueError):
        return "unknown"
    return value if isinstance(value, str) and value.strip() else "unknown"


def render_report(stats: dict, errors: list[str], warnings: list[str], config: dict) -> str:
    functions: list[FunctionMetric] = stats["functions"]
    top_complex = sorted(functions, key=lambda item: (item.branches, item.lines), reverse=True)[:12]
    top_long = sorted(functions, key=lambda item: item.lines, reverse=True)[:12]
    large_files = stats["large_files"]
    ok_total = sum(stats["ok_discards"].values())
    unsafe_total = sum(stats["unsafe_blocks"].values())
    todo_total = sum(stats["todo_markers"].values())
    total_tests = stats["rust_tests"] + stats["node_tests"]
    status = "通过" if not errors else "未通过"

    lines: list[str] = [
        f"# Xiya Browser 代码质量审计与门禁基线（v{project_version()}）",
        "",
        "> 本报告由 `python tools/quality/check_quality.py --report docs/code-quality-audit.md` 生成。",
        "> 指标用于治理趋势与防回退，不等同于完整的安全审计或运行时验证。",
        "",
        "## 1. 基线与门禁状态",
        "",
        f"- 静态门禁：**{status}**（{len(errors)} 个阻断项，{len(warnings)} 个提示项）",
        f"- 生产源码：**{stats['production_files']}** 个文件、**{stats['production_lines']:,}** 行",
        f"- 测试：**{total_tests}** 个测试用例（Rust {stats['rust_tests']}，Node {stats['node_tests']}），分布在 {stats['test_files']} 个独立测试文件（{stats['test_lines']:,} 行）和 {stats['inline_rust_files']} 个含内联测试的 Rust 源文件",
        f"- 大型文件：{len(large_files)} 个超过建议关注阈值 {config['source_file_soft_limit']} 行，其中 {sum(1 for _, _, reference in large_files if reference is not None)} 个登记参考行数；行数仅作治理提示，不阻断正常修复",
        f"- 跨文件重复：{stats['duplicate_windows']} 个 {config['duplicate_window_lines']} 行重复窗口，覆盖约 {stats['duplicate_coverage']:.1f}% 的规范化生产源码行",
        f"- 高风险模式：`.ok()?` 静默丢弃 {ok_total} 处，`unsafe` {unsafe_total} 处，TODO/FIXME/XXX/HACK {todo_total} 处",
        "",
        "## 2. 自动检查范围",
        "",
        "| 检查 | 位置 | 阻断条件 |",
        "|---|---|---|",
        "| 合并冲突标记 | 全仓库文本文件 | 出现成对冲突块标记；孤立 `=======` 的 Markdown 标题不误报 |",
        "| 大型文件趋势提示 | `tools/quality/baseline.json` | 超过参考行数时仅输出提示，不阻断合并 |",
        "| 静默丢弃防回退 | 生产 Rust 源码 | 任意文件 `.ok()?` 数量超过基线 |",
        "| `unsafe` 防扩散 | 生产 Rust 源码 | 任意文件 `unsafe` 数量超过基线 |",
        "| 未完成标记 | 生产源码 | 出现 TODO/FIXME/HACK/XXX |",
        "| 质量门禁自测 | `tools/quality/test_check_quality.py` | unittest 失败（由 CI 执行） |",
        "| Local API 客户端测试 | `tools/local-api/*.test.mjs` | Node 测试失败（由 CI 执行） |",
        "| 既有构建与测试 | `.github/workflows/ci.yml` | Rust / TypeScript / Vite 检查失败（由 CI 执行） |",
        "",
        "## 3. 大型文件清单",
        "",
        "| 行数 | 文件 | 参考行数 | 提示 |",
        "|---:|---|---:|---|",
    ]
    for line_count, rel, reference in large_files[:25]:
        if reference is None:
            state = "超软阈值（提示）"
            reference_text = "—"
        elif line_count > reference:
            state = "高于参考值（提示）"
            reference_text = str(reference)
        elif line_count == reference:
            state = "参考值"
            reference_text = str(reference)
        else:
            state = "参考值内"
            reference_text = str(reference)
        lines.append(f"| {line_count} | `{rel}` | {reference_text} | {state} |")

    lines.extend(
        [
            "",
            "## 4. 复杂度热点（Rust 分支代理指标）",
            "",
            "分支代理指标统计 `if`、`match`、`for`、`while`、`loop`、`&&`、`||` 与 `?`，用于排序人工审查优先级。",
            "",
            "| 分支代理 | 行数 | 函数 |",
            "|---:|---:|---|",
        ]
    )
    for item in top_complex:
        lines.append(f"| {item.branches} | {item.lines} | `{item.rel}:{item.line}` `{item.name}` |")

    lines.extend(
        [
            "",
            "| 行数 | 分支代理 | 函数 |",
            "|---:|---:|---|",
        ]
    )
    for item in top_long:
        lines.append(f"| {item.lines} | {item.branches} | `{item.rel}:{item.line}` `{item.name}` |")

    lines.extend(
        [
            "",
            "## 5. 重复代码热点",
            "",
            "下表统计两个文件之间共享的 8 行规范化窗口数量，用于定位优先抽公共模块的候选；协议端/客户端成对实现需先核对协议兼容性再抽取。",
            "",
            "| 重复窗口 | 文件 A | 文件 B |",
            "|---:|---|---|",
        ]
    )
    for count, left, right in stats["top_pairs"]:
        lines.append(f"| {count} | `{left}` | `{right}` |")

    lines.extend(
        [
            "",
            "## 6. 风险模式分布",
            "",
            "### `.ok()?` 静默丢弃（生产 Rust）",
            "",
        ]
    )
    if stats["ok_discards"]:
        for rel, count in sorted(stats["ok_discards"].items(), key=lambda item: (-item[1], item[0])):
            lines.append(f"- `{rel}`: {count}")
    else:
        lines.append("- 当前未发现")

    lines.extend(["", "### `unsafe`（生产 Rust）", ""])
    if stats["unsafe_blocks"]:
        for rel, count in sorted(stats["unsafe_blocks"].items(), key=lambda item: (-item[1], item[0])):
            lines.append(f"- `{rel}`: {count}")
    else:
        lines.append("- 当前未发现")

    lines.extend(
        [
            "",
            "## 7. 死代码与测试缺口线索",
            "",
            f"- 生产源码 TODO/FIXME/HACK/XXX：**{todo_total}** 处。",
            f"- 启发式单引用私有 Rust 函数：**{len(stats['rust_unused'])}** 个。",
            f"- 启发式单引用导出 TypeScript/JavaScript 符号：**{len(stats['ts_unused'])}** 个。",
            "- 该启发式会跳过 `#[cfg(test)]` 模块，但仍可能漏报宏生成或跨平台条件编译符号；最终以 CI 的 Rust 编译告警与人工复核为准。",
            "",
        ]
    )
    if stats["rust_unused"]:
        lines.extend(f"- Rust: `{item}`" for item in stats["rust_unused"][:20])
    if stats["ts_unused"]:
        lines.extend(f"- TS/JS: `{item}`" for item in stats["ts_unused"][:20])

    lines.extend(
        [
            "",
            "## 8. 优先整改清单",
            "",
            "1. **P0｜数据安全路径**：优先消除恢复、回滚、快照提交路径中的 `.ok()?` 静默丢弃，并补齐失败路径与断电式中断测试。",
            "2. **P0｜状态一致性**：业务判断使用结构化错误/枚举，禁止通过中文提示文案反推锁冲突或操作结果；用户提示必须来自真实执行结果。",
            "3. **P1｜拆分巨型文件**：先处理 `launcher.rs`、`lib.rs`、`TeamView.tsx`、`ProfileDrawer.tsx` 与 Team Server `relay.rs`/`hub.rs`/`api.rs`，每轮只搬一个职责并保持行为不变。",
            "4. **P1｜降低重复**：优先复核 `team_hub.rs` 与 `hub.rs` 的共享协议逻辑，以及 `ExtensionsView.tsx` 与 `ProxiesView.tsx` 的列表/状态 UI 重复。",
            "5. **P1｜复杂度热点**：对 `inspect_state_health`、`mcp_page_tools`、`rest`、`handle_client_connection`、`build_launch_args_with_geo` 按阶段拆分，并为每个阶段补表驱动测试。",
            "6. **P2｜持续门禁**：文件行数只作为治理提示，不因正常修复增加行数而阻断合并；`.ok()?`、`unsafe`、TODO 风险基线不得无故放宽，确需调整时须在 PR 说明原因、影响范围与回收计划。",
            "",
            "## 9. 门禁与基线维护",
            "",
            "```bash",
            "python tools/quality/check_quality.py",
            "python tools/quality/check_quality.py --report docs/code-quality-audit.md",
            "node --test tools/local-api/xiya-client.test.mjs tools/local-api/xiya-agent-sdk.test.mjs",
            "```",
            "",
            "CI 在 `.github/workflows/ci.yml` 的 `quality-gate` 任务中执行静态门禁和 Local API 测试；现有 Rust、TypeScript、Vite 与 Unix 打包检查继续由原工作流负责。",
            "",
        ]
    )

    if errors:
        lines.extend(["## 阻断项", ""])
        lines.extend(f"- {item}" for item in errors)
        lines.append("")
    if warnings:
        lines.extend(["## 提示项", ""])
        lines.extend(f"- {item}" for item in warnings)
        lines.append("")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--report",
        type=Path,
        help="Write a Markdown audit report to this path (relative paths resolve from repo root).",
    )
    parser.add_argument("--quiet", action="store_true", help="Only print failures and report path.")
    args = parser.parse_args(argv)

    config = load_config()
    sources = read_source_files()
    errors, warnings, stats = evaluate(config, sources)

    if args.report:
        report_path = args.report if args.report.is_absolute() else ROOT / args.report
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(render_report(stats, errors, warnings, config), encoding="utf-8", newline="\n")
        try:
            report_display = report_path.relative_to(ROOT).as_posix()
        except ValueError:
            report_display = str(report_path)
        print(f"quality report written: {report_display}")

    if not args.quiet:
        print(
            "quality gate: "
            f"{stats['production_files']} production files, "
            f"{stats['production_lines']} lines, "
            f"{stats['rust_tests'] + stats['node_tests']} tests, "
            f"{stats['duplicate_windows']} cross-file duplicate windows "
            f"({stats['duplicate_coverage']:.1f}% line coverage)"
        )
        for warning in warnings:
            print(f"WARN: {warning}")
    for error in errors:
        print(f"ERROR: {error}", file=sys.stderr)
    if errors:
        print(f"quality gate failed with {len(errors)} blocking issue(s)", file=sys.stderr)
        return 1
    print("quality gate passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
