"""Verify the dependency notices retained for future distribution."""
import csv
import hashlib
from pathlib import Path
import tomllib
import unittest
from zipfile import ZipFile


ROOT = Path(__file__).resolve().parents[2]


class DistributionNoticeTests(unittest.TestCase):
    def test_pinned_runtime_dependencies_have_notice_records(self):
        with (ROOT / "packaging/notices/preview-notice-inventory.tsv").open(encoding="utf8", newline="") as stream:
            recorded = {row["package"] for row in csv.DictReader(stream, delimiter="\t")}
        for directory in (ROOT / "apps/server", ROOT / "apps/desktop/src-tauri"):
            manifest = tomllib.loads((directory / "Cargo.toml").read_text(encoding="utf8"))
            locked = tomllib.loads((directory / "Cargo.lock").read_text(encoding="utf8"))["package"]
            for kind in ("dependencies", "build-dependencies"):
                for name, dependency in manifest.get(kind, {}).items():
                    version = dependency if isinstance(dependency, str) else dependency["version"]
                    self.assertTrue(version.startswith("="), name)
                    matches = [entry for entry in locked if entry["name"] == name
                               and entry["version"].split("+", 1)[0] == version.removeprefix("=")]
                    self.assertEqual(len(matches), 1, name)
                    self.assertIn(f"{name}-{matches[0]['version']}", recorded)
        self.assertTrue((ROOT / "packaging/notices/MCP-SDK-LICENSE").is_file())
        self.assertIn("windows_aarch64_msvc-0.52.6", recorded)

    def test_dependency_notice_archive_matches_recorded_inventory(self):
        packaging = ROOT / "packaging/notices"
        with (packaging / "preview-notice-inventory.tsv").open(encoding="utf-8", newline="") as inventory:
            expected = {
                f"{row['package']}/{row['upstream_filename']}": row["sha256"]
                for row in csv.DictReader(inventory, delimiter="\t")
                if row["upstream_filename"] != "MISSING"
            }
        self.assertTrue(expected, "Dependency notice inventory must not be empty")
        with ZipFile(packaging / "preview-dependency-notices.zip") as notices:
            self.assertCountEqual(notices.namelist(), expected.keys())
            for path, digest in expected.items():
                self.assertEqual(hashlib.sha256(notices.read(path)).hexdigest().upper(), digest, path)
