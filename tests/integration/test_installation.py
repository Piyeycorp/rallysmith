"""Native setup fixtures only: never use the real host home/configuration."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from contextlib import contextmanager
from decimal import Decimal

from test_shared_mailer import EXE


@contextmanager
def fixture_windows_ace(path, rights):
    """Grant a fake SID rights to one fixture object, then restore its descriptor."""
    import ctypes as C
    from ctypes import wintypes as W
    from windows_acl import P, adv, bind, checked, convert, descriptor, free, get_dacl, set_sd
    to_text = bind(adv, "ConvertSecurityDescriptorToStringSecurityDescriptorW", [P, W.DWORD, W.DWORD, C.POINTER(P), P])
    with descriptor(path) as original:
        raw, temporary = P(), P()
        checked(to_text(original, 1, 4, C.byref(raw), None))
        try:
            sddl = C.wstring_at(raw) + f"(A;;0x{rights:x};;;S-1-5-21-111111111-222222222-333333333-9876)"
            checked(convert(sddl, 1, C.byref(temporary), None))

            def apply(sd):
                present, defaulted, dacl = W.BOOL(), W.BOOL(), P()
                checked(get_dacl(sd, C.byref(present), C.byref(dacl), C.byref(defaulted)))
                code = set_sd(str(path), 1, 4 | 0x80000000, None, None, dacl, None)
                if code:
                    raise C.WinError(code)

            try:
                apply(temporary)
                yield
            finally:
                apply(original)
        finally:
            free(raw)
            if temporary:
                free(temporary)


@unittest.skipUnless(EXE.is_file(), "requires the native executable")
class InstallationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="rallysmith-native-setup-")
        self.addCleanup(self.temp.cleanup)
        self.home = Path(self.temp.name).resolve()
        self.codex = self.home / ".codex/config.toml"
        self.claude = self.home / ".claude.json"
        # Deliberately hostile global overrides must not escape --home.
        self.env = {**os.environ, "RALLYSMITH_DATA_DIR": str(self.home / "ignored-global-data"),
                    "CODEX_HOME": str(self.home / "ignored-global-codex"),
                    "CLAUDE_CONFIG_DIR": str(self.home / "ignored-global-claude")}

    def command(self, command, *options, ok=True):
        result = subprocess.run([str(EXE), command, "--home", str(self.home), *map(str, options)],
                                capture_output=True, text=True, encoding="utf8", env=self.env, timeout=30)
        if ok:
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        return result.stderr

    @staticmethod
    def write(path, value):
        path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        path.write_text(value, encoding="utf8")
        if os.name == "posix":
            path.chmod(0o600)

    def initialize(self, data):
        config = {"project_name": "Synthetic setup preservation", "participant_names": ["Alice", "Bob"], "grants": []}
        result = subprocess.run([str(EXE), "init-local"], input=json.dumps(config), capture_output=True,
                                text=True, encoding="utf8", timeout=30,
                                env={**self.env, "RALLYSMITH_DATA_DIR": str(data)})
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def desktop(self):
        if sys.platform == "win32":
            return self.home / "AppData/Roaming/Claude/claude_desktop_config.json"
        if sys.platform == "darwin":
            return self.home / "Library/Application Support/Claude/claude_desktop_config.json"
        self.skipTest("Claude Desktop requires Windows/macOS")

    @unittest.skipUnless(os.getenv("RALLYSMITH_TEST_CODEX_PLUGIN") == "1", "requires a supported Codex CLI")
    def test_codex_plugin_fresh_install_and_upgrade(self):
        codex = shutil.which("codex")
        self.assertIsNotNone(codex)
        environment = {**self.env, "CODEX_HOME": str(self.codex.parent)}
        plugin_id = "rallysmith@rallysmith"
        original = '# owner comment\nmodel = "other"\n\n[mcp_servers.other]\ncommand = "elsewhere"\n'
        self.write(self.codex, original)

        for migrate in (False, True):
            with self.subTest(migrate=migrate):
                if migrate:
                    self.command("setup", "--hosts", "codex")
                    self.assertIn("rallysmith", tomllib.loads(self.codex.read_text())["mcp_servers"])
                result = self.command("setup", "--hosts", "codex", "--codex-plugin")
                self.assertEqual(result["codexPlugin"], plugin_id)
                configuration = tomllib.loads(self.codex.read_text())
                self.assertNotIn("rallysmith", configuration["mcp_servers"])
                self.assertEqual(configuration["mcp_servers"]["other"]["command"], "elsewhere")
                self.assertEqual(self.command("setup-status")["codexPlugin"], plugin_id)
                listed = subprocess.run(
                    [codex, "plugin", "list", "--marketplace", "rallysmith", "--json"],
                    cwd=self.home, env=environment, capture_output=True, text=True, encoding="utf8", timeout=30,
                )
                self.assertEqual(listed.returncode, 0, listed.stderr)
                installs = json.loads(listed.stdout)["installed"]
                self.assertEqual([(item["pluginId"], item["enabled"]) for item in installs], [(plugin_id, True)])
                plugin = self.codex.parent / "plugins/cache/rallysmith/rallysmith" / result["version"]
                manifest = json.loads((plugin / ".codex-plugin/plugin.json").read_text(encoding="utf8"))
                self.assertEqual(manifest["interface"]["displayName"], "Rallysmith")
                self.assertTrue((plugin / manifest["interface"]["logo"]).is_file())
                self.assertEqual(len(list((plugin / "skills").glob("*/SKILL.md"))), 5)
                mcp = json.loads((plugin / manifest["mcpServers"]).read_text(encoding="utf8"))["mcpServers"]["rallysmith"]
                self.assertEqual(Path(mcp["command"]).resolve(), EXE)
                self.assertEqual(mcp["env"]["RALLYSMITH_DATA_DIR"], result["dataDir"])
                self.assertFalse((self.codex.parent / "skills/rallysmith-start-team/SKILL.md").exists())
                self.assertEqual(self.command("setup")["codexPlugin"], plugin_id)
                self.assertTrue(self.command("uninstall")["removed"])
                self.assertEqual(self.codex.read_text(encoding="utf8"), original)
                self.assertFalse((self.codex.parent / "rallysmith-marketplace").exists())
                self.assertFalse(plugin.exists())

    @unittest.skipUnless(os.getenv("RALLYSMITH_TEST_CODEX_PLUGIN") == "1", "requires a supported Codex CLI")
    def test_codex_setup_migrates_owned_npm_marketplace(self):
        old_id = "rallysmith@rallysmith-npm"
        new_id = "rallysmith@rallysmith"
        codex = shutil.which("codex")
        self.assertIsNotNone(codex)
        codex_home = self.codex.parent
        env = {**self.env, "CODEX_HOME": str(codex_home)}

        def plugin_command(*args):
            result = subprocess.run([codex, "plugin", *args, "--json"], cwd=self.home,
                                    env=env, capture_output=True, text=True, encoding="utf8", timeout=30)
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)

        original = '# owner comment\nmodel = "other"\n'
        self.write(self.codex, original)
        setup = self.command("setup", "--hosts", "codex", "--codex-plugin")
        data = Path(setup["dataDir"])
        self.initialize(data)
        database = data / "rallysmith.sqlite"
        before = database.read_bytes()

        # Recreate the previous release's owned registration in the isolated account.
        def legacy_config(value):
            return (value.replace("[marketplaces.rallysmith]", "[marketplaces.rallysmith-npm]")
                    .replace("rallysmith =", "rallysmith-npm =")
                    .replace("rallysmith.source", "rallysmith-npm.source")
                    .replace(new_id, old_id))

        legacy = legacy_config(self.codex.read_text(encoding="utf8"))
        plugin_command("remove", new_id)
        self.write(self.codex, legacy)
        catalog = codex_home / "rallysmith-marketplace/.agents/plugins/marketplace.json"
        legacy_catalog = json.loads(catalog.read_text(encoding="utf8"))
        legacy_catalog["name"] = "rallysmith-npm"
        self.write(catalog, json.dumps(legacy_catalog))
        receipt_path = Path(setup["receiptPath"])
        receipt = json.loads(receipt_path.read_text(encoding="utf8"))
        config = receipt["configs"][0]
        config["format"] = "codexplugin"
        config["installed"] = legacy_config(config["installed"])
        config["written"] = list(self.codex.read_bytes())
        for entry in receipt["files"]:
            if Path(entry["path"]) == catalog:
                entry["sha256"] = hashlib.sha256(catalog.read_bytes()).hexdigest()
        self.write(receipt_path, json.dumps(receipt))
        plugin_command("add", old_id)
        old_cache = codex_home / "plugins/cache/rallysmith-npm/rallysmith" / setup["version"]
        self.assertTrue(old_cache.is_dir())
        self.assertEqual(self.command("setup-status")["codexPlugin"], old_id)

        collision = '\n[marketplaces.rallysmith]\nsource_type = "git"\nsource = "other"\n'
        previous = self.codex.read_text(encoding="utf8")
        self.write(self.codex, previous + collision)
        self.assertIn("already exists", self.command("setup", ok=False))
        self.assertEqual(self.codex.read_text(encoding="utf8"), previous + collision)

        unrelated = '\n[mcp_servers.other]\ncommand = "elsewhere"\n'
        self.write(self.codex, previous + unrelated)
        self.assertEqual(self.command("setup")["codexPlugin"], new_id)
        self.assertEqual(self.command("setup-status")["codexPlugin"], new_id)
        state = tomllib.loads(self.codex.read_text(encoding="utf8"))
        self.assertEqual(set(state["marketplaces"]), {"rallysmith"})
        self.assertEqual(set(state["plugins"]), {new_id})
        self.assertFalse(old_cache.exists())
        self.assertTrue(self.command("uninstall")["removed"])
        self.assertEqual(self.codex.read_text(encoding="utf8"), original + unrelated)
        self.assertEqual(database.read_bytes(), before)

    def test_roundtrip_preserves_config_comments_skills_and_existing_database(self):
        original = '# owner comment\nmodel = "other"\n\n[mcp_servers.other]\ncommand = "elsewhere"\n'
        original_json = {"theme": "dark", "note": "Rallysmith owner note", "mcpServers": {"other": {"command": "elsewhere"}}}
        self.write(self.codex, original)
        self.write(self.claude, json.dumps(original_json))
        custom_data = self.home / "selected-data"
        self.initialize(custom_data)
        database = custom_data / "rallysmith.sqlite"
        before = database.read_bytes()
        result = self.command("setup", "--data-dir", custom_data)
        self.assertTrue(self.command("setup-status")["installed"])
        self.assertEqual(Path(result["dataDir"]), custom_data)
        for provider, config in [("codex", tomllib.loads(self.codex.read_text())["mcp_servers"]), ("claude-code", json.loads(self.claude.read_text())["mcpServers"])]:
            entry = config["rallysmith"]
            self.assertTrue(Path(entry["command"]).is_absolute())
            self.assertEqual(Path(entry["command"]).resolve(), EXE)
            self.assertEqual(entry["args"], [provider])
            self.assertEqual(entry["env"], {"RALLYSMITH_DATA_DIR": str(custom_data)})
            self.assertNotIn("cwd", entry)
        for root in map(Path, result["skillRoots"]):
            for name in ["start-team", "scoped-delegation", "team-coordination", "independent-review", "submission-handoff"]:
                self.assertIn(f"name: rallysmith-{name}", (root / f"rallysmith-{name}/SKILL.md").read_text(encoding="utf8"))
                for relative in ('agents/openai.yaml', 'assets/icon.svg'):
                    installed_asset = root / f'rallysmith-{name}' / relative
                    source_asset = Path(__file__).resolve().parents[2] / 'packages/skills' / name / relative
                    self.assertEqual(installed_asset.read_bytes(), source_asset.read_bytes())
            self.assertTrue((root / "rallysmith-start-team/references/cli-workflow.md").is_file())
            self.assertTrue((root / "rallysmith-start-team/references/board-and-messaging.md").is_file())
        removed = self.command("uninstall")
        self.assertEqual(Path(removed["dataPreserved"]), custom_data)
        self.assertEqual(self.codex.read_text(), original)
        self.assertEqual(json.loads(self.claude.read_text()), original_json)
        self.assertEqual(database.read_bytes(), before)
        self.assertFalse(self.command("setup-status")["installed"])
        self.assertFalse((self.home / "ignored-global-codex").exists())
        self.assertFalse((self.home / "ignored-global-data").exists())

    def test_uninstall_preserves_fields_added_by_host_and_removes_fresh_owned_config(self):
        result = self.command("setup")
        current = json.loads(self.claude.read_text())
        current["theme"] = "saved later"
        current["mcpServers"]["later"] = {"command": "owner-command"}
        self.write(self.claude, json.dumps(current))
        self.command("uninstall")
        self.assertEqual(json.loads(self.claude.read_text()), {"theme": "saved later", "mcpServers": {"later": {"command": "owner-command"}}})
        self.assertFalse(self.codex.exists())
        self.assertFalse(Path(result["receiptPath"]).exists())

    def test_mcp_conflict_aborts_all_integrations_and_replace_restores_original(self):
        original = {"mcpServers": {"rallysmith": {"command": "owner-version", "custom": True}}, "theme": "light"}
        self.write(self.claude, json.dumps(original))
        self.assertIn("conflict", self.command("setup", ok=False))
        self.assertFalse(self.codex.exists())
        self.assertEqual(json.loads(self.claude.read_text()), original)
        self.command("setup", "--replace")
        self.command("uninstall")
        self.assertEqual(json.loads(self.claude.read_text()), original)

    def test_replacement_preserves_unrelated_toml_array_tables(self):
        unrelated = "[[skills.config]]\npath = '/keep/me'\nenabled = true\n"
        original = "[mcp_servers.rallysmith]\ncommand = 'owner-version'\n" + unrelated
        self.write(self.codex, original)
        self.command("setup", "--hosts", "codex", "--replace")
        self.assertIn(unrelated, self.codex.read_text())
        self.command("uninstall")
        self.assertEqual(self.codex.read_text(), original)

    def test_escaped_toml_logical_keys_require_replace_and_restore_original(self):
        original = '[mcp_servers."rally\\u0073mith"]\ncommand="owner-version"\n'
        self.write(self.codex, original)
        self.command("setup", "--hosts", "codex", ok=False)
        self.assertEqual(self.codex.read_text(), original)
        self.command("setup", "--hosts", "codex", "--replace")
        config = tomllib.loads(self.codex.read_text())
        self.assertEqual(list(config["mcp_servers"]), ["rallysmith"])
        self.command("uninstall")
        self.assertEqual(self.codex.read_text(), original)

    def test_malformed_config_does_not_leak_private_source_or_partially_write(self):
        self.write(self.claude, '{"secret":"SYNTHETIC-PRIVATE-SENTINEL","broken":}')
        error = self.command("setup", ok=False)
        self.assertIn("Invalid JSON", error)
        self.assertNotIn("SYNTHETIC-PRIVATE-SENTINEL", error)
        self.assertFalse(self.codex.exists())
        self.assertFalse((self.home / ".codex/skills").exists())

    def test_existing_claude_settings_fit_in_compact_backup_receipt(self):
        original = json.dumps({"owner_note": "x" * (224 * 1024)})
        self.write(self.claude, original)
        self.assertTrue(self.command("setup")["installed"])
        self.assertTrue(self.command("uninstall")["removed"])
        self.assertEqual(self.claude.read_text(), original)

    def test_setup_preserves_exact_numbers_in_unrelated_claude_settings(self):
        original = '{"usage":{"cost":0.01234567890123456789},"mcpServers":{"other":{"value":0.1234567890123456789}}}'
        self.write(self.claude, original)
        self.assertTrue(self.command("setup")["installed"])
        current = json.loads(self.claude.read_text(), parse_float=Decimal)
        del current["mcpServers"]["rallysmith"]
        self.assertEqual(current, json.loads(original, parse_float=Decimal))
        self.assertTrue(self.command("uninstall")["removed"])
        self.assertEqual(self.claude.read_text(), original)

    def test_large_backup_is_rejected_before_any_host_or_skill_write(self):
        original = json.dumps({"owner_note": "x" * (1024 * 1024)})
        self.write(self.claude, original)
        self.assertIn("receipt would exceed", self.command("setup", ok=False))
        self.assertEqual(self.claude.read_text(), original)
        self.assertFalse(self.codex.exists())
        self.assertFalse((self.home / ".codex/skills").exists())

    def test_owned_skill_and_entry_edits_block_reinstall_and_uninstall(self):
        result = self.command("setup")
        skill = Path(result["skillRoots"][0]) / "rallysmith-independent-review/SKILL.md"
        original = skill.read_bytes()
        skill.write_bytes(original + b"\nowner edit")
        self.assertIn("changed or missing", self.command("setup", ok=False))
        self.assertIn("changed or missing", self.command("uninstall", ok=False))
        self.assertTrue(skill.read_bytes().endswith(b"owner edit"))
        skill.write_bytes(original)
        current = json.loads(self.claude.read_text())
        current["mcpServers"]["rallysmith"]["args"] = ["owner-edit"]
        self.write(self.claude, json.dumps(current))
        self.assertIn("entry changed or missing", self.command("uninstall", ok=False))

    def test_unknown_skill_files_and_unmanaged_skill_conflicts_preserved(self):
        skill = self.home / ".codex/skills/rallysmith-start-team/SKILL.md"
        self.write(skill, "owner skill")
        self.assertIn("conflict", self.command("setup", ok=False))
        self.assertEqual(skill.read_text(), "owner skill")
        self.write(skill.parent / "owner.txt", "preserve")
        self.assertIn("unknown", self.command("setup", "--replace", ok=False))
        self.assertFalse(self.claude.exists())
        self.assertEqual((skill.parent / "owner.txt").read_text(), "preserve")

    def test_tampered_receipt_file_ownership_cannot_delete_external_file(self):
        result = self.command("setup")
        receipt_path = Path(result["receiptPath"])
        receipt = json.loads(receipt_path.read_text())
        victim = self.home / "owner-file"
        self.write(victim, "preserve")
        receipt["files"][0]["path"] = str(victim)
        self.write(receipt_path, json.dumps(receipt))
        self.assertIn("untrusted file ownership", self.command("uninstall", ok=False))
        self.assertEqual(victim.read_text(), "preserve")
        self.assertIn("rallysmith", json.loads(self.claude.read_text())["mcpServers"])

    @unittest.skipUnless(os.name == "nt", "Windows private mailbox layout")
    def test_fresh_windows_setup_creates_private_mailbox_layout(self):
        desktop = self.desktop()
        self.write(desktop, "{}")
        state = self.home / "AppData/Local/Rallysmith"
        expected = state / "data/mailbox"
        self.assertEqual(Path(self.command("setup-status")["dataDir"]), expected)
        result = self.command("setup")
        self.assertEqual(Path(result["dataDir"]), expected)
        self.assertTrue(expected.is_dir())
        self.assertEqual(Path(result["receiptPath"]).parent, state / "setup")
        entries = [
            tomllib.loads(self.codex.read_text())["mcp_servers"]["rallysmith"],
            json.loads(self.claude.read_text())["mcpServers"]["rallysmith"],
            json.loads(desktop.read_text())["mcpServers"]["rallysmith-review"],
        ]
        for entry in entries:
            environment = entry["env"]
            self.assertEqual(set(environment), {"RALLYSMITH_DATA_DIR"})
            self.assertEqual(Path(environment["RALLYSMITH_DATA_DIR"]), expected)
        self.initialize(expected)
        self.assertTrue((expected / "rallysmith.sqlite").is_file())
        self.assertFalse((state / "rallysmith.sqlite").exists())

    @unittest.skipUnless(os.name == "nt", "Windows legacy mailbox location")
    def test_windows_setup_preserves_existing_default_mailbox_without_receipt(self):
        state = self.home / "AppData/Local/Rallysmith"
        self.initialize(state)
        db = state / "rallysmith.sqlite"
        before = db.read_bytes()
        self.assertEqual(Path(self.command("setup")["dataDir"]), state)
        self.assertEqual(db.read_bytes(), before)
        self.assertFalse((state / "data").exists())

    def test_reinstall_retains_data_root_and_uninstall_retains_saved_selection(self):
        data = self.home / ("AppData/Local/Rallysmith/private/mailbox" if os.name == "nt" else "shared-data")
        first = self.command("setup", "--data-dir", data)
        second = self.command("setup")
        self.assertEqual(first["dataDir"], second["dataDir"])
        self.assertIn("cannot change", self.command("setup", "--data-dir", self.home / "different-data", ok=False))
        self.command("uninstall")
        status = self.command("setup-status")
        self.assertFalse(status["installed"])
        self.assertEqual(Path(status["dataDir"]), data)

    def test_normal_native_commands_keep_saved_root_after_setup_and_uninstall(self):
        data = self.home / "shared-data"
        result = self.command("setup", "--data-dir", data)
        env = {key: value for key, value in self.env.items() if key not in {"RALLYSMITH_DATA_DIR", "LOCALAPPDATA", "XDG_DATA_HOME"}}
        env.update(HOME=str(self.home), USERPROFILE=str(self.home))
        if os.name == "nt":
            env["LOCALAPPDATA"] = str(self.home / "AppData/Local")
        config = {"project_name": "Saved setup root", "participant_names": ["Alice", "Bob"], "grants": []}
        for after_uninstall in [False, True]:
            if after_uninstall:
                self.command("uninstall")
            command = subprocess.run([str(EXE), "init-local"], input=json.dumps(config), capture_output=True,
                                     text=True, encoding="utf8", timeout=30, env=env)
            self.assertEqual(command.returncode, 0, command.stderr)
            self.assertTrue((data / "rallysmith.sqlite").is_file())
            self.assertFalse((Path(result["receiptPath"]).parent.parent / "rallysmith.sqlite").exists())

    def test_project_and_custom_codex_home_skills_are_separate_from_account_config(self):
        project = self.home / "project"
        custom = self.home / "custom-codex"
        result = self.command("setup", "--project", project, "--codex-home", custom)
        self.assertEqual(set(map(Path, result["skillRoots"])), {project / ".agents/skills", project / ".claude/skills"})
        self.assertTrue((custom / "config.toml").is_file())
        self.assertFalse((custom / "skills").exists())
        self.command("uninstall", "--codex-home", custom)

    def test_enabled_plugins_and_alternative_mcp_keys_require_explicit_migration(self):
        self.write(self.codex, '[plugins."rallysmith@rallysmith"]\nenabled = true\n')
        self.assertIn("enabled Rallysmith Codex plugin", self.command("setup", "--hosts", "codex", "--replace", ok=False))
        self.write(self.codex, '[plugins."rallysmith@rallysmith"]\nenabled = false\n')
        self.command("setup", "--hosts", "codex")
        self.command("uninstall")
        self.write(self.claude, json.dumps({"mcpServers": {"plugin:rallysmith:rallysmith": {"command": "npx"}}}))
        self.assertIn("other Rallysmith integration", self.command("setup", "--hosts", "claude-code", "--replace", ok=False))
        self.assertNotIn("rallysmith", json.loads(self.claude.read_text())["mcpServers"])

    def test_project_plugin_overrides_are_detected_without_modification(self):
        project = self.home / "project"
        config = project / ".claude/settings.json"
        original = json.dumps({"enabledPlugins": {"rallysmith@rallysmith": True}})
        self.write(config, original)
        self.assertIn("enabled Rallysmith Claude Code plugin", self.command("setup", "--project", project, "--hosts", "claude-code", ok=False))
        self.assertEqual(config.read_text(), original)
        self.assertFalse(self.claude.exists())

    def test_existing_desktop_autodetection_and_shared_data_environment(self):
        desktop = self.desktop()
        original = {"preferences": {"keep": True}, "mcpServers": {"other": {"command": "custom"}}}
        self.write(desktop, json.dumps(original))
        result = self.command("setup")
        self.assertIn("claude-desktop", result["hosts"])
        code_entry = json.loads(self.claude.read_text())["mcpServers"]["rallysmith"]
        desktop_servers = json.loads(desktop.read_text())["mcpServers"]
        self.assertNotIn("rallysmith", desktop_servers)
        desktop_entry = desktop_servers["rallysmith-review"]
        self.assertEqual(code_entry["args"], ["claude-code"])
        self.assertEqual(desktop_entry, {**code_entry, "args": ["claude-review"]})
        self.assertEqual(code_entry["env"], {"RALLYSMITH_DATA_DIR": result["dataDir"]})
        self.assertEqual(Path(desktop_entry["command"]).resolve(), EXE)
        self.command("uninstall")
        self.assertEqual(json.loads(desktop.read_text()), original)

    def test_setup_requiring_receipt_stops_before_host_changes_when_missing(self):
        original = b"[unrelated]\nenabled = true\n"
        self.codex.parent.mkdir()
        self.codex.write_bytes(original)
        status = self.command("setup-status")
        self.assertFalse(status["installed"])
        for command in ("setup-status", "uninstall"):
            self.assertIn("only supported by setup", self.command(
                command, "--require-existing-receipt", ok=False
            ))
        self.assertIn("saved setup receipt is required", self.command(
            "setup", "--require-existing-receipt", ok=False
        ))
        self.assertEqual(self.codex.read_bytes(), original)
        self.assertFalse(self.claude.exists())
        self.assertFalse(Path(status["dataDir"]).exists())
        receipt = Path(status["receiptPath"])
        self.assertFalse(receipt.exists())
        self.assertFalse(receipt.with_name(".setup-lock").exists())

    def test_setup_rejects_receipt_replaced_after_approval_with_same_hosts(self):
        host = "claude-desktop" if sys.platform in {"win32", "darwin"} else "claude-code"
        config = self.desktop() if host == "claude-desktop" else self.claude
        original = self.command("setup", "--hosts", host, "--data-dir", self.home / "original-mailbox")
        approved = self.command("setup-status")["receiptSha256"]
        self.assertEqual(approved, hashlib.sha256(Path(original["receiptPath"]).read_bytes()).hexdigest())
        self.command("uninstall")
        replacement = self.command("setup", "--hosts", host, "--data-dir", self.home / "replacement-mailbox")
        current = self.command("setup-status")["receiptSha256"]
        self.assertNotEqual(current, approved)
        receipt = Path(replacement["receiptPath"])
        watched = [config, receipt, receipt.parent / "data-root.json"]
        watched.extend(path for root in replacement["skillRoots"] for path in Path(root).rglob("*") if path.is_file())
        before = {path: path.read_bytes() for path in watched}
        self.assertIn("approved setup receipt changed", self.command(
            "setup", "--require-existing-receipt", "--expected-receipt-sha256", approved, ok=False
        ))
        self.assertEqual({path: path.read_bytes() for path in watched}, before)
        actual = self.command("setup", "--expected-receipt-sha256", current)
        for field in ("hosts", "project", "dataDir", "skillRoots"):
            self.assertEqual(actual[field], replacement[field])

    def test_desktop_only_preserves_enabled_code_plugins_and_installs_no_filesystem_skills(self):
        desktop = self.desktop()
        self.write(self.home / ".claude/settings.json", json.dumps({"enabledPlugins": {"rallysmith@rallysmith": True}}))
        self.write(self.codex, '[plugins."rallysmith@rallysmith"]\nenabled = true\n')
        original = self.codex.read_bytes()
        result = self.command("setup", "--hosts", "claude-desktop")
        self.assertEqual(result["skillRoots"], [])
        self.assertFalse(self.claude.exists())
        self.assertEqual(self.codex.read_bytes(), original)
        self.assertTrue(desktop.exists())
        refreshed = self.command("setup", "--require-existing-receipt", "--codex-plugin")
        self.assertEqual(refreshed["hosts"], ["claude-desktop"])
        self.assertEqual(refreshed["skillRoots"], [])
        self.assertEqual(refreshed["dataDir"], result["dataDir"])
        self.assertFalse(self.claude.exists())
        self.assertEqual(self.codex.read_bytes(), original)
        self.command("uninstall")
        self.assertEqual(self.codex.read_bytes(), original)

    def test_setup_migrates_owned_legacy_desktop_entry_without_overwriting_conflicts(self):
        desktop = self.desktop()
        original_entry = {"command": "owner-original"}
        self.write(desktop, json.dumps({"mcpServers": {"rallysmith": original_entry}, "theme": "dark"}))
        result = self.command("setup", "--hosts", "claude-code,claude-desktop", "--replace")
        current = json.loads(desktop.read_text())
        legacy = {**current["mcpServers"].pop("rallysmith-review"), "args": ["claude"]}
        current["mcpServers"]["rallysmith"] = legacy
        self.write(desktop, json.dumps(current))
        receipt_path = Path(result["receiptPath"])
        receipt = json.loads(receipt_path.read_text())
        saved = next(c for c in receipt["configs"] if Path(c["path"]) == desktop)
        saved.update(format="json", installed=json.dumps(legacy, separators=(",", ":"), sort_keys=True),
                     previous=json.dumps(original_entry), written=list(desktop.read_bytes()))
        self.write(receipt_path, json.dumps(receipt))
        self.assertTrue(self.command("setup-status")["installed"])

        current["mcpServers"]["rallysmith-review"] = {"command": "other-owner"}
        self.write(desktop, json.dumps(current))
        self.assertIn("connector already exists", self.command("setup", "--replace", ok=False))
        self.assertEqual(json.loads(desktop.read_text()), current)
        del current["mcpServers"]["rallysmith-review"]
        current["theme"] = "light"
        self.write(desktop, json.dumps(current))
        self.assertEqual(self.command("setup")["dataDir"], result["dataDir"])
        migrated = json.loads(desktop.read_text())
        self.assertEqual(migrated["mcpServers"], {"rallysmith-review": {**legacy, "args": ["claude-review"]}})
        self.assertEqual(migrated["theme"], "light")
        self.assertEqual(self.command("setup-status")["dataDir"], result["dataDir"])

        migrated["theme"] = "custom"
        self.write(desktop, json.dumps(migrated))
        self.command("uninstall")
        self.assertEqual(json.loads(desktop.read_text()),
                         {"mcpServers": {"rallysmith": original_entry}, "theme": "custom"})

    @unittest.skipUnless(sys.platform.startswith("linux"), "native Linux Desktop rejection")
    def test_desktop_linux_fails_before_configuration_writes(self):
        self.assertIn("unsupported", self.command("setup", "--hosts", "claude-desktop", ok=False))
        self.assertFalse(self.claude.exists())
        self.assertFalse(self.codex.exists())

    @unittest.skipUnless(os.name == "posix", "POSIX mode checks")
    def test_private_receipt_and_shared_ancestor_mode_drift_fail_closed(self):
        result = self.command("setup")
        receipt = Path(result["receiptPath"])
        receipt.chmod(0o644)
        self.command("setup-status", ok=False)
        self.command("uninstall", ok=False)
        receipt.chmod(0o600)
        self.command("uninstall")
        unsafe = self.home / "unsafe"
        unsafe.mkdir(mode=0o777)
        unsafe.chmod(0o777)
        self.command("setup", "--codex-home", unsafe / "config", ok=False)
        self.assertFalse(self.claude.exists())

    def test_symlink_config_and_skill_root_fail_without_modifying_target(self):
        target = self.home / "owner-config"
        self.write(target, '{"theme":"keep"}')
        try:
            self.claude.symlink_to(target)
        except OSError as error:
            self.skipTest(f"symbolic link capability unavailable: {error.winerror if os.name == 'nt' else error.errno}")
        self.command("setup", ok=False)
        self.assertEqual(target.read_text(), '{"theme":"keep"}')
        self.assertFalse(self.codex.exists())
        self.claude.unlink()
        external = self.home / "owner-skills"
        self.write(external / "owner-file", "preserve external skill data")
        self.codex.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        (self.codex.parent / "skills").symlink_to(external, target_is_directory=True)
        self.command("setup", "--hosts", "codex", ok=False)
        self.assertEqual((external / "owner-file").read_text(), "preserve external skill data")
        self.assertFalse(self.codex.exists())

    @unittest.skipUnless(os.name == "nt", "known Windows legacy location")
    def test_legacy_receipt_requires_explicit_data_selection_and_is_never_migrated(self):
        legacy = self.home / "AppData/Local/Programs/Rallysmith/installation.json"
        original = json.dumps({"data_base": str(self.home / "existing-base"), "owner_setting": "keep"})
        self.write(legacy, original)
        self.assertIn("foreign installation preserved", self.command("setup", ok=False))
        self.command("setup", "--data-dir", self.home / "existing-base/Rallysmith", "--replace")
        self.command("uninstall")
        self.assertEqual(legacy.read_text(), original)

    @unittest.skipUnless(os.name == "nt", "Windows ACL fixtures")
    def test_windows_non_immediate_ancestor_write_rights_fail_before_host_changes(self):
        ancestor = self.home / "unsafe-ancestor"
        codex_home = ancestor / "nested/config"
        result = self.command("setup", "--codex-home", codex_home)
        config = codex_home / "config.toml"
        original = config.read_bytes()
        # DeleteChildren, DELETE, WRITE_DAC and WRITE_OWNER can undermine a child
        # even when its immediate directory and file remain owner-private.
        for rights in [0x40, 0x10000, 0x40000, 0x80000]:
            with self.subTest(rights=hex(rights)), fixture_windows_ace(ancestor, rights):
                self.command("setup-status", "--codex-home", codex_home, ok=False)
                self.command("setup", "--codex-home", codex_home, ok=False)
                self.command("uninstall", "--codex-home", codex_home, ok=False)
                self.assertEqual(config.read_bytes(), original)
                self.assertTrue(Path(result["receiptPath"]).is_file())
        self.command("uninstall", "--codex-home", codex_home)

    @unittest.skipUnless(os.name == "nt", "Windows ACL fixtures")
    def test_windows_private_receipt_and_preference_read_grants_fail_closed(self):
        result = self.command("setup")
        receipt = Path(result["receiptPath"])
        for target in [receipt, receipt.parent / "data-root.json"]:
            with self.subTest(target=target.name), fixture_windows_ace(target, 0x120089):
                self.command("setup-status", ok=False)
                self.command("uninstall", ok=False)
                self.command("setup", ok=False)
                self.assertTrue(receipt.is_file())
                self.assertTrue(self.claude.is_file())
        self.command("uninstall")


if __name__ == "__main__":
    unittest.main()
