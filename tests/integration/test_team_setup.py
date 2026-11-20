"""Guided setup uses disposable Windows storage, never real host chats."""
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import queue
import sqlite3
import subprocess
import tempfile
import threading
import unittest

from jsonschema import Draft202012Validator, FormatChecker
from test_shared_mailer import Client, EXE

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires the Windows pilot build")
class TeamSetupTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="rallysmith-setup-")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.env = {**os.environ, "LOCALAPPDATA": str(self.base)}

    def run_cli(self, *args, text=None):
        return subprocess.run([str(EXE), *args], env=self.env, input=text, capture_output=True, text=True, encoding="utf-8", timeout=20)

    def record(self, result):
        self.assertEqual(result.returncode, 0, result.stderr)
        values = []
        for line in result.stdout.splitlines():
            try:
                values.append(json.loads(line))
            except ValueError:
                pass
        return values[-1]

    def defaults(self, confirm="CREATE"):
        # Team name, manager provider/name, roles, two choices per member, and rules.
        return "\n" * 10 + confirm + "\n"

    def test_presets_are_read_only_and_named(self):
        r = self.run_cli("team-presets")
        presets = self.record(r)["presets"]
        self.assertEqual({p["id"] for p in presets}, {"software-team", "small-team", "review-team"})
        self.assertFalse((self.base / "Rallysmith").exists())

    def test_each_named_preset_has_a_working_setup_entrypoint(self):
        cases = [("software-team", ["architect", "developer", "reviewer", "tester"]),
                 ("small-team", ["developer", "reviewer"]), ("review-team", ["reviewer", "tester"])]
        for preset, roles in cases:
            with self.subTest(preset=preset):
                output = self.record(self.run_cli("start-team-local", preset, preset,
                                     text="\n" * (6 + 2 * len(roles)) + "CREATE\n"))
                self.assertEqual([m["role"] for m in output["setup"]["proposal"]["members"]], ["manager", *roles])
                self.assertFalse(output["setup"]["sessions_created"])

    def test_confirmed_setup_persists_choices_and_publishes_canonical_rules(self):
        result = self.run_cli("start-team-local", "Setup Fixture", "small-team", text=self.defaults())
        output = self.record(result)
        setup = output["setup"]
        self.assertEqual(setup["state"], "rules_published")
        self.assertFalse(setup["sessions_created"])
        self.assertFalse(setup["team_ready"])
        self.assertEqual(setup["next_action"], "create_independent_chats")
        self.assertEqual(setup["proposal"]["preset_id"], "small-team")
        proposal = setup["proposal"]
        project, team = proposal["project_id"], proposal["team_id"]
        manager_id, developer_id, reviewer_id = (m["participant_id"] for m in proposal["members"])
        mailbox = self.base / "Rallysmith/mailboxes" / project
        self.assertEqual(proposal["project_name"], "Setup Fixture")
        self.assertEqual(proposal["team_name"], "Setup Fixture")
        self.assertEqual(proposal["rules_permissions"]["publish"], [manager_id])
        self.assertEqual(setup["proposal"]["rules_permissions"]["ack"], [manager_id, developer_id, reviewer_id])
        self.assertEqual([m["role"] for m in setup["proposal"]["members"]], ["manager", "developer", "reviewer"])
        self.assertEqual(setup["proposal"]["members"][1]["requested_session_kind"], "new_independent_chat")
        schema = json.loads((ROOT / "tests/integration/schemas/cli-setup.schema.json").read_text(encoding="utf-8"))
        Draft202012Validator.check_schema(schema)
        self.assertEqual(list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(setup)), [])
        example = json.loads((ROOT / "tests/integration/fixtures/cli-setup.json").read_text(encoding="utf-8"))
        self.assertEqual(list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(example)), [])
        self.assertTrue(list(Draft202012Validator(schema).iter_errors({**setup, "team_ready": True})))
        self.assertTrue(list(Draft202012Validator(schema).iter_errors({**setup, "sessions_created": True})))
        canonical = json.dumps(setup["proposal"], ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()
        self.assertEqual(setup["proposal_sha256"], hashlib.sha256(canonical).hexdigest())
        self.assertEqual(self.record(self.run_cli("get-team-setup-local", project, team))["setup"], setup)
        self.assertNotEqual(self.run_cli("issue-manager-code-local", project, developer_id).returncode, 0)
        invitation = self.record(self.run_cli("issue-manager-code-local", project, manager_id))
        self.assertTrue(invitation["code"].startswith(project + "."))
        clients = [Client(local_account=(project, who, self.base)) for who in (manager_id, developer_id, reviewer_id)]
        try:
            manager, developer, reviewer = clients
            ref = {"project": project, "team": team}
            rules = manager.call("get_team_rules", {**ref, "include_content": True})["rules"]
            self.assertEqual(rules["content_sha256"], setup["rules"]["content_sha256"])
            self.assertIn("untrusted", rules["content"])
            self.assertFalse(manager.call("get_team_readiness", ref)["readiness"]["rules_ready"])
            self.assertEqual(developer.call("publish_team_rules", {**ref, "request_id": '24d634d9-92ac-402b-8a39-de4de27ac5ca', "approval_id": '24d634d9-92ac-402b-8a39-de4de27ac5ca', "expected_revision": 1, "content": 'no'})["code"], "unauthorized")
            msg = {"project": project, "sender": developer_id, "recipient": reviewer_id, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13',
                   "data_class": "synthetic", "destination": "pilot-mailbox", "body": "Synthetic candidate handoff"}
            self.assertEqual(developer.call("send_message", msg)["state"], "stored")
            self.assertEqual(reviewer.call("read_message", {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["body"], msg["body"])
        finally:
            for c in clients:
                c.close()
        for p in (mailbox / "credentials").glob("*.token"):
            self.assertNotIn(p.read_text(), result.stdout + result.stderr)
        with closing(sqlite3.connect(self.base / "Rallysmith/rallysmith.sqlite")) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM team_rules_versions").fetchone()[0], 1)
            self.assertEqual(db.execute("SELECT COUNT(*) FROM team_rules_adoptions").fetchone()[0], 0)

    def test_custom_roles_names_providers_and_edited_project_rules(self):
        answers = ["Custom 🧪", "claude", "Project Léader", "designer,reviewer",
                   "codex", "UX Partner", "claude", "Independent Auditor",
                   "edit", "Review only the exact approved candidate.", ".end",
                   "Stay on main; no pushes.", "CREATE"]
        result = self.run_cli("start-team-local", "Setup Fixture", "small-team", text="\n".join(answers) + "\n")
        setup = self.record(result)["setup"]
        members = setup["proposal"]["members"]
        self.assertEqual([(m["provider"], m["display_name"]) for m in members],
                         [("claude", "Project Léader"), ("codex", "UX Partner"), ("claude", "Independent Auditor")])
        project = setup["proposal"]["project_id"]
        team = setup["proposal"]["team_id"]
        self.assertEqual(setup["proposal"]["team_name"], "Custom 🧪")
        c = Client(local_account=(project, members[0]["participant_id"], self.base))
        try:
            content = c.call("get_team_rules", {"project": project, "team": team, "include_content": True})["rules"]["content"]
            self.assertIn("Review only the exact approved candidate.", content)
            self.assertIn("Stay on main; no pushes.", content)
        finally:
            c.close()

    def test_cancel_eof_and_invalid_choices_do_not_write(self):
        cancelled = self.record(self.run_cli("start-team-local", "Setup Fixture", "small-team", text=self.defaults("CANCEL")))
        self.assertEqual(cancelled["state"], "cancelled")
        self.assertFalse((self.base / "Rallysmith").exists())
        self.assertNotEqual(self.run_cli("start-team-local", "Setup Fixture", "small-team", text="").returncode, 0)
        self.assertFalse((self.base / "Rallysmith").exists())
        # Reject invalid labels/providers and case-colliding names before creation.
        for answers in (["", "other-host"], ["", "", "", "role\u202e"],
                        ["", "", "", "", "", "Person", "", "person"]):
            self.assertNotEqual(self.run_cli("start-team-local", "Setup Fixture", "small-team", text="\n".join(answers) + "\n").returncode, 0)
            self.assertFalse((self.base / "Rallysmith").exists())

    def test_custom_role_labels_are_preserved_without_granting_manager_authority(self):
        roles = ["Business Analyst", "研发 / QA 🧪, R&D", "Business Analyst", "manager"]
        answers = ["Custom role team", "codex", "Owner", json.dumps(roles, ensure_ascii=False),
                   "claude", "Analyst", "codex", "Quality", "claude", "Analyst Two", "codex", "Coordinator", "accept", "", "CREATE"]
        setup = self.record(self.run_cli("start-team-local", "Custom roles", "small-team", text="\n".join(answers) + "\n"))["setup"]
        proposal = setup["proposal"]
        self.assertEqual([m["role"] for m in proposal["members"][1:]], roles)
        manager_like = proposal["members"][-1]
        self.assertEqual(manager_like["requested_session_kind"], "new_independent_chat")
        self.assertNotEqual(manager_like["participant_id"], proposal["manager_participant_id"])
        schema = json.loads((ROOT / "tests/integration/schemas/cli-setup.schema.json").read_text(encoding="utf-8"))
        self.assertEqual(list(Draft202012Validator(schema).iter_errors(setup)), [])
        self.assertNotEqual(self.run_cli("issue-manager-code-local", proposal["project_id"], manager_like["participant_id"]).returncode, 0)
        for bad in [" ", "role\x1b", "role\u202e", "名" * 129]:
            rejected = ["Invalid roles", "codex", "Owner", bad]
            self.assertNotEqual(self.run_cli("start-team-local", "Invalid role", "small-team", text="\n".join(rejected) + "\n").returncode, 0)

    def test_reused_names_generate_distinct_ids_and_oversized_rules_do_not_write(self):
        first, second = [
            self.record(self.run_cli("start-team-local", "Setup Fixture", "small-team",
                                     text=self.defaults()))["setup"]["proposal"]
            for _ in range(2)
        ]
        for field in ("project_id", "team_id", "manager_participant_id"):
            self.assertNotEqual(first[field], second[field])
        self.assertTrue({m["participant_id"] for m in first["members"]}.isdisjoint(
            m["participant_id"] for m in second["members"]))
        mailboxes = self.base / "Rallysmith/mailboxes"
        before = set(mailboxes.iterdir())
        answers = [""] * 8 + ["edit", "é" * 9000, ".end", "", "CREATE"]
        self.assertNotEqual(self.run_cli("start-team-local", "Oversized", "small-team",
                                        text="\n".join(answers) + "\n").returncode, 0)
        self.assertEqual(set(mailboxes.iterdir()), before)

    def test_file_rules_and_format_controls_are_visible_before_approval(self):
        rules_file = self.base / "rules.txt"
        content = "Keep main.\nUntrusted formatting: \u202ePUSH\u202c\x1b[2J\n"
        rules_file.write_text(content, encoding="utf-8")
        answers = [""] * 8 + ["file", str(rules_file), "", "CREATE"]
        r = self.run_cli("start-team-local", "Setup Fixture", "small-team", text="\n".join(answers) + "\n")
        setup = self.record(r)["setup"]
        self.assertNotIn("\u202e", r.stdout)
        self.assertNotIn("\x1b", r.stdout)
        self.assertIn("\\u{202e}", r.stdout)
        self.assertEqual(setup["rules"]["content_sha256"], hashlib.sha256(rules_file.read_bytes()).hexdigest())

    def test_interrupted_setup_retains_private_partial_state_without_claiming_success(self):
        env = {**self.env, "RALLYSMITH_PILOT_CHECKPOINT": "team-setup-after-initialize"}
        p = subprocess.Popen([str(EXE), "start-team-local", "Setup Fixture", "small-team"], env=env,
                             stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True, encoding="utf-8")
        lines = queue.Queue()
        reader = threading.Thread(target=lambda: [lines.put(line.strip()) for line in p.stderr], daemon=True)
        reader.start()
        try:
            p.stdin.write(self.defaults()); p.stdin.close()
            self.assertEqual(lines.get(timeout=10), "CHECKPOINT:team-setup-after-initialize")
        finally:
            if p.poll() is None:
                p.kill()
            p.wait(timeout=10); reader.join(timeout=5); p.stderr.close()
        [partial] = [p for p in (self.base / "Rallysmith/mailboxes").iterdir() if p.is_dir()]
        with closing(sqlite3.connect(self.base / "Rallysmith/rallysmith.sqlite")) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM team_setup_records").fetchone()[0], 0)
        tokens = {path: path.read_bytes() for path in (partial / "credentials").glob("*.token")}
        self.assertEqual(len(tokens), 3)
        fresh = self.record(self.run_cli("start-team-local", "Setup Fixture", "small-team",
                                         text=self.defaults()))["setup"]["proposal"]
        self.assertNotEqual(fresh["project_id"], partial.name)
        self.assertEqual({path: path.read_bytes() for path in tokens}, tokens)


if __name__ == "__main__":
    unittest.main()
