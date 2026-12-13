#!/usr/bin/env python3
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("space_report", ROOT / "modules/system/space/space-report.py")
space = importlib.util.module_from_spec(spec)
spec.loader.exec_module(space)

A, B, SHARED, SYSTEM = (f"/nix/store/{name}" for name in ("a-app", "b-app", "shared", "system"))
GRAPH = {
    A: {"narSize": 100, "references": [SHARED, A]},  # self-reference
    B: {"narSize": 200, "references": [SHARED]},
    SHARED: {"narSize": 1000, "references": []},
    SYSTEM: {"narSize": 50, "references": [A, B]},
}
MANIFEST = {
    "system": [{"name": "alpha", "path": A}, {"name": "beta", "path": B}],
    "home": [{"name": "beta", "path": B}],
}


class ReportTests(unittest.TestCase):
    def test_closure_handles_shared_and_self_references(self):
        self.assertEqual(space.total(space.closure(A, GRAPH), GRAPH), 1100)
        self.assertEqual(space.total(space.closure(SYSTEM, GRAPH), GRAPH), 1350)
        with self.assertRaises(ValueError):
            space.closure("/missing", GRAPH)

    def test_path_info_both_json_formats_and_offline(self):
        for payload in (GRAPH, [{"path": path, **info} for path, info in GRAPH.items()]):
            with patch.object(space.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, json.dumps(payload))) as run:
                actual = space.path_info([A])
                self.assertEqual(set(actual), set(GRAPH))
                self.assertEqual(actual[A]["references"], GRAPH[A]["references"])
                self.assertEqual(run.call_args.args[0], ["nix", "--offline", "path-info", "--json", "--recursive", A])

    def test_report_deduplicates_sorts_limits_and_never_modifies_manifest(self):
        with tempfile.TemporaryDirectory() as directory:
            manifest = Path(directory) / "manifest.json"
            manifest.write_text(json.dumps(MANIFEST))
            before = manifest.read_bytes()
            output = io.StringIO()
            with patch.object(space, "path_info", return_value=GRAPH), patch.object(space, "flatpaks"), contextlib.redirect_stdout(output):
                space.report(manifest, SYSTEM, 1, False)
            text = output.getvalue()
            self.assertIn("1.3 КиБ уникальных путей Nix", text)
            self.assertIn("Обе группы вместе (без двойного счёта путей): 1.3 КиБ", text)
            self.assertIn("beta", text)
            self.assertNotIn("alpha", text)  # limited to the largest
            self.assertIn("ещё 1", text)
            self.assertNotIn("\x1b", text)
            self.assertEqual(before, manifest.read_bytes())

    def test_flatpak_sizes_sort_color_and_unparseable(self):
        listing = "small\tsystem\t20 MB\nbig\tuser\t2.5 GB\nunknown\tuser\t—\n"
        result = subprocess.CompletedProcess([], 0, listing, "")
        output = io.StringIO()
        with patch.object(space.shutil, "which", return_value="/usr/bin/flatpak"), patch.object(space.subprocess, "run", return_value=result), contextlib.redirect_stdout(output):
            space.flatpaks(None, True)
        text = output.getvalue()
        self.assertLess(text.index("big"), text.index("small"))
        self.assertLess(text.index("small"), text.index("unknown"))
        self.assertIn("\x1b[38;5;196m2.5 GB", text)
        self.assertEqual(space.parse_flatpak_size("1.5 GiB"), int(1.5 * 1024**3))
        self.assertIsNone(space.parse_flatpak_size("—"))

    def test_main_error_handling_and_no_color(self):
        with patch.object(space, "report", side_effect=ValueError("неполный граф")), patch.object(sys_module(), "argv", ["space-report"]), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(space.main(), 1)
        with patch.object(space, "report") as report, patch.object(sys_module(), "argv", ["space-report", "--all"]), patch.dict(os.environ, {"NO_COLOR": "1"}):
            self.assertEqual(space.main(), 0)
            self.assertEqual(report.call_args.args[2:], (None, False))


def sys_module():
    import sys
    return sys


if __name__ == "__main__":
    unittest.main()
