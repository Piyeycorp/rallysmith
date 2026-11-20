"""Direct MCP onboarding tests use synthetic owner-inserted chat observations, not model hosts."""
import json
import os
import sqlite3
import subprocess
import unittest
import uuid
from pathlib import Path
from jsonschema import Draft202012Validator, FormatChecker
from contextlib import closing

import test_team_chats as fixture
from test_shared_mailer import Client, EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows pilot build")
class TeamOnboardingTests(unittest.TestCase):
    setUp = fixture.TeamChatsTests.setUp
    cli = fixture.TeamChatsTests.cli

    def validate(self, name, record):
        schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/onboarding.schema.json").read_text())
        Draft202012Validator.check_schema(schema)
        self.assertEqual(list(Draft202012Validator({"$defs":schema["$defs"],"$ref":"#/$defs/"+name},format_checker=FormatChecker()).iter_errors(record)), [])

    def client(self, who, bound=False):
        c = Client(local_account=(self.project, who, self.base),
                   chat_binding=(self.team, self.bindings[who]) if bound else None)
        self.addCleanup(c.close)
        return c

    def seed_chats(self):
        self.bindings = {who: str(uuid.uuid4()) for who in (self.manager_id, self.developer_id, self.reviewer_id)}
        with closing(sqlite3.connect(self.db)) as c:
            for who, binding in self.bindings.items():
                c.execute("INSERT INTO chat_bindings(project,team,participant,binding_id,provider,display_name,manager,cwd,host_id,state,note) VALUES(?,?,?,?,?,?,?,?,?,'created','synthetic test fixture')",
                          (self.project, self.team, who, binding, "claude" if who == self.reviewer_id else "codex", who, self.manager_id, str(self.base), str(uuid.uuid4())))
            c.commit()

    def adopt(self, c):
        ref = {"project": self.project, "team": self.team}
        fetched = c.call("get_team_rules", {**ref, "include_content": True})
        self.assertTrue(fetched["ok"], fetched)
        out = c.call("ack_team_rules", {**ref, "revision": fetched["rules"]["revision"],
                     "content_sha256": fetched["rules"]["content_sha256"], "fetch_id": fetched["fetch"]["fetch_id"]})
        self.assertTrue(out["ok"], out)
        return out

    def test_wake_requires_opt_in_and_never_replays_interrupted_claims(self):
        self.seed_chats()
        ref = (self.project, self.team, self.developer_id)
        cancelled = self.cli("wake-codex-local", *ref, text="CANCEL\n")
        self.assertEqual(cancelled.returncode, 0, cancelled.stderr)
        self.assertEqual(json.loads(cancelled.stdout)["state"], "cancelled")
        db_path = self.db
        with closing(sqlite3.connect(db_path)) as db, db:
            db.execute("INSERT INTO wake_attempts VALUES(?,?,?,?,?,'dispatching',NULL)",
                       (*ref, "interrupted", self.bindings[self.developer_id]))
        recovered = self.cli("wake-codex-local", *ref, text="")
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertEqual(json.loads(recovered.stdout)["state"], 'unknown')
        status = self.cli("wake-status-local", *ref)
        self.assertEqual(json.loads(status.stdout)["attempted_messages"], {'unknown': 1})
        dismissed = self.cli("dismiss-unknown-wakes-local", *ref, text="DISMISS WAKES\n")
        self.assertEqual(json.loads(dismissed.stdout)["state"], "dismissed")
        status = self.cli("wake-status-local", *ref)
        self.assertEqual(json.loads(status.stdout)["attempted_messages"], {"dismissed": 1})
        with closing(sqlite3.connect(db_path)) as db, db:
            db.execute("UPDATE team_members SET binding_generation=2 WHERE participant=?", (self.developer_id,))
        refused = self.cli("wake-codex-local", *ref, text="ENABLE WAKE\n")
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("no current, confirmed Codex chat binding", refused.stderr)

    def test_readiness_requires_observed_chats_and_bound_adoption(self):
        manager = self.client(self.manager_id)
        ref = {"project": self.project, "team": self.team}
        state = manager.call("get_team_status", ref)
        self.assertTrue(state["ok"], state)
        self.assertFalse(state["team_status"]["ready_for_assignment"])
        self.seed_chats()
        for who in self.bindings:
            self.adopt(self.client(who))
        self.assertFalse(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
        for who in self.bindings:
            self.adopt(self.client(who, bound=True))
        state = manager.call("get_team_status", ref)["team_status"]
        self.assertTrue(state["ready_for_assignment"], state)
        self.validate("team_status", state)
        self.assertEqual(state["liveness"], "not_assessed")
        self.assertFalse(self.client(self.developer_id, bound=True).call("get_team_status", ref)["ok"])

    def test_first_assignment_is_manager_bound_current_and_idempotent(self):
        self.seed_chats()
        manager = self.client(self.manager_id, bound=True)
        ref = {"project": self.project, "team": self.team}
        self.assertEqual(manager.call("request_first_assignment", ref)["code"], "team_not_ready")
        for who in self.bindings:
            self.adopt(self.client(who, bound=True))
        self.assertFalse(self.client(self.manager_id).call("request_first_assignment", ref)["ok"])
        first = manager.call("request_first_assignment", ref)
        self.assertTrue(first["ok"], first)
        self.assertEqual(first["assignment_request"]["state"], "prompt_prepared")
        self.validate("assignment_request", first["assignment_request"])
        self.assertEqual(first, manager.call("request_first_assignment", ref))
        self.assertFalse(self.client(self.reviewer_id, bound=True).call("request_first_assignment", ref)["ok"])
        with closing(sqlite3.connect(self.db)) as c:
            c.execute("UPDATE team_members SET binding_generation=2 WHERE participant=?", (self.developer_id,)); c.commit()
        self.assertFalse(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
        self.assertEqual(manager.call("request_first_assignment", ref)["code"], "team_not_ready")

    def test_rule_change_and_credential_rotation_invalidate_readiness(self):
        self.seed_chats()
        for who in self.bindings:
            self.adopt(self.client(who, bound=True))
        manager = self.client(self.manager_id, bound=True)
        ref = {"project": self.project, "team": self.team}
        r = self.cli("approve-team-rules-local", self.project, self.team, text=json.dumps({
            "approval_id": '59aebf2e-fbf8-40af-bd76-36d0ced5bf2b', "publisher": self.manager_id, "expected_revision": 1,
            "content": "New synthetic rules", "owner_decision_ref": '92a928c8-beba-45dd-aa28-2363a00941e8', "expires_at": 4102444800}))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(manager.call("publish_team_rules", {**ref, "request_id": '59aebf2e-fbf8-40af-bd76-36d0ced5bf2b', "approval_id": '59aebf2e-fbf8-40af-bd76-36d0ced5bf2b', "expected_revision": 1, "content": "New synthetic rules"})["ok"])
        self.assertFalse(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
        for who in self.bindings: self.adopt(self.client(who, bound=True))
        self.assertTrue(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
        r = self.cli("rotate-local", self.project, self.reviewer_id)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])

    def test_offline_mailbox_restore_preserves_bound_adoption(self):
        self.seed_chats()
        for who in self.bindings:
            member = self.client(who, bound=True)
            self.adopt(member)
            member.close()
        ref = {"project": self.project, "team": self.team}
        db = self.db
        with closing(sqlite3.connect(db)) as live, closing(sqlite3.connect(":memory:")) as backup:
            live.backup(backup)
            live.execute("UPDATE team_members SET binding_generation=2 WHERE participant=?", (self.developer_id,))
            live.commit()
            manager = self.client(self.manager_id, bound=True)
            self.assertFalse(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
            manager.close()
            backup.backup(live)
            self.assertEqual(live.execute("PRAGMA integrity_check").fetchone(), ("ok",))
        restored = self.client(self.manager_id, bound=True)
        self.assertTrue(restored.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
        self.assertTrue(restored.call("request_first_assignment", ref)["ok"])

    def test_durable_restore_preserves_bindings_and_requires_rules_readoption(self):
        self.seed_chats()
        for who in self.bindings:
            member = self.client(who, bound=True)
            self.adopt(member)
            member.close()
        backup = self.cli("backup-local", self.project, "before")
        self.assertEqual(backup.returncode, 0, backup.stderr)
        target = self.base / "recovery"
        target.mkdir()
        restore = self.cli("restore-local", self.project, "before", str(target), *self.bindings)
        self.assertEqual(restore.returncode, 0, restore.stderr)
        ref = {"project": self.project, "team": self.team}
        for who, binding in self.bindings.items():
            with closing(Client(local_account=(self.project, who, target),
                                chat_binding=(self.team, binding))) as member:
                if who == self.manager_id:
                    self.assertFalse(member.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
                self.adopt(member)
        with closing(Client(local_account=(self.project, self.manager_id, target),
                            chat_binding=(self.team, self.bindings[self.manager_id]))) as manager:
            self.assertTrue(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])

    def test_stale_binding_fails_for_live_session_and_restored_mailbox(self):
        self.seed_chats()
        ref = {"project": self.project, "team": self.team}
        binding = self.bindings[self.developer_id]
        with closing(self.client(self.developer_id, bound=True)) as developer:
            self.adopt(developer)
            db = self.db
            with closing(sqlite3.connect(db)) as conn:
                conn.execute("UPDATE team_members SET binding_generation=2 WHERE participant=?", (self.developer_id,))
                conn.commit()
            self.assertFalse(developer.call("get_team_rules", ref)["ok"])
        backup = self.cli("backup-local", self.project, '51559acf-77c7-450f-bc78-9fb7a914020b')
        self.assertEqual(backup.returncode, 0, backup.stderr)
        target = self.base / "recovery"
        target.mkdir()
        restored = self.cli("restore-local", self.project, '51559acf-77c7-450f-bc78-9fb7a914020b', str(target), self.manager_id, self.developer_id)
        self.assertEqual(restored.returncode, 0, restored.stderr)
        for base in (self.base, target):
            with self.subTest(base=base):
                result = subprocess.run(
                    [str(EXE), "serve-chat-local", self.project, self.team, self.developer_id, binding],
                    env={**os.environ, "LOCALAPPDATA": str(base)}, input="",
                    capture_output=True, text=True, timeout=10,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")

    def test_explicit_owner_optional_member_does_not_gate_required_team(self):
        self.seed_chats()
        for who in (self.manager_id, self.developer_id): self.adopt(self.client(who, bound=True))
        ref = {"project": self.project, "team": self.team}
        manager = self.client(self.manager_id, bound=True)
        self.assertFalse(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
        team = {"team": self.team, "manager": self.manager_id, "expected_roster_revision": 1,
                "members": [{"participant": who, "required": who != self.reviewer_id, "binding_generation": 1} for who in self.bindings],
                "grants": [{"participant": who, "action": op} for who in self.bindings for op in
                           (["read", "ack", "publish", "readiness"] if who == self.manager_id else ["read", "ack"])]}
        r = self.cli("configure-team-local", self.project, text=json.dumps(team))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(manager.call("get_team_status", ref)["team_status"]["ready_for_assignment"])
