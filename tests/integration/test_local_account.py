"""Isolated Windows local-account mode tests; no host settings or accounts are changed."""
from contextlib import closing
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import queue
import threading
import tomllib
import unittest
import uuid

from test_shared_mailer import Client, EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires the Windows pilot build")
class LocalAccountTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="rallysmith-local-")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.env = {**os.environ, "LOCALAPPDATA": str(self.base)}
        self.config = {"project_name": "Mailbox Test", "participant_names": ["alice", "bob", "eve"],
                       "grants": [{"principal": a, "peer": b, "action": op} for a,b,op in (
                           ("alice", "bob", "send"), ("alice", "bob", "artifact_write"),
                           ("bob", "alice", "read"), ("bob", "alice", "artifact_read"),
                           ("bob", "alice", "receipt"), ("bob", "alice", "ack"))]}

    def command(self, *args, data=None):
        return subprocess.run([str(EXE), *args], env=self.env, input=json.dumps(data) if data is not None else None,
                              capture_output=True, text=True, timeout=20)

    def initialize(self):
        result = self.command("init-local", data=self.config)
        self.assertEqual(result.returncode, 0, result.stderr)
        setup = json.loads(result.stdout)
        self.assertEqual(setup["state"], "initialized")
        self.project = setup["project_id"]
        self.ids = {p["display_name"]: p["participant_id"] for p in setup["participants"]}
        self.dir = self.base / "Rallysmith/mailboxes" / self.project
        self.db = self.base / "Rallysmith/rallysmith.sqlite"
        return result

    def client(self, participant):
        return Client(local_account=(self.project, participant, self.base))

    def message(self):
        return {"project": self.project, "sender": self.ids["alice"], "recipient": self.ids["bob"], "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13',
                "data_class": "synthetic", "destination": "pilot-mailbox", "body": "private synthetic test"}

    def test_roster_scope_and_old_join_command_rejection(self):
        self.initialize()

        def roster(manager, member):
            return {"team_name": "Original Team", "manager": manager, "expected_roster_revision": None,
                    "members": [{"participant": who, "required": True, "binding_generation": 1}
                                for who in (manager, member)], "grants": []}

        alice, bob, eve = (self.ids[name] for name in ("alice", "bob", "eve"))
        initial = roster(alice, bob)
        forbidden = {key: value for key, value in initial.items() if key != "team_name"}
        self.assertNotEqual(self.command("configure-team-local", self.project,
                                        data={**forbidden, "team": "chosen-id"}).returncode, 0)
        configured = self.command("configure-team-local", self.project, data=initial)
        self.assertEqual(configured.returncode, 0, configured.stderr)
        team = json.loads(configured.stdout)["team"]
        self.assertEqual(str(uuid.UUID(team)), team)
        self.assertNotEqual(self.command("issue-manager-code-local", self.project, bob).returncode, 0)
        self.assertNotEqual(self.command("issue-manager-code-local", self.project, alice).returncode, 0)
        self.assertNotEqual(self.command("join-manager-team-local", data={}).returncode, 0)
        other = self.command("init-local", data=self.config)
        self.assertEqual(other.returncode, 0, other.stderr)
        second = json.loads(other.stdout)
        self.assertNotEqual(second["project_id"], self.project)
        self.assertTrue(set(self.ids.values()).isdisjoint(p["participant_id"] for p in second["participants"]))
        self.assertNotEqual(self.command("configure-team-local", second["project_id"], data=roster(alice, eve)).returncode, 0)
        self.assertNotEqual(self.command("configure-team-local", self.project,
                                        data={**roster(eve, bob), "team_name": "Another team"}).returncode, 0)

    def test_restore_rejects_old_schema_before_staging(self):
        self.initialize()
        backup = self.command("backup-local", self.project, "old")
        self.assertEqual(backup.returncode, 0, backup.stderr)
        archive = self.base / f"Rallysmith/backups/{self.project}/old/mail.sqlite"
        with closing(sqlite3.connect(archive)) as conn:
            conn.execute("PRAGMA user_version=0")
        target = self.base / "recovery"
        target.mkdir()
        restored = self.command("restore-local", self.project, "old", str(target), self.ids['bob'])
        self.assertNotEqual(restored.returncode, 0)
        self.assertIn("unsupported backup schema version", restored.stderr)
        self.assertEqual(list(target.iterdir()), [])

    def test_restore_rejects_future_schema_before_staging(self):
        self.initialize()
        backup = self.command("backup-local", self.project, "future")
        self.assertEqual(backup.returncode, 0, backup.stderr)
        archive = self.base / f"Rallysmith/backups/{self.project}/future/mail.sqlite"
        with closing(sqlite3.connect(archive)) as conn:
            conn.execute("PRAGMA user_version=99")
        target = self.base / "recovery"
        target.mkdir()
        restored = self.command("restore-local", self.project, "future", str(target), self.ids['bob'])
        self.assertNotEqual(restored.returncode, 0)
        self.assertIn("unsupported backup schema version", restored.stderr)
        self.assertEqual(list(target.iterdir()), [])

    def test_durable_backup_restores_data_with_explicit_fresh_credentials(self):
        self.initialize()
        token = (self.dir / f"credentials/{self.ids['bob']}.token").read_text()
        with closing(self.client(self.ids['alice'])) as alice:
            artifact = {"project": self.project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e', "recipient": self.ids['bob'],
                        "candidate": "test", "artifact_type": "evidence", "content_hex": "00ff"}
            self.assertTrue(alice.call("put_artifact", artifact)["ok"])
            self.assertEqual(alice.call("send_message", self.message())["state"], "stored")
        self.assertEqual(self.command("revoke-local", self.project, self.ids['eve']).returncode, 0)
        pending = {**self.message(), "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6'}
        with closing(Client(checkpoint="send-after-intent",
                            local_account=(self.project, self.ids['alice'], self.base))) as sender:
            sender.kill_at_checkpoint("send_message", pending, "send-after-intent")
        backup = self.command("backup-local", self.project, "first")
        self.assertEqual(backup.returncode, 0, backup.stderr)
        self.assertNotEqual(self.command("backup-local", self.project, "first").returncode, 0)
        target = self.base / "recovery"
        target.mkdir()
        rejected = self.command("restore-local", self.project, "first", str(target), self.ids['eve'])
        self.assertNotEqual(rejected.returncode, 0)
        restored = self.command("restore-local", self.project, "first", str(target), self.ids['alice'], self.ids['bob'])
        self.assertEqual(restored.returncode, 0, restored.stderr)
        recovered = target / f"Rallysmith/mailboxes/{self.project}"
        self.assertNotEqual((recovered / f"credentials/{self.ids['bob']}.token").read_text(), token)
        self.assertFalse((recovered / f"credentials/{self.ids['eve']}.token").exists())
        with closing(Client(local_account=(self.project, self.ids['alice'], target))) as alice:
            self.assertEqual(alice.call("send_message", pending)["code"], "send_cancelled")
        with closing(Client(local_account=(self.project, self.ids['bob'], target))) as bob:
            result = bob.call("read_message", {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})
            self.assertEqual(result["body"], self.message()["body"])
            result = bob.call("get_artifact", {"project": self.project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e'})
            self.assertEqual(result["content_hex"], "00ff")
        self.assertNotEqual(self.command("restore-local", self.project, "first", str(target), self.ids['bob']).returncode, 0)

    def test_shared_database_project_backup_and_restore_preserve_other_projects(self):
        self.initialize()
        second = self.command("init-local", data=self.config)
        self.assertEqual(second.returncode, 0, second.stderr)
        other = json.loads(second.stdout)
        other_ids = {p["display_name"]: p["participant_id"] for p in other["participants"]}
        self.assertNotEqual(other["project_id"], self.project)
        with closing(self.client(self.ids["alice"])) as sender:
            self.assertEqual(sender.call("send_message", self.message())["state"], "stored")
        other_message = {**self.message(), "project": other["project_id"], "sender": other_ids["alice"],
                         "recipient": other_ids["bob"], "body": "private unrelated project payload"}
        with closing(Client(local_account=(other["project_id"], other_ids["alice"], self.base))) as sender:
            self.assertEqual(sender.call("send_message", other_message)["state"], "stored")
        self.assertEqual(len(list((self.base / "Rallysmith").rglob("rallysmith.sqlite"))), 1)
        self.assertFalse(list((self.base / "Rallysmith/mailboxes").rglob("mail.sqlite")))
        with closing(sqlite3.connect(self.base / "Rallysmith/rallysmith.sqlite")) as db:
            db.executemany("INSERT INTO workspace_archives VALUES (?, '')",
                           [(self.project,), (other["project_id"],)])
            db.commit()
        backup = self.command("backup-local", self.project, "one-project")
        self.assertEqual(backup.returncode, 0, backup.stderr)
        archive = self.base / f"Rallysmith/backups/{self.project}/one-project/mail.sqlite"
        with closing(sqlite3.connect(archive)) as db:
            self.assertEqual(db.execute("SELECT DISTINCT project FROM participants").fetchall(), [(self.project,)])
            self.assertEqual(db.execute("SELECT body FROM messages").fetchall(), [(self.message()["body"],)])
            self.assertEqual(db.execute("SELECT project,team FROM workspace_archives").fetchall(), [(self.project, "")])
        self.assertNotIn(other_message["body"].encode(), archive.read_bytes())

        target = self.base / "recovery"
        target.mkdir()
        env = {**self.env, "LOCALAPPDATA": str(target)}
        target_init = subprocess.run([str(EXE), "init-local"], env=env, input=json.dumps(self.config),
                                     capture_output=True, text=True, timeout=20)
        self.assertEqual(target_init.returncode, 0, target_init.stderr)
        unaffected = json.loads(target_init.stdout)
        unaffected_ids = {p["display_name"]: p["participant_id"] for p in unaffected["participants"]}
        unaffected_message = {**self.message(), "project": unaffected["project_id"],
                              "sender": unaffected_ids["alice"], "recipient": unaffected_ids["bob"],
                              "body": "existing recovery project"}
        with closing(Client(local_account=(unaffected["project_id"], unaffected_ids["alice"], target))) as sender:
            self.assertEqual(sender.call("send_message", unaffected_message)["state"], "stored")
        token_path = target / "Rallysmith/mailboxes" / unaffected["project_id"] / "credentials" / f'{unaffected_ids["bob"]}.token'
        token_before = token_path.read_text()
        restored = self.command("restore-local", self.project, "one-project", str(target), self.ids["bob"])
        self.assertEqual(restored.returncode, 0, restored.stderr)
        with closing(Client(local_account=(self.project, self.ids["bob"], target))) as recipient:
            self.assertEqual(recipient.call("read_message", {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["body"],
                             self.message()["body"])
        with closing(Client(local_account=(unaffected["project_id"], unaffected_ids["bob"], target))) as recipient:
            self.assertEqual(recipient.call("read_message", {"project": unaffected["project_id"], "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["body"],
                             unaffected_message["body"])
        self.assertEqual(token_path.read_text(), token_before)
        with closing(sqlite3.connect(target / "Rallysmith/rallysmith.sqlite")) as db:
            self.assertEqual({r[0] for r in db.execute("SELECT DISTINCT project FROM participants")},
                             {self.project, unaffected["project_id"]})
            self.assertEqual(db.execute("SELECT project,team FROM workspace_archives").fetchall(), [(self.project, "")])

    def test_restore_after_commit_recovers_staged_credentials_without_replaying(self):
        self.initialize()
        with closing(self.client(self.ids["alice"])) as sender:
            self.assertEqual(sender.call("send_message", self.message())["state"], "stored")
        backup = self.command("backup-local", self.project, "commit-crash")
        self.assertEqual(backup.returncode, 0, backup.stderr)
        target = self.base / "recovery"
        target.mkdir()
        args = ("restore-local", self.project, "commit-crash", str(target), self.ids["bob"])
        with subprocess.Popen([str(EXE), *args], env={**self.env, "RALLYSMITH_PILOT_CHECKPOINT": "local-restore-after-commit"},
                              stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True) as proc:
            try:
                with self.assertRaises(subprocess.TimeoutExpired):
                    proc.communicate(timeout=4)
            finally:
                proc.kill()
                _, stderr = proc.communicate(timeout=10)
        self.assertIn("CHECKPOINT:local-restore-after-commit", stderr)
        staged = target / f"Rallysmith/mailboxes/.restore-{self.project}"
        final = target / f"Rallysmith/mailboxes/{self.project}"
        self.assertTrue(staged.is_dir())
        self.assertFalse(final.exists())
        with closing(sqlite3.connect(target / "Rallysmith/rallysmith.sqlite")) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM messages WHERE project=?", (self.project,)).fetchone()[0], 1)
        result = self.command(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["state"], "already_restored")
        self.assertFalse(staged.exists())
        with closing(Client(local_account=(self.project, self.ids["bob"], target))) as recipient:
            self.assertEqual(recipient.call("read_message", {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["body"],
                             self.message()["body"])
        with closing(sqlite3.connect(target / "Rallysmith/rallysmith.sqlite")) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM messages WHERE project=?", (self.project,)).fetchone()[0], 1)

    def test_restore_checks_roster_conflicts_in_destination_database(self):
        self.initialize()
        roster = {"team_name": "Source", "manager": self.ids["alice"], "expected_roster_revision": None,
                  "members": [{"participant": self.ids[name], "required": True, "binding_generation": 1}
                              for name in ("alice", "bob")], "grants": []}
        configured = self.command("configure-team-local", self.project, data=roster)
        self.assertEqual(configured.returncode, 0, configured.stderr)
        backup = self.command("backup-local", self.project, 'e2028c7f-997f-4a1b-b883-8fcf9d8dfb58')
        self.assertEqual(backup.returncode, 0, backup.stderr)
        target = self.base / "recovery"
        target.mkdir()
        env = {**self.env, "LOCALAPPDATA": str(target)}
        created = subprocess.run([str(EXE), "init-local"], env=env, input=json.dumps(self.config),
                                 capture_output=True, text=True, timeout=20)
        self.assertEqual(created.returncode, 0, created.stderr)
        other = json.loads(created.stdout)
        other_ids = {p["display_name"]: p["participant_id"] for p in other["participants"]}
        target_roster = {**roster, "manager": other_ids["alice"],
                         "members": [{**member, "participant": other_ids[name]}
                                     for member, name in zip(roster["members"], ("alice", "bob"))]}
        configured = subprocess.run([str(EXE), "configure-team-local", other["project_id"]], env=env,
                                    input=json.dumps(target_roster), capture_output=True, text=True, timeout=20)
        self.assertEqual(configured.returncode, 0, configured.stderr)
        target_db = target / "Rallysmith/rallysmith.sqlite"
        with closing(sqlite3.connect(target_db)) as db:
            db.execute("UPDATE team_members SET participant=? WHERE project=? AND participant=?",
                       (self.ids["alice"], other["project_id"], other_ids["alice"]))
            db.commit()
        restored = self.command("restore-local", self.project, 'e2028c7f-997f-4a1b-b883-8fcf9d8dfb58', str(target), self.ids["bob"])
        self.assertNotEqual(restored.returncode, 0)
        self.assertIn(f"participant {self.ids['alice']} already belongs to another team or project", restored.stderr)
        with closing(sqlite3.connect(target_db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM participants WHERE project=?", (self.project,)).fetchone()[0], 0)
    def test_concurrent_project_initialization_keeps_one_consistent_database(self):
        with ThreadPoolExecutor(max_workers=4) as pool:
            attempts = list(pool.map(lambda _: self.command("init-local", data=self.config), range(4)))
        successful = [json.loads(result.stdout) for result in attempts if result.returncode == 0]
        self.assertTrue(successful, [result.stderr for result in attempts])
        for result in attempts:
            if result.returncode:
                self.assertIn("busy", result.stderr)
        with closing(sqlite3.connect(self.base / "Rallysmith/rallysmith.sqlite")) as db:
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchone()[0], "ok")
            self.assertEqual({r[0] for r in db.execute("SELECT DISTINCT project FROM participants")},
                             {result["project_id"] for result in successful})
        for result in successful:
            participant = result["participants"][0]["participant_id"]
            with closing(Client(local_account=(result["project_id"], participant, self.base))) as client:
                self.assertTrue(client.call("list_unread", {"project": result["project_id"], "limit": 1})["ok"])

    def test_restore_rejects_mislabeled_backup_before_creating_destination(self):
        self.initialize()
        result = self.command("backup-local", self.project, "saved")
        self.assertEqual(result.returncode, 0, result.stderr)
        archive = self.base / f"Rallysmith/backups/{self.project}/saved/mail.sqlite"
        with closing(sqlite3.connect(archive)) as conn:
            conn.execute("UPDATE participants SET project='fd8b6c77-3082-448b-9ddc-d8815e08755f'")
            conn.commit()
        target = self.base / "recovery"
        target.mkdir()
        result = self.command("restore-local", self.project, "saved", str(target), self.ids['bob'])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("backup does not belong to the requested project", result.stderr)
        self.assertEqual(list(target.iterdir()), [])
        with closing(self.client(self.ids['alice'])) as alice:
            self.assertEqual(alice.call("send_message", self.message())["state"], "stored")

    def test_backup_scope_failure_and_publish_failure_leave_no_staged_database(self):
        self.initialize()
        second = self.command("init-local", data=self.config)
        self.assertEqual(second.returncode, 0, second.stderr)
        unrelated = json.loads(second.stdout)["project_id"]
        archive = self.base / "Rallysmith/backups" / self.project
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("CREATE TABLE unknown_backup_scope (label TEXT)")
            db.execute("INSERT INTO unknown_backup_scope VALUES (?)", (unrelated,))
            db.commit()
        failed = self.command("backup-local", self.project, "forced-failure")
        self.assertNotEqual(failed.returncode, 0)
        self.assertIn("backup cannot scope table unknown_backup_scope", failed.stderr)
        self.assertFalse(list(archive.glob(".staging-*")))
        self.assertFalse((archive / "forced-failure").exists())
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(DISTINCT project) FROM participants").fetchone()[0], 2)
            db.execute("DROP TABLE unknown_backup_scope")
            db.execute("DROP TABLE IF EXISTS workspace_archives")
            db.execute("CREATE INDEX local_participants_index ON participants(id) "
                       "WHERE project = 'synthetic-local-index-literal'")
            db.commit()
        saved = self.command("backup-local", self.project, "forced-failure")
        self.assertEqual(saved.returncode, 0, saved.stderr)
        published = archive / "forced-failure/mail.sqlite"
        before = published.read_bytes()
        self.assertNotIn(unrelated.encode(), before)
        self.assertNotIn(b"synthetic-local-index-literal", before)
        with closing(sqlite3.connect(published)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM workspace_archives").fetchone()[0], 0)
            self.assertEqual(db.execute("PRAGMA freelist_count").fetchone()[0], 0)
            self.assertIsNone(db.execute(
                "SELECT name FROM sqlite_schema WHERE type='index' AND name='local_participants_index'"
            ).fetchone())
        duplicate = self.command("backup-local", self.project, "forced-failure")
        self.assertNotEqual(duplicate.returncode, 0)
        self.assertFalse(list(archive.glob(".staging-*")))
        self.assertEqual(published.read_bytes(), before)

    def test_backup_invitation_scope_handles_duplicate_issuer_ids(self):
        self.initialize()
        second = self.command("init-local", data=self.config)
        self.assertEqual(second.returncode, 0, second.stderr)
        unrelated = json.loads(second.stdout)["project_id"]
        issuer = self.ids["alice"]
        own_code, other_code, ambiguous_code, legacy_code = (bytes([n]) * 32 for n in range(11, 15))
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("INSERT INTO participants(project,id,verifier) VALUES(?,?,?)",
                       (unrelated, issuer, b"s" * 32))
            db.executemany("INSERT INTO manager_invitation_codes VALUES(?,?,4102444800,NULL)",
                           [(own_code, issuer), (other_code, issuer), (ambiguous_code, issuer),
                            (legacy_code, self.ids["bob"])])
            db.executemany("INSERT INTO manager_invitation_requests VALUES(?,?,?,?)",
                           [(self.project, issuer, "own-request", own_code),
                            (unrelated, issuer, "other-request", other_code)])
            db.executemany("INSERT INTO desktop_join_requests VALUES(?,?,'team','manager','claude','host','workspace')",
                           [(code, b"fixture") for code in (own_code, other_code, ambiguous_code, legacy_code)])
            db.commit()
        saved = self.command("backup-local", self.project, "invite-scope")
        self.assertEqual(saved.returncode, 0, saved.stderr)
        archive = self.base / "Rallysmith/backups" / self.project / "invite-scope/mail.sqlite"
        with closing(sqlite3.connect(archive)) as db:
            for table in ("manager_invitation_codes", "desktop_join_requests"):
                self.assertEqual({row[0] for row in db.execute(f"SELECT verifier FROM {table}")},
                                 {own_code, legacy_code})
        archived_bytes = archive.read_bytes()
        self.assertNotIn(other_code, archived_bytes)
        self.assertNotIn(ambiguous_code, archived_bytes)

    def test_interrupted_backup_and_restore_retry_without_publishing_partial_data(self):
        self.initialize()
        second = self.command("init-local", data=self.config)
        self.assertEqual(second.returncode, 0, second.stderr)
        unrelated = json.loads(second.stdout)["project_id"]
        target = self.base / "recovery"
        target.mkdir()
        archive = self.base / f"Rallysmith/backups/{self.project}"
        recovered = target / "Rallysmith/mailboxes"
        backup = ("backup-local", self.project, "retry")
        restore = ("restore-local", self.project, "retry", str(target), self.ids['bob'])
        with closing(self.client(self.ids['alice'])) as alice:
            self.assertEqual(alice.call("send_message", self.message())["state"], "stored")

        for action, args, parent, final_name in (
            ("backup", backup, archive, "retry"),
            ("restore", restore, recovered, self.project),
        ):
            with self.subTest(action=action):
                checkpoint = f"local-{action}-before-publish"
                with subprocess.Popen(
                    [str(EXE), *args],
                    env={**self.env, "RALLYSMITH_PILOT_CHECKPOINT": checkpoint},
                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                    text=True,
                ) as proc:
                    try:
                        with self.assertRaises(subprocess.TimeoutExpired):
                            proc.communicate(timeout=4)
                        self.assertFalse((parent / final_name).exists())
                        if action == "backup":
                            staged, = parent.glob(".staging-*")
                            self.assertNotIn(unrelated.encode(), (staged / "mail.sqlite").read_bytes())
                            invalid = self.command("restore-local", self.project, staged.name, str(target), self.ids['bob'])
                            self.assertNotEqual(invalid.returncode, 0)
                        else:
                            staged = parent / f".restore-{self.project}"
                            self.assertTrue((staged / "restore.json").is_file())
                            with closing(sqlite3.connect(target / "Rallysmith/rallysmith.sqlite")) as db:
                                self.assertEqual(db.execute("SELECT COUNT(*) FROM participants WHERE project=?", (self.project,)).fetchone()[0], 0)
                    finally:
                        proc.kill()
                        _, stderr = proc.communicate(timeout=10)
                self.assertIn(f"CHECKPOINT:{checkpoint}", stderr)
                retried = self.command(*args)
                self.assertEqual(retried.returncode, 0, retried.stderr)
                if action == "backup":
                    self.assertTrue((parent / final_name / "mail.sqlite").is_file())
                else:
                    self.assertTrue((parent / final_name / "credentials").is_dir())
                with closing(self.client(self.ids['bob'])) as bob:
                    result = bob.call("read_message", {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})
                    self.assertEqual(result["body"], self.message()["body"])
        with closing(Client(local_account=(self.project, self.ids['bob'], target))) as bob:
            result = bob.call("read_message", {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})
            self.assertEqual(result["body"], self.message()["body"])

    def test_lost_recovery_response_preserves_published_output(self):
        self.initialize()
        target = self.base / "recovery"
        target.mkdir()
        with closing(self.client(self.ids['alice'])) as alice:
            self.assertEqual(alice.call("send_message", self.message())["state"], "stored")
        restored = target / f"Rallysmith/mailboxes/{self.project}"
        for action, args, destination in (
            ("backup", ("backup-local", self.project, "saved"), self.base / f"Rallysmith/backups/{self.project}/saved"),
            ("restore", ("restore-local", self.project, "saved", str(target), self.ids['bob']), restored),
        ):
            with self.subTest(action=action):
                checkpoint = f"local-{action}-after-publish"
                with subprocess.Popen(
                    [str(EXE), *args],
                    env={**self.env, "RALLYSMITH_PILOT_CHECKPOINT": checkpoint},
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                ) as proc:
                    try:
                        with self.assertRaises(subprocess.TimeoutExpired):
                            proc.communicate(timeout=4)
                    finally:
                        proc.kill()
                        stdout, stderr = proc.communicate(timeout=10)
                self.assertIn(f"CHECKPOINT:{checkpoint}", stderr)
                self.assertEqual(stdout, "")
                files = {p: p.read_bytes() for p in destination.rglob("*") if p.is_file()}
                if action == "backup":
                    self.assertIn(destination / "mail.sqlite", files)
                    self.assertNotEqual(self.command(*args).returncode, 0)
                else:
                    self.assertIn(destination / "restore.json", files)
                    retry = self.command(*args)
                    self.assertEqual(retry.returncode, 0, retry.stderr)
                    self.assertEqual(json.loads(retry.stdout)["state"], "already_restored")
                self.assertEqual({p: p.read_bytes() for p in files}, files)
        with closing(Client(local_account=(self.project, self.ids['bob'], target))) as bob:
            result = bob.call("read_message", {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})
            self.assertEqual(result["body"], self.message()["body"])

    def test_generated_credentials_permissions_and_live_revocation(self):
        initialized = self.initialize()
        alice_token_path = self.dir / "credentials" / f"{self.ids['alice']}.token"
        alice_token = alice_token_path.read_text()
        self.assertEqual(len(alice_token), 64)
        self.assertNotIn(alice_token, initialized.stdout + initialized.stderr)
        self.assertNotIn(alice_token.encode(), self.db.read_bytes())
        repeated = self.command("init-local", data=self.config)
        self.assertEqual(repeated.returncode, 0, repeated.stderr)
        self.assertNotEqual(json.loads(repeated.stdout)["project_id"], self.project)
        self.assertEqual(alice_token_path.read_text(), alice_token)
        alice, bob, eve = self.client(self.ids['alice']), self.client(self.ids['bob']), self.client(self.ids['eve'])
        try:
            msg = self.message()
            ref = {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
            self.assertEqual(alice.call("send_message", msg)["state"], "stored")
            self.assertEqual(eve.call("send_message", msg)["code"], "unauthorized")
            self.assertEqual(eve.call("read_message", ref)["code"], "not_found_or_unauthorized")
            for name in ("read_message", "mark_received", "ack_message"):
                self.assertEqual(bob.call(name, {**ref, "project": '3c77771d-20d9-4bbd-8984-7461c86a9742'})["code"], "unauthorized")
            self.assertEqual(bob.call("read_message", ref)["content_trust"], "untrusted_peer_content")
            self.assertEqual(bob.call("mark_received", ref)["state"], "received")
            self.assertEqual(bob.call("ack_message", ref)["state"], "acknowledged")
            rotated = self.command("rotate-local", self.project, self.ids['alice'])
            self.assertEqual(rotated.returncode, 0, rotated.stderr)
            replacement = alice_token_path.read_text()
            self.assertNotEqual(alice_token, replacement)
            for secret in (alice_token, replacement):
                self.assertNotIn(secret, rotated.stdout + rotated.stderr)
            self.assertEqual(alice.call("send_message", msg)["code"], "unauthorized")
            restarted = self.client(self.ids['alice'])
            try:
                self.assertEqual(restarted.call("send_message", msg)["state"], "existing")
            finally:
                restarted.close()
            revoked = self.command("revoke-local", self.project, self.ids['bob'])
            self.assertEqual(revoked.returncode, 0, revoked.stderr)
            self.assertEqual(bob.call("read_message", ref)["code"], "unauthorized")
            denied = self.command("serve-local", self.project, self.ids['bob'])
            self.assertNotEqual(denied.returncode, 0)
            self.assertNotIn((self.dir / "credentials" / f"{self.ids['bob']}.token").read_text(), denied.stdout + denied.stderr)
        finally:
            for client in (alice, bob, eve): client.close()

    def test_acl_access_for_unrelated_principals_and_fail_closed_drift(self):
        from windows_acl import access_for_sid, broad_acl
        self.initialize()
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        try:
            msg = self.message()
            self.assertEqual(alice.call("send_message", msg)["state"], "stored")
            with closing(sqlite3.connect(self.db)) as keeper:
                keeper.execute("SELECT COUNT(*) FROM messages").fetchone()
                paths = [self.dir, self.dir / "credentials", self.dir / "credentials" / f"{self.ids['alice']}.token", self.db,
                         Path(str(self.db) + "-wal"), Path(str(self.db) + "-shm")]
                for path in paths:
                    self.assertTrue(path.exists(), str(path))
                    for sid in ("S-1-5-21-987654321-987654322-987654323-1001", "S-1-1-0", "S-1-5-11", "S-1-5-32-545"):
                        with self.subTest(path=path.name, sid=sid):
                            mask, error = access_for_sid(path, sid, 0x50043)
                            self.assertEqual(mask, 0)
                            self.assertEqual(error, 5)
                    self.assertEqual(access_for_sid(path, "S-1-5-18"), (3, 0))
                for path in (self.db, self.dir / "credentials" / f"{self.ids['alice']}.token", self.base):
                    with broad_acl(path):
                        result = alice.request("tools/call", {"name": "send_message", "arguments": msg})
                        self.assertTrue(result["isError"])
                        self.assertEqual(json.loads(result["content"][0]["text"])["code"], "storage_failure")
                        self.assertNotEqual(self.command("serve-local", self.project, self.ids['bob']).returncode, 0)
                self.assertEqual(alice.call("send_message", msg)["state"], "existing")
        finally:
            alice.close()
            bob.close()

    def test_all_tools_reject_wrong_project_and_expired_credentials(self):
        self.initialize()
        alice, bob = self.client(self.ids['alice']), self.client(self.ids['bob'])
        try:
            msg = self.message()
            artifact = {"project": self.project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e', "recipient": self.ids['bob'], "candidate": "rev1",
                        "artifact_type": "evidence", "content_hex": "6869"}
            self.assertEqual(alice.call("put_artifact", artifact)["state"], "stored")
            self.assertEqual(alice.call("send_message", msg)["state"], "stored")
            ref = {"project": self.project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
            operations = [(alice, "put_artifact", artifact), (alice, "send_message", msg),
                          (alice, "check_send_payload", msg), (alice, "get_send_status", {**ref, "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13'}),
                          (alice, "recover_send", {**ref, "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13'}),
                          (alice, "cancel_pending_send", {**ref, "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13'}),
                          (bob, "get_artifact", {"project": self.project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e'}),
                          (bob, "list_unread", {"project": self.project, "limit": 10}),
                          (bob, "read_message", ref), (bob, "mark_received", ref), (bob, "ack_message", ref),
                          (alice, "publish_team_rules", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c', "request_id": 'f328ceb5-d763-44e1-8e56-2b0e30feca17',
                              "approval_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e', "expected_revision": None, "content": "Synthetic rules"}),
                          (bob, "get_team_rules", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (bob, "onboard_team_member", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (alice, "record_desktop_member_launch", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c',
                              "claim_id": "00000000-0000-4000-8000-000000000001",
                              "child_id": "00000000-0000-4000-8000-000000000002"}),
                          (alice, "register_codex_member_chat", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c',
                              "participant": self.ids['bob'], "claim_id": "00000000-0000-4000-8000-000000000001",
                              "thread_id": "00000000-0000-4000-8000-000000000002"}),
                          (bob, "ack_team_rules", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c', "revision": 1,
                              "content_sha256": "0" * 64, "fetch_id": "de656ef2-f0f2-401e-8f7b-27971bdfd46a"}),
                          (alice, "get_team_readiness", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (alice, "get_team_status", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (alice, "request_first_assignment", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (alice, "get_runtime_view", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (alice, "record_team_task", {"project": self.project, "team": '75fecf4a-d455-4f7f-acf3-80c131307c5c', "task_id":'514c5c68-9c1a-4650-87b0-3d29f3cedb8f', "request_id":'96912099-1edb-4968-9003-649ec9935b8a', "title":"Test", "goal":"Synthetic", "owner":self.ids['bob'], "scope":"Test", "acceptance_criteria":["Evidence"]}),
                          (bob, "update_team_task", {"project":self.project, "team":'75fecf4a-d455-4f7f-acf3-80c131307c5c', "task_id":'514c5c68-9c1a-4650-87b0-3d29f3cedb8f', "request_id":'30b0a577-fd5d-4584-8b9c-7a582dcfa46f', "expected_revision":1, "status":"in_progress", "blocker":None, "candidate":None, "evidence":[]}),
                          (alice, "issue_manager_invitation", {"project":self.project, "team":'75fecf4a-d455-4f7f-acf3-80c131307c5c', "request_id":'d07969a2-7379-4d20-aa54-bae80629b434'}),
                          (alice, "create_team_chats", {"project":self.project, "team":'75fecf4a-d455-4f7f-acf3-80c131307c5c'}),
                          (alice, "get_my_identity", {"project":self.project})]
            self.assertEqual(alice.call("get_my_identity", {"project":self.project}),
                             {"ok": False, "code": "chat_not_bound"})
            names = {tool["name"] for tool in alice.request("tools/list", {})["tools"]}
            self.assertEqual(names, {name for _, name, _ in operations} | {"generate_ids"})
            for client, name, args in operations:
                with self.subTest(tool=name, case="project"):
                    result = client.call(name, {**args, "project": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})
                    self.assertEqual(result, {"ok": False, "code": "unauthorized"})
            with closing(sqlite3.connect(self.db)) as conn:
                conn.execute("UPDATE participants SET expires_at=0")
                conn.commit()
            for client, name, args in operations:
                with self.subTest(tool=name, case="expired"):
                    self.assertEqual(client.call(name, args), {"ok": False, "code": "unauthorized"})
        finally:
            alice.close()
            bob.close()

    def test_recovers_pending_rotation_file_state(self):
        self.initialize()
        path = self.dir / "credentials" / f"{self.ids['alice']}.token"
        old = path.read_text()
        self.assertEqual(self.command("rotate-local", self.project, self.ids['alice']).returncode, 0)
        new = path.read_text()
        # Model a committed rotation whose final credential-file rename did not finish.
        pending = path.with_suffix(".next-token")
        pending.write_text(new)
        path.write_text(old)
        recovered = self.client(self.ids['alice'])
        try:
            self.assertEqual(recovered.call("send_message", self.message())["state"], "stored")
            self.assertEqual(path.read_text(), new)
            self.assertFalse(pending.exists())
        finally:
            recovered.close()

    def test_rotation_recovers_private_truncated_precommit_pending_file(self):
        self.initialize()
        path = self.dir / "credentials" / f"{self.ids['alice']}.token"
        original = path.read_text()
        pending = path.with_suffix(".next-token")
        pending.write_text("incomplete")
        with closing(sqlite3.connect(self.db)) as conn:
            conn.execute("UPDATE participants SET expires_at=0 WHERE id=?", (self.ids["alice"],))
            conn.commit()
        denied = self.command("rotate-local", self.project, self.ids['alice'])
        self.assertNotEqual(denied.returncode, 0)
        self.assertEqual(pending.read_text(), "incomplete")
        self.assertEqual(path.read_text(), original)
        with closing(sqlite3.connect(self.db)) as conn:
            conn.execute("UPDATE participants SET expires_at=4102444800 WHERE id=?", (self.ids["alice"],))
            conn.commit()
        result = self.command("rotate-local", self.project, self.ids['alice'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotEqual(path.read_text(), original)
        self.assertFalse(pending.exists())
        active = self.client(self.ids['alice'])
        try:
            self.assertEqual(active.call("send_message", self.message())["state"], "stored")
        finally:
            active.close()

    def test_committed_rotation_serializes_recovery_and_other_credential_commands(self):
        self.initialize()
        path = self.dir / "credentials" / f"{self.ids['alice']}.token"
        original = path.read_text()
        proc = subprocess.Popen([str(EXE), "rotate-local", self.project, self.ids['alice']],
                                env={**self.env, "RALLYSMITH_PILOT_CHECKPOINT": "local-rotation-after-commit"},
                                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        lines = queue.Queue()
        def read_errors():
            for line in proc.stderr:
                lines.put(line.strip())
            lines.put(None)
        reader = threading.Thread(target=read_errors, daemon=True)
        reader.start()
        try:
            self.assertEqual(lines.get(timeout=15), "CHECKPOINT:local-rotation-after-commit")
            for command in ("serve-local", "rotate-local", "revoke-local"):
                result = self.command(command, self.project, self.ids['alice'])
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("local credential operation busy", result.stderr)
            self.assertEqual(path.read_text(), original)
            self.assertTrue(path.with_suffix(".next-token").exists())
        finally:
            if proc.poll() is None: proc.kill()
            proc.wait(timeout=10)
            reader.join(timeout=5)
            proc.stderr.close()
        recovered = self.client(self.ids['alice'])
        try:
            self.assertEqual(recovered.call("send_message", self.message())["state"], "stored")
            self.assertNotEqual(path.read_text(), original)
            self.assertFalse(path.with_suffix(".next-token").exists())
            with closing(sqlite3.connect(self.db)) as conn:
                self.assertEqual(conn.execute("SELECT generation FROM participants WHERE id=?", (self.ids["alice"],)).fetchone()[0], 2)
        finally:
            recovered.close()

    def test_rejects_broad_storage_and_invalid_setup_before_provisioning(self):
        from windows_acl import broad_acl
        app = self.base / "Rallysmith"
        app.mkdir()
        with broad_acl(app):
            self.assertNotEqual(self.command("init-local", data=self.config).returncode, 0)
            self.assertEqual(list(app.iterdir()), [])
        for changes in ({"project": "chosen-id"}, {"participants": ["chosen-id"]},
                        {"project_name": " "}, {"participant_names": ["alice", " ALICE "]},
                        {"grants": self.config["grants"] * 2},
                        {"grants": [{"principal": 'unknown', "peer": "bob", "action": "read"}]}):
            with self.subTest(changes=changes):
                self.assertNotEqual(self.command("init-local", data={**self.config, **changes}).returncode, 0)
                self.assertEqual(list(app.iterdir()), [])
        (self.base / ".git").mkdir()
        self.assertNotEqual(self.command("init-local", data=self.config).returncode, 0)
        self.assertEqual(list(app.iterdir()), [])

    def test_local_host_examples_select_participants_without_secrets(self):
        root = Path(__file__).resolve().parents[2] / "examples" / "shared-mailer"
        with (root / "codex-local.toml").open("rb") as stream:
            codex = tomllib.load(stream)["mcp_servers"]["rallysmith_local"]
        claude = json.loads((root / "claude-local.json").read_text())["mcpServers"]["rallysmith_local"]
        for entry, provider in ((codex, "codex"), (claude, "claude")):
            self.assertEqual(set(entry), {"command", "args"})
            self.assertEqual(entry["command"], "rallysmith")
            self.assertEqual(entry["args"], [provider])


if __name__ == "__main__":
    unittest.main()
