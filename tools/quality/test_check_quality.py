from __future__ import annotations

import contextlib
import copy
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import check_quality


class QualityGateTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory()
        self.root = Path(self.temp_dir.name)
        self.addCleanup(self.temp_dir.cleanup)

        self.root_patch = mock.patch.object(check_quality, "ROOT", self.root)
        self.config_path = self.root / "tools" / "quality" / "baseline.json"
        self.config_path.parent.mkdir(parents=True, exist_ok=True)
        self.config_patch = mock.patch.object(check_quality, "CONFIG_PATH", self.config_path)
        self.root_patch.start()
        self.config_patch.start()
        self.addCleanup(self.config_patch.stop)
        self.addCleanup(self.root_patch.stop)

        self.config = {
            "schema_version": 1,
            "source_file_soft_limit": 5,
            "source_file_review_threshold": 10,
            "duplicate_window_lines": 8,
            "file_line_references": {},
            "silent_discard_baselines": {},
            "unsafe_baselines": {},
            "todo_baselines": {},
        }

    def write_file(self, rel: str, text: str) -> Path:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8", newline="\n")
        return path

    def write_config(self, config: dict | None = None) -> None:
        import json

        payload = config if config is not None else self.config
        self.config_path.write_text(
            json.dumps(payload, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
            newline="\n",
        )

    def make_source(self, rel: str, text: str, *, is_test: bool = False) -> check_quality.SourceFile:
        return check_quality.SourceFile(
            rel=rel,
            path=self.root / rel,
            text=text,
            lines=text.splitlines(),
            is_test=is_test or check_quality.is_test_path(Path(rel)),
        )

    def test_clean_fixture_passes(self) -> None:
        source = self.make_source(
            "apps/desktop/src/main.rs",
            'fn main() {\n    println!("ok");\n}\n',
        )
        errors, warnings, stats = check_quality.evaluate(self.config, [source])
        self.assertEqual(errors, [])
        self.assertEqual(warnings, [])
        self.assertEqual(stats["production_files"], 1)
        self.assertEqual(stats["production_lines"], 3)

    def test_conflict_blocks_are_blocking_but_markdown_setext_is_not(self) -> None:
        self.write_file("docs/notes.md", "Heading\n=======\nbody\n")
        self.assertEqual(check_quality.scan_conflict_markers(), [])

        conflict = "\n".join(
            [
                "fn main() {",
                "<<<<<<< HEAD",
                "    let value = 1;",
                "=======",
                "    let value = 2;",
                ">>>>>>> branch",
                "}",
                "",
            ]
        )
        self.write_file("apps/desktop/src/conflict.rs", conflict)
        findings = check_quality.scan_conflict_markers()
        self.assertEqual(len(findings), 3)
        self.assertTrue(all("apps/desktop/src/conflict.rs" in item for item in findings))
        errors, _, _ = check_quality.evaluate(self.config, [])
        self.assertEqual(len(errors), 3)

    def test_ok_discard_baseline_blocks_regression_and_ignores_inline_tests(self) -> None:
        rel = "apps/desktop/src/worker.rs"
        source = self.make_source(
            rel,
            "fn load() -> Option<i32> {\n    read().ok()?\n}\n",
        )
        errors, _, _ = check_quality.evaluate(self.config, [source])
        self.assertTrue(any("silent `.ok()?` discards increased" in item for item in errors))

        allowed = copy.deepcopy(self.config)
        allowed["silent_discard_baselines"] = {rel: 1}
        errors, warnings, _ = check_quality.evaluate(allowed, [source])
        self.assertEqual(errors, [])
        self.assertEqual(warnings, [])

        inline_test_source = self.make_source(
            rel,
            "\n".join(
                [
                    "fn load() -> Option<i32> {",
                    "    None",
                    "}",
                    "",
                    "#[cfg(all(test, windows))]",
                    "mod os_key_tests {",
                    "    #[test]",
                    "    fn test_only() -> Option<i32> {",
                    "        read().ok()?",
                    "    }",
                    "}",
                    "",
                ]
            ),
        )
        errors, _, _ = check_quality.evaluate(self.config, [inline_test_source])
        self.assertEqual(errors, [])

    def test_unsafe_and_todo_baselines_are_blocking(self) -> None:
        rel = "apps/desktop/src/risk.rs"
        source = self.make_source(
            rel,
            "fn run() {\n    unsafe { work(); }\n    // TODO: remove temporary path\n}\n",
        )
        errors, _, _ = check_quality.evaluate(self.config, [source])
        self.assertTrue(any("unsafe blocks increased" in item for item in errors))
        self.assertTrue(any("TODO/FIXME markers increased" in item for item in errors))

        allowed = copy.deepcopy(self.config)
        allowed["unsafe_baselines"] = {rel: 1}
        allowed["todo_baselines"] = {rel: 1}
        errors, _, _ = check_quality.evaluate(allowed, [source])
        self.assertEqual(errors, [])

    def test_file_size_metrics_are_advisory_not_blocking(self) -> None:
        rel = "apps/desktop/src/large.rs"
        text = "\n".join(f"let value_{index} = {index};" for index in range(12)) + "\n"
        source = self.make_source(rel, text)

        config = copy.deepcopy(self.config)
        config["file_line_references"] = {rel: 10}
        errors, warnings, stats = check_quality.evaluate(config, [source])
        self.assertEqual(errors, [])
        self.assertTrue(any("advisory reference 10" in item for item in warnings))
        self.assertEqual(stats["large_files"][0][0], 12)

        unlisted = copy.deepcopy(self.config)
        errors, warnings, _ = check_quality.evaluate(
            unlisted,
            [self.make_source("apps/desktop/src/unlisted.rs", text)],
        )
        self.assertEqual(errors, [])
        self.assertTrue(any("advisory review threshold 10" in item for item in warnings))

        small_overflow = self.make_source(
            "apps/desktop/src/six_lines.rs",
            "\n".join(f"let item_{index} = {index};" for index in range(6)) + "\n",
        )
        errors, warnings, _ = check_quality.evaluate(self.config, [small_overflow])
        self.assertEqual(errors, [])
        self.assertTrue(any("exceeds advisory soft limit 5" in item for item in warnings))

    def test_duplicate_and_complexity_metrics_are_reported(self) -> None:
        shared_body = [
            "let a = x + 1;",
            "let b = a + 2;",
            "let c = b + 3;",
            "let d = c + 4;",
            "let e = d + 5;",
            "let f = e + 6;",
            "let g = f + 7;",
            "let h = g + 8;",
        ]
        first_text = "\n".join(
            ["fn first(x: i32) -> i32 {", *shared_body, "if h > 10 { h } else { 0 }", "}", ""]
        )
        second_text = "\n".join(
            ["fn second(x: i32) -> i32 {", *shared_body, "h", "}", ""]
        )
        sources = [
            self.make_source("apps/desktop/src/first.rs", first_text),
            self.make_source("apps/desktop/src/second.rs", second_text),
        ]
        _, _, stats = check_quality.evaluate(self.config, sources)
        self.assertGreaterEqual(stats["duplicate_windows"], 1)
        self.assertGreater(stats["duplicate_coverage"], 0.0)
        first_metric = next(item for item in stats["functions"] if item.name == "first")
        self.assertGreaterEqual(first_metric.branches, 1)
        self.assertGreaterEqual(first_metric.lines, 10)

    def test_unreferenced_symbol_heuristic(self) -> None:
        sources = [
            self.make_source("apps/desktop/src/orphan.rs", "fn orphan_helper() {}\n"),
            self.make_source("apps/desktop/src/orphan.ts", "export function orphanExport() {}\n"),
        ]
        rust_unused, ts_unused = check_quality.unreferenced_symbols(sources)
        self.assertTrue(any("orphan_helper" in item for item in rust_unused))
        self.assertTrue(any("orphanExport" in item for item in ts_unused))

    def test_baseline_ratchet_warnings(self) -> None:
        errors: list[str] = []
        warnings: list[str] = []
        check_quality.compare_baseline(
            "sample",
            {"a.rs": 1},
            {"a.rs": 2},
            errors,
            warnings,
        )
        self.assertEqual(errors, [])
        self.assertTrue(any("ratcheted down" in item for item in warnings))

        errors.clear()
        warnings.clear()
        check_quality.compare_baseline("sample", {}, {"a.rs": 2}, errors, warnings)
        self.assertTrue(any("stale sample baseline entry" in item for item in warnings))

    def test_main_writes_report_and_returns_failure_on_blocking_issue(self) -> None:
        self.write_config()
        self.write_file("apps/desktop/src/main.rs", "fn main() {}\n")

        stdout = io.StringIO()
        stderr = io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            exit_code = check_quality.main(["--report", "docs/audit.md", "--quiet"])
        self.assertEqual(exit_code, 0)
        report = (self.root / "docs" / "audit.md").read_text(encoding="utf-8")
        self.assertIn("# Xiya Browser 代码质量审计", report)
        self.assertIn("大型文件趋势提示", report)
        self.assertNotIn("## 阻断项", report)

        self.write_file(
            "apps/desktop/src/broken.rs",
            "fn load() -> Option<i32> { read().ok()? }\n",
        )
        stdout = io.StringIO()
        stderr = io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            exit_code = check_quality.main(["--report", "docs/audit.md", "--quiet"])
        self.assertEqual(exit_code, 1)
        self.assertIn("quality gate failed", stderr.getvalue())
        report = (self.root / "docs" / "audit.md").read_text(encoding="utf-8")
        self.assertIn("## 阻断项", report)
        self.assertIn("silent `.ok()?` discards increased", report)


if __name__ == "__main__":
    unittest.main()
