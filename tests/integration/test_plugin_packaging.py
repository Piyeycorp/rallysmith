"""Offline distribution contracts; no host installation or registry access.

Manifest and catalog forms follow the vendor references checked on 2026-11-16:
https://developers.openai.com/plugins/build/plugins (Codex compatibility format)
https://github.com/openai/plugins/blob/main/.agents/skills/plugin-creator/references/plugin-json-spec.md
https://code.claude.com/docs/en/plugins-reference
https://code.claude.com/docs/en/plugins/marketplace-reference

These tests check Rallysmith's shipped contract, not every vendor schema field.
Claude's full local parser can additionally validate the generated artifacts:
claude plugin validate OUTPUT/root/.claude-plugin/plugin.json --strict
claude plugin validate OUTPUT/distribution/.claude-plugin/marketplace.json --strict
"""
import json
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
HOSTS = ("codex", "claude")
SKILLS = {"start-team", "independent-review", "scoped-delegation",
          "submission-handoff", "team-coordination"}


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


class PluginPackagingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="rallysmith-plugin-")
        cls.addClassCleanup(cls.temporary.cleanup)
        output = str(Path(cls.temporary.name) / "output")
        script = (f"import {{prepareNpm}} from {json.dumps((ROOT / 'packaging/prepare-npm.mjs').as_uri())};"
                  f"await prepareNpm({{out:{json.dumps(output)},pack:false}});")
        subprocess.run(["node", "--input-type=module", "-e", script],
                       check=True, capture_output=True, text=True, timeout=60)
        cls.bundle = Path(output) / "root"
        cls.distribution = Path(output) / "distribution"

    def test_source_checkout_exposes_published_marketplaces_without_plugin_manifests(self):
        codex = read_json(ROOT / ".agents/plugins/marketplace.json")
        claude = read_json(ROOT / ".claude-plugin/marketplace.json")
        pin = codex["plugins"][0]["source"]["version"]
        self.assertRegex(pin, r"^\d+\.\d+\.\d+$")
        self.assertEqual(claude["version"], pin)
        self.assertEqual(claude["plugins"][0]["version"], pin)
        for catalog in (codex, claude):
            self.assertEqual(catalog["name"], "rallysmith")
            self.assertEqual(len(catalog["plugins"]), 1)
            entry = catalog["plugins"][0]
            self.assertEqual(entry["name"], "rallysmith")
            self.assertEqual(entry["source"], {"source": "npm", "package": "@piyeycorp/rallysmith-marketplace-win32-x64",
                                               "version": pin, "registry": "https://registry.npmjs.org"})
        for relative in ('.codex-plugin/plugin.json', '.codex-plugin/mcp.json',
                         '.claude-plugin/plugin.json', '.claude-plugin/mcp.json'):
            with self.subTest(path=relative):
                self.assertFalse((ROOT / relative).exists(), relative)

    def plugin(self, host):
        return read_json(self.bundle / f".{host}-plugin/plugin.json")

    def resolve_component(self, root, relative):
        self.assertIsInstance(relative, str)
        self.assertTrue(relative.startswith("./"), relative)
        self.assertNotIn("..", Path(relative).parts)
        destination = (root / relative).resolve()
        self.assertTrue(destination.is_relative_to(root.resolve()))
        self.assertTrue(destination.exists(), relative)
        return destination

    def test_all_release_versions_and_npm_launcher_pins_match(self):
        package = read_json(ROOT / "packages/npm-launcher/package.json")
        version = package["version"]
        self.assertEqual(package["name"], "rallysmith")
        for manifest in ("apps/server/Cargo.toml", "apps/desktop/src-tauri/Cargo.toml"):
            with self.subTest(manifest=manifest):
                cargo = tomllib.loads((ROOT / manifest).read_text(encoding="utf8"))
                self.assertEqual(cargo["package"]["version"], version)
        for host in HOSTS:
            with self.subTest(host=host):
                plugin = self.plugin(host)
                self.assertEqual(plugin["version"], version)
                mcp = read_json(self.resolve_component(self.bundle, plugin["mcpServers"]))
                self.assertEqual(mcp["mcpServers"]["rallysmith"]["args"],
                                 ["-y", f"rallysmith@{version}", "claude-code" if host == "claude" else host])
        catalog = read_json(self.distribution / ".claude-plugin/marketplace.json")
        self.assertEqual(catalog["version"], version)
        self.assertEqual(catalog["plugins"][0]["version"], version)

    def test_manifests_use_documented_metadata_and_explicit_host_mcp_paths(self):
        common_fields = {"name", "version", "description", "author", "homepage",
                         "repository", "license", "keywords", "skills", "mcpServers"}
        for host in HOSTS:
            with self.subTest(host=host):
                plugin = self.plugin(host)
                expected_fields = common_fields | ({"interface"} if host == "codex" else {"icon"})
                self.assertEqual(set(plugin), expected_fields)
                self.assertEqual(plugin["name"], "rallysmith")
                self.assertEqual(plugin["repository"], "https://github.com/Piyeycorp/rallysmith")
                self.assertEqual(plugin["license"], "Apache-2.0")
                self.assertEqual(plugin["author"]["name"], "Piyeycorp")
                self.assertEqual(plugin["mcpServers"], f"./.{host}-plugin/mcp.json")
                self.assertTrue(plugin["description"].strip())
                self.assertTrue(all(isinstance(word, str) for word in plugin["keywords"]))
        # Both vendors merge default discovery with explicit MCP declarations.
        # A common default could launch the wrong provider or a second server.
        for automatic in (".mcp.json", "mcp.json", "plugin.json"):
            with self.subTest(default=automatic):
                self.assertFalse((self.bundle / automatic).exists())
                self.assertFalse((ROOT / automatic).exists())

    def test_host_mcp_servers_have_isolated_providers_and_account_defaults(self):
        for host in HOSTS:
            with self.subTest(host=host):
                mcp = read_json(self.bundle / f".{host}-plugin/mcp.json")
                self.assertEqual(set(mcp), {"mcpServers"})
                self.assertEqual(set(mcp["mcpServers"]), {"rallysmith"})
                server = mcp["mcpServers"]["rallysmith"]
                self.assertEqual(server["command"], "npx")
                self.assertEqual(server["args"][-1], "claude-code" if host == "claude" else host)
                self.assertEqual(set(server), {"command", "args"})

    def test_both_marketplaces_fetch_the_same_exact_published_plugin(self):
        version = read_json(ROOT / "packages/npm-launcher/package.json")["version"]
        codex = read_json(self.distribution / ".agents/plugins/marketplace.json")
        claude = read_json(self.distribution / ".claude-plugin/marketplace.json")
        for host, catalog in (("codex", codex), ("claude", claude)):
            with self.subTest(host=host):
                self.assertEqual(catalog["name"], "rallysmith")
                self.assertEqual(len(catalog["plugins"]), 1)
                entry = catalog["plugins"][0]
                self.assertEqual(entry["name"], self.plugin(host)["name"])
                source = entry["source"]
                self.assertEqual(source, {"source": "npm", "package": "@piyeycorp/rallysmith-marketplace-win32-x64",
                                          "version": version, "registry": "https://registry.npmjs.org"})
                if host == "codex":
                    self.assertEqual(entry["policy"],
                                     {"installation": "AVAILABLE", "authentication": "ON_USE"})
                    self.assertEqual(entry["category"], "Developer Tools")
                else:
                    self.assertEqual(catalog["owner"]["name"], "Piyeycorp")
                self.assertFalse((self.distribution / f".{host}-plugin/plugin.json").exists())
                self.assertFalse((self.bundle / (".agents/plugins/marketplace.json" if host == "codex"
                                               else ".claude-plugin/marketplace.json")).exists())

    def test_plugin_bundle_resolves_shared_skills_without_repository_helpers(self):
        bundle = self.bundle
        for host in HOSTS:
            plugin = read_json(bundle / f".{host}-plugin/plugin.json")
            self.assertEqual(plugin["skills"], "./skills/")
            skill_root = self.resolve_component(bundle, plugin["skills"])
            self.assertEqual({path.parent.name for path in skill_root.glob("*/SKILL.md")}, SKILLS)
            self.assertTrue(self.resolve_component(bundle, plugin["mcpServers"]).is_file())
            self.assertFalse(any((bundle / f".{host}-plugin").rglob("SKILL.md")))
        self.assertEqual({path.relative_to(bundle / "skills").as_posix()
                          for path in (bundle / "skills").glob("*/references/*.md")},
                         {"start-team/references/cli-workflow.md",
                          "start-team/references/board-and-messaging.md"})


if __name__ == "__main__":
    unittest.main()

