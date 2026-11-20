"""Check that each skill can be installed without the rest of the repository."""
from pathlib import Path
import json
import re
import shutil
import tempfile
import unittest
import xml.etree.ElementTree as ET
from urllib.parse import unquote, urlsplit


SKILLS = Path(__file__).resolve().parents[2] / "packages/skills"
NAMES = {"start-team", "independent-review", "scoped-delegation", "submission-handoff", "team-coordination"}


class SkillInstallationTests(unittest.TestCase):
    def test_all_skills_have_matching_names_and_descriptions(self):
        self.assertEqual({path.parent.name for path in SKILLS.glob("*/SKILL.md")}, NAMES)
        for path in sorted(SKILLS.glob("*/SKILL.md")):
            with self.subTest(skill=path.parent.name):
                text = path.read_text(encoding="utf8")
                header = re.match(r"\A---\r?\n(.*?)\r?\n---\r?\n", text, re.S)
                self.assertIsNotNone(header)
                self.assertRegex(header[1], rf"(?m)^name: {re.escape(path.parent.name)}$")
                self.assertRegex(header[1], r"(?m)^description: \S.+$")
                self.assertTrue(text[header.end():].strip())

    def test_each_skill_resolves_its_references_when_installed_alone(self):
        for source in sorted(SKILLS.iterdir()):
            if not (source / "SKILL.md").is_file():
                continue
            with self.subTest(skill=source.name), tempfile.TemporaryDirectory(prefix="rallysmith-skill-") as temporary:
                installed = Path(temporary) / source.name
                shutil.copytree(source, installed)
                metadata = (installed / 'agents/openai.yaml').read_text(encoding='utf8')
                fields = {key: json.loads(value) for key, value in
                          re.findall(r'^  ([a-z_]+): (".*")$', metadata, re.M)}
                self.assertTrue(fields['display_name'])
                self.assertTrue(25 <= len(fields['short_description']) <= 64)
                for field in ('icon_small', 'icon_large'):
                    asset = (installed / fields[field]).resolve()
                    self.assertTrue(asset.is_relative_to(installed.resolve()))
                    svg = ET.fromstring(asset.read_bytes())
                    self.assertEqual(svg.tag, '{http://www.w3.org/2000/svg}svg')
                    box = [float(value) for value in svg.attrib['viewBox'].split()]
                    self.assertEqual(box[2], box[3])
                    self.assertGreaterEqual(box[2], 48)
                for document in installed.rglob("*.md"):
                    text = document.read_text(encoding="utf8")
                    for destination in re.findall(r"\[[^\]]+\]\(([^)]+)\)", text):
                        target = urlsplit(destination)
                        if target.scheme:
                            self.assertIn(target.scheme, {"https", "http"})
                            continue
                        path = (document.parent / unquote(target.path)).resolve() if target.path else document
                        self.assertTrue(path.is_relative_to(installed.resolve()), destination)
                        self.assertTrue(path.exists(), destination)
                        if target.fragment:
                            headings = re.findall(r"(?m)^#{1,6}\s+(.+?)\s*#*$", path.read_text(encoding="utf8"))
                            anchors = {re.sub(r"[^\w -]", "", heading.lower()).replace(" ", "-") for heading in headings}
                            self.assertIn(unquote(target.fragment), anchors, destination)
