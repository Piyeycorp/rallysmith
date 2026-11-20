"""Synthetic local-account rules tests; no host chats or personal configuration."""
from contextlib import closing
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest

from jsonschema import Draft202012Validator, FormatChecker
from test_shared_mailer import Client, EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires a Windows pilot build")
class TeamRulesTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="rallysmith-rules-")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.env = {**os.environ, "LOCALAPPDATA": str(self.base)}
        initialized = self.command("init-local", data={"project_name": "Rules Test",
                                   "participant_names": ["alice", "bob", "eve"], "grants": []})
        setup = json.loads(initialized.stdout)
        self.project = setup["project_id"]
        self.ids = {p["display_name"]: p["participant_id"] for p in setup["participants"]}
        self.db = self.base / "Rallysmith/rallysmith.sqlite"
        self.clients = []
        self.addCleanup(lambda: [c.close() for c in reversed(self.clients)])
        alice, bob = self.ids["alice"], self.ids["bob"]
        self.team = {"manager": alice, "expected_roster_revision": None,
                     "members": [{"participant": who, "required": True, "binding_generation": 1}
                                 for who in (alice, bob)],
                     "grants": [{"participant": who, "action": action} for who, action in
                                ((alice, "publish"), (alice, "read"), (alice, "ack"), (alice, "readiness"),
                                 (bob, "read"), (bob, "ack"))]}
        configured = self.command("configure-team-local", self.project,
                                  data={**self.team, "team_name": "Rules Team"})
        self.team["team"] = self.team_id = json.loads(configured.stdout)["team"]
        self.ref = {"project": self.project, "team": self.team_id}

    def command(self, *args, data=None, success=True):
        r = subprocess.run([str(EXE), *args], env=self.env, input=json.dumps(data) if data is not None else None,
                           capture_output=True, text=True, timeout=20)
        if success:
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue(json.loads(r.stdout)["ok"])
        else:
            self.assertNotEqual(r.returncode, 0)
        return r

    def client(self, who):
        c = Client(local_account=(self.project, who, self.base))
        self.clients.append(c)
        return c

    def approved(self, content="Scoped synthetic rules.\nReview the exact candidate.", revision=None, request='3cfaee44-c14d-4201-bfc8-69e1a4c009c9', approval='035ef931-361e-4ebb-a4c2-d643c33675af'):
        self.command("approve-team-rules-local", self.project, self.team_id, data={
            "approval_id": approval, "publisher": self.ids['alice'], "expected_revision": revision,
            "content": content, "owner_decision_ref": 'c7d503b4-b6f1-479a-84d1-cca7987542e6', "expires_at": 4102444800})
        return {**self.ref, "request_id": request, "approval_id": approval, "expected_revision": revision, "content": content}

    def fetch(self, c, **kwargs):
        return c.call("get_team_rules", {**self.ref, "include_content": True, **kwargs})

    def adopt(self, c, fetched):
        return c.call("ack_team_rules", {**self.ref, "revision": fetched["rules"]["revision"],
                       "content_sha256": fetched["rules"]["content_sha256"], "fetch_id": fetched["fetch"]["fetch_id"]})

    def validate(self, name, record):
        path = Path(__file__).resolve().parents[2] / "tests/integration/schemas/rules.schema.json"
        schema = json.loads(path.read_text(encoding="utf-8"))
        Draft202012Validator.check_schema(schema)
        validator = Draft202012Validator({"$defs": schema["$defs"], "$ref": "#/$defs/" + name}, format_checker=FormatChecker())
        self.assertEqual(list(validator.iter_errors(record)), [])

    def test_publish_fetch_adopt_persist_and_schema(self):
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        req = self.approved()
        published = alice.call("publish_team_rules", req)
        self.assertEqual(published["state"], "published")
        self.assertEqual(published["rules"]["content_sha256"], hashlib.sha256(req["content"].encode()).hexdigest())
        self.validate("rules_version", published["rules"])
        self.assertNotIn("content", bob.call("get_team_rules", self.ref)["rules"])
        f = self.fetch(bob)
        self.assertEqual(f["rules"]["content"], req["content"])
        self.validate("rules_version", f["rules"])
        self.validate("rules_fetch", f["fetch"])
        ack = self.adopt(bob, f)
        self.validate("rules_adoption", ack["adoption"])
        self.assertEqual(self.adopt(bob, f)["adoption"], ack["adoption"])
        self.assertFalse(alice.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])
        self.adopt(alice, self.fetch(alice))
        ready = alice.call("get_team_readiness", self.ref)["readiness"]
        self.assertTrue(ready["rules_ready"])
        self.assertEqual(ready["scope"], "rules_adoption")
        self.assertEqual(ready["host_sessions"], "not_assessed")
        self.validate("rules_readiness", ready)
        restarted = self.client(self.ids['bob'])
        self.assertEqual(self.adopt(restarted, self.fetch(restarted))["adoption"], ack["adoption"])
        self.assertEqual(alice.call("publish_team_rules", req)["state"], "existing")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM team_rules_versions").fetchone()[0], 1)

    def test_publication_needs_exact_owner_approval_and_scoped_authority(self):
        alice, bob, eve = self.client(self.ids['alice']), self.client(self.ids['bob']), self.client(self.ids['eve'])
        req = self.approved()
        self.assertEqual(bob.call("publish_team_rules", req)["code"], "unauthorized")
        self.assertEqual(alice.call("publish_team_rules", {**req, "content": "unapproved"})["code"], "approval_required")
        self.assertEqual(alice.call("publish_team_rules", {**req, "approval_id": '01601903-10a1-4c84-a7bd-46377eda54c5'})["code"], "approval_required")
        for tool, args in (("publish_team_rules", req), ("get_team_rules", self.ref),
                           ("ack_team_rules", {**self.ref, "revision": 1, "content_sha256": "a" * 64, "fetch_id": '5b877886-1d69-47c4-a2d0-430d23b1f6b8'}),
                           ("get_team_readiness", self.ref)):
            self.assertEqual(eve.call(tool, args)["code"], "unauthorized")
            self.assertEqual(alice.call(tool, {**args, "project": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})["code"], "unauthorized")
        self.assertEqual(bob.call("get_team_readiness", self.ref)["code"], "unauthorized")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM team_rules_versions").fetchone()[0], 0)

    def test_history_conflicts_and_new_version_invalidate_adoption(self):
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        first = self.approved()
        alice.call("publish_team_rules", first)
        old = self.fetch(bob)
        self.adopt(bob, old)
        second = self.approved("Replacement rules", 1, '9fe81828-d296-4d2a-84f1-b3b65b7a9383', 'd6292ed6-862d-4c8d-8986-d47c1c2dc60b')
        self.assertEqual(alice.call("publish_team_rules", second)["rules"]["revision"], 2)
        self.assertEqual(self.adopt(bob, old)["code"], "stale_rules")
        historical = self.fetch(bob, revision=1)
        self.assertEqual(historical["rules"]["content"], first["content"])
        self.assertEqual(self.adopt(bob, historical)["code"], "stale_rules")
        self.assertEqual(alice.call("publish_team_rules", first)["rules"]["revision"], 1)
        self.assertEqual(alice.call("publish_team_rules", {**second, "request_id": '3cfaee44-c14d-4201-bfc8-69e1a4c009c9'})["code"], "dedupe_conflict")
        self.assertEqual(alice.call("publish_team_rules", {**second, "request_id": '42b1d914-23a4-4f46-87af-976373aca222'})["code"], "revision_conflict")
        self.assertFalse(alice.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])

    def test_full_fetch_evidence_is_bound_to_member_connection_and_current_binding(self):
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        alice.call("publish_team_rules", self.approved())
        metadata = bob.call("get_team_rules", self.ref)
        self.assertIsNone(metadata["fetch"])
        forged = {**self.ref, "revision": 1, "content_sha256": metadata["rules"]["content_sha256"], "fetch_id": '01601903-10a1-4c84-a7bd-46377eda54c5'}
        self.assertEqual(bob.call("ack_team_rules", forged)["code"], "rules_not_fetched")
        af = self.fetch(alice)
        self.assertEqual(self.adopt(bob, af)["code"], "rules_not_fetched")
        bf = self.fetch(bob)
        self.assertEqual(self.adopt(self.client(self.ids['bob']), bf)["code"], "rules_not_fetched")
        self.assertEqual(bob.call("ack_team_rules", {**forged, "fetch_id": bf["fetch"]["fetch_id"], "content_sha256": "0" * 64})["code"], "rules_digest_mismatch")
        self.adopt(bob, bf)
        self.assertEqual(self.adopt(self.client(self.ids['bob']), bf)["code"], "rules_not_fetched")
        self.team["expected_roster_revision"] = 1
        self.team["members"][1]["binding_generation"] = 2
        self.command("configure-team-local", self.project, data=self.team)
        self.assertEqual(self.fetch(bob)["code"], "binding_changed")
        self.assertEqual(self.adopt(bob, bf)["code"], "binding_changed")
        new_bob = self.client(self.ids['bob'])
        self.assertEqual(self.adopt(new_bob, bf)["code"], "rules_not_fetched")
        self.assertEqual(self.adopt(new_bob, self.fetch(new_bob))["adoption"]["binding_generation"], 2)
        self.team["expected_roster_revision"] = 2
        self.team["members"][1]["binding_generation"] = 1
        self.command("configure-team-local", self.project, data=self.team, success=False)

    def test_revocation_expiry_and_credential_rotation_apply_to_all_tools(self):
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        req = self.approved()
        alice.call("publish_team_rules", req)
        self.adopt(alice, self.fetch(alice))
        self.adopt(bob, self.fetch(bob))
        self.assertTrue(alice.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])
        self.command("rotate-local", self.project, self.ids['bob'])
        self.assertEqual(self.fetch(bob)["code"], "unauthorized")
        self.assertFalse(alice.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])
        bob = self.client(self.ids['bob'])
        self.adopt(bob, self.fetch(bob))
        self.assertTrue(alice.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])
        self.command("revoke-local", self.project, self.ids['bob'])
        self.assertEqual(self.fetch(bob)["code"], "unauthorized")
        self.assertFalse(alice.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE participants SET expires_at=0 WHERE id=?", (self.ids["alice"],)); db.commit()
        for tool, args in (("publish_team_rules", req), ("get_team_rules", self.ref),
                           ("get_team_readiness", self.ref),
                           ("ack_team_rules", {**self.ref, "revision": 1, "content_sha256": "0" * 64, "fetch_id": '5b877886-1d69-47c4-a2d0-430d23b1f6b8'})):
            self.assertEqual(alice.call(tool, args)["code"], "unauthorized")

    def test_removed_grants_approval_expiry_and_bounds(self):
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        req = self.approved()
        self.command("revoke-team-rules-approval-local", self.project, self.team_id, '035ef931-361e-4ebb-a4c2-d643c33675af')
        self.assertEqual(alice.call("publish_team_rules", req)["code"], "approval_required")
        req = self.approved(approval='d6292ed6-862d-4c8d-8986-d47c1c2dc60b')
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE team_rules_approvals SET expires_at=0"); db.commit()
        self.assertEqual(alice.call("publish_team_rules", req)["code"], "approval_required")
        req = self.approved(approval='95aa5a59-d5bd-466b-9932-8de77a3abfd2')
        alice.call("publish_team_rules", req)
        self.team["expected_roster_revision"] = 1
        self.team["grants"] = [g for g in self.team["grants"] if g["participant"] != self.ids['bob']]
        self.command("configure-team-local", self.project, data=self.team)
        self.assertEqual(self.fetch(bob)["code"], "unauthorized")
        self.assertEqual(alice.call("publish_team_rules", {**req, "content": '5b877886-1d69-47c4-a2d0-430d23b1f6b8' * 16385})["code"], "invalid_request")
        self.assertEqual(alice.call("get_team_rules", {**self.ref, "revision": 0})["code"], "invalid_request")

    def test_concurrent_identical_and_conflicting_publication_is_atomic(self):
        a, b = self.client(self.ids['alice']), self.client(self.ids['alice'])
        req = self.approved()
        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(c.call, "publish_team_rules", req) for c in (a, b)]
            self.assertEqual(sorted(f.result()["state"] for f in futures), ["existing", "published"])
        one = self.approved("Next A", 1, '0713b417-db63-437b-974b-546e433c8d7c', '605f3da5-5cbb-44c2-961d-0919fad34527')
        two = self.approved("Next B", 1, 'fd137800-23a4-409f-a1d1-0838e1902e7a', 'd4cd96d3-9b93-4517-8e9c-c8e746ff74ce')
        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(c.call, "publish_team_rules", r) for c, r in ((a, one), (b, two))]
            results = [f.result() for f in futures]
        self.assertEqual(sum(v.get("state") == "published" for v in results), 1)
        self.assertEqual(sum(v.get("code") == "revision_conflict" for v in results), 1)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM team_rules_versions").fetchone()[0], 2)

    def test_expired_fetch_optional_member_and_storage_permission_drift(self):
        a, b = self.client(self.ids['alice']), self.client(self.ids['bob'])
        a.call("publish_team_rules", self.approved())
        f = self.fetch(b)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE team_rules_fetches SET expires_at=0"); db.commit()
        self.assertEqual(self.adopt(b, f)["code"], "rules_not_fetched")
        fetched = self.fetch(b)
        adopted = self.adopt(b, fetched)["adoption"]
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE team_rules_fetches SET expires_at=0"); db.commit()
        self.assertEqual(self.adopt(b, fetched)["adoption"], adopted)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("DELETE FROM team_rules_fetches"); db.commit()
        self.assertEqual(self.adopt(b, fetched)["adoption"], adopted)
        self.adopt(a, self.fetch(a))
        self.team["expected_roster_revision"] = 1
        self.team["members"].append({"participant": self.ids['eve'], "required": False, "binding_generation": 1})
        self.command("configure-team-local", self.project, data=self.team)
        self.assertTrue(a.call("get_team_readiness", self.ref)["readiness"]["rules_ready"])
        # Real DACL drift on this owned disposable fixture must fail before opening SQLite.
        from windows_acl import broad_acl
        with broad_acl(self.db):
            self.assertEqual(self.fetch(b)["code"], "storage_failure")

    def test_missing_required_principal_cannot_disappear_from_readiness(self):
        a, b = self.client(self.ids['alice']), self.client(self.ids['bob'])
        a.call("publish_team_rules", self.approved())
        self.adopt(a, self.fetch(a))
        self.adopt(b, self.fetch(b))
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("DELETE FROM participants WHERE id=?", (self.ids["bob"],)); db.commit()
        result = a.call("get_team_readiness", self.ref)["readiness"]
        self.assertFalse(result["rules_ready"])
        self.assertEqual(next(m for m in result["members"] if m["participant_agent_id"] == self.ids['bob'])["state"], "blocked")

    def test_previous_mailbox_schema_is_rejected_at_startup_and_owner_commands(self):
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("PRAGMA user_version=3")
        self.command("serve-local", self.project, self.ids["alice"], success=False)
        self.command("configure-team-local", self.project, data=self.team, success=False)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("PRAGMA user_version").fetchone()[0], 3)


class RulesSchemaTests(unittest.TestCase):
    def test_rules_schema_examples_and_rejected_forged_record(self):
        root = Path(__file__).resolve().parents[2] / "tests/integration"
        schema = json.loads((root / "schemas/rules.schema.json").read_text(encoding="utf-8"))
        Draft202012Validator.check_schema(schema)
        for name in ("rules_version", "rules_fetch", "rules_adoption", "rules_readiness"):
            value = json.loads((root / "fixtures/rules" / (name + ".json")).read_text(encoding="utf-8"))
            validator = Draft202012Validator({"$defs": schema["$defs"], "$ref": "#/$defs/" + name}, format_checker=FormatChecker())
            self.assertEqual(list(validator.iter_errors(value)), [])
            self.assertTrue(list(validator.iter_errors({**value, "contract_version": "0.1"})))
            self.assertTrue(list(validator.iter_errors({**value, "unknown_authority": True})))
            self.assertTrue(list(validator.iter_errors({**value, "project_id": "../bad"})))
            if "content_sha256" in value:
                self.assertTrue(list(validator.iter_errors({**value, "content_sha256": value["content_sha256"] + "\n"})))
            if "fetch_id" in value:
                self.assertTrue(list(validator.iter_errors({**value, "fetch_id": value["fetch_id"] + "\n"})))


if __name__ == "__main__":
    unittest.main()
