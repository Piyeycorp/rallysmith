"""Native POSIX mailbox checks. Run with a Linux/macOS executable, never a Windows shim."""
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import stat
import subprocess
import tempfile
import unittest
import uuid

from test_shared_mailer import Client, EXE


@unittest.skipUnless(os.name == "posix" and EXE.is_file(), "requires native POSIX executable")
class PosixRuntimeTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="rallysmith-posix-")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name).resolve()
        self.home = self.base / "home"
        self.home.mkdir(mode=0o700)
        self.app = self.base / "data" / "Rallysmith"
        self.env = {key: value for key, value in os.environ.items()
                    if key not in {"LOCALAPPDATA", "APPDATA", "RALLYSMITH_DATA_DIR", "RALLYSMITH_MCP_LOG", "XDG_DATA_HOME"}}
        self.env.update(HOME=str(self.home), RALLYSMITH_DATA_DIR=str(self.app))
        self.config = {"project_name": "POSIX café project", "participant_names": ["Alice", "Bob"], "grants": [
            {"principal": who, "peer": peer, "action": action} for who, peer, action in (
                ("Alice", "Bob", "send"), ("Alice", "Bob", "artifact_write"),
                ("Bob", "Alice", "read"), ("Bob", "Alice", "receipt"),
                ("Bob", "Alice", "ack"), ("Bob", "Alice", "artifact_read"))]}

    def command(self, *args, data=None, env=None):
        return subprocess.run([str(EXE), *args], input=None if data is None else json.dumps(data),
                              capture_output=True, text=True, encoding="utf8", timeout=20, env=env or self.env)

    def initialize(self, *, env=None, name=None):
        config = {**self.config, **({"project_name": name} if name else {})}
        result = self.command("init-local", data=config, env=env)
        self.assertEqual(result.returncode, 0, result.stderr)
        receipt = json.loads(result.stdout)
        return receipt["project_id"], {row["display_name"]: row["participant_id"] for row in receipt["participants"]}

    def client(self, project, participant):
        return Client(local_account=(project, participant, self.app.parent), host_env=self.env)

    def test_default_data_root_uses_platform_convention_and_private_modes(self):
        env = {key: value for key, value in self.env.items() if key != "RALLYSMITH_DATA_DIR"}
        env["XDG_DATA_HOME"] = str(self.home / "xdg-data")
        project, participants = self.initialize(env=env)
        import sys
        expected = (self.home / "Library/Application Support/Rallysmith" if sys.platform == "darwin"
                    else self.home / "xdg-data/Rallysmith")
        self.assertTrue((expected / "rallysmith.sqlite").is_file())
        self.assertFalse(self.app.exists())
        for entry in expected.rglob("*"):
            self.assertEqual(stat.S_IMODE(entry.stat().st_mode), 0o700 if entry.is_dir() else 0o600, str(entry))
        self.assertEqual(stat.S_IMODE(expected.stat().st_mode), 0o700)
        self.assertTrue((expected / f"mailboxes/{project}/credentials/{participants['Bob']}.token").is_file())

    def test_explicit_data_root_keeps_existing_projects_and_owner_files(self):
        first, _ = self.initialize()
        sentinel = self.app / "owner-note"
        sentinel.write_bytes(b"preserve this owner data")
        sentinel.chmod(0o600)
        second, _ = self.initialize(name="Second POSIX project")
        with closing(sqlite3.connect(self.app / "rallysmith.sqlite")) as database:
            self.assertEqual({row[0] for row in database.execute("SELECT DISTINCT project FROM participants")}, {first, second})
        self.assertEqual(sentinel.read_bytes(), b"preserve this owner data")

    def test_unsafe_existing_permissions_fail_without_silent_repair(self):
        self.initialize()
        self.app.chmod(0o750)
        try:
            result = self.command("init-local", data=self.config)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(stat.S_IMODE(self.app.stat().st_mode), 0o750)
        finally:
            self.app.chmod(0o700)

    def test_symlink_data_root_does_not_initialize_its_target(self):
        target = self.base / "existing-owner-directory"
        target.mkdir(mode=0o700)
        marker = target / "owner-data"
        marker.write_bytes(b"unchanged")
        link = self.base / "linked-root"
        link.symlink_to(target, target_is_directory=True)
        result = self.command("init-local", data=self.config, env={**self.env, "RALLYSMITH_DATA_DIR": str(link)})
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual({entry.name for entry in target.iterdir()}, {"owner-data"})
        self.assertEqual(marker.read_bytes(), b"unchanged")

    def test_linked_parent_does_not_create_missing_descendants(self):
        target = self.base / "parent-target"
        target.mkdir(mode=0o700)
        linked = self.base / "linked-parent"
        linked.symlink_to(target, target_is_directory=True)
        result = self.command("init-local", data=self.config,
                              env={**self.env, "RALLYSMITH_DATA_DIR": str(linked / "missing" / "Rallysmith")})
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(target.iterdir()), [])

    def test_writable_parent_fails_before_creating_data_root(self):
        unsafe = self.base / "shared-parent"
        unsafe.mkdir(mode=0o700)
        unsafe.chmod(0o777)
        try:
            result = self.command("init-local", data=self.config,
                                  env={**self.env, "RALLYSMITH_DATA_DIR": str(unsafe / "missing" / "Rallysmith")})
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(list(unsafe.iterdir()), [])
            self.assertEqual(stat.S_IMODE(unsafe.stat().st_mode), 0o777)
        finally:
            unsafe.chmod(0o700)

    def test_messages_artifacts_and_acknowledgments_survive_reconnect(self):
        project, participants = self.initialize()
        artifact_id, message_id, dedupe = [str(uuid.uuid4()) for _ in range(3)]
        payload = "POSIX café → 🦆\n".encode()
        message = dict(project=project, sender=participants["Alice"], recipient=participants["Bob"],
                       message_id=message_id, dedupe_key=dedupe, body="native POSIX message")
        with closing(self.client(project, participants["Alice"])) as sender:
            stored = sender.call("put_artifact", dict(project=project, artifact_id=artifact_id, recipient=participants["Bob"],
                                 candidate="candidate-one", artifact_type="evidence", content_hex=payload.hex()))
            self.assertEqual(stored["state"], "stored")
            self.assertEqual(sender.call("send_message", message)["state"], "stored")
        with closing(self.client(project, participants["Alice"])) as sender:
            self.assertEqual(sender.call("send_message", message)["state"], "existing")
        reference = dict(project=project, message_id=message_id)
        with closing(self.client(project, participants["Bob"])) as recipient:
            self.assertEqual(recipient.call("read_message", reference)["body"], message["body"])
            artifact = recipient.call("get_artifact", dict(project=project, artifact_id=artifact_id))
            self.assertEqual(bytes.fromhex(artifact["content_hex"]), payload)
            self.assertEqual(artifact["artifact"]["content_sha256"], hashlib.sha256(payload).hexdigest())
            self.assertTrue(recipient.call("mark_received", reference)["ok"])
            self.assertTrue(recipient.call("ack_message", reference)["ok"])
        with closing(sqlite3.connect(self.app / "rallysmith.sqlite")) as database:
            self.assertEqual(database.execute("SELECT COUNT(*),COUNT(receipt_at),COUNT(ack_at) FROM messages").fetchone(), (1, 1, 1))

    def test_project_restore_preserves_other_projects_in_destination(self):
        project, participants = self.initialize()
        result = self.command("backup-local", project, "snapshot")
        self.assertEqual(result.returncode, 0, result.stderr)
        destination = self.base / "recovery"
        destination.mkdir(mode=0o700)
        env = {**self.env, "RALLYSMITH_DATA_DIR": str(destination / "Rallysmith")}
        other, _ = self.initialize(env=env, name="Unrelated destination project")
        before = (self.app / f"mailboxes/{project}/credentials/{participants['Bob']}.token").read_bytes()
        restored = self.command("restore-local", project, "snapshot", str(destination), participants["Bob"])
        self.assertEqual(restored.returncode, 0, restored.stderr)
        with closing(sqlite3.connect(destination / "Rallysmith/rallysmith.sqlite")) as database:
            self.assertEqual({row[0] for row in database.execute("SELECT DISTINCT project FROM participants")}, {project, other})
        token = destination / f"Rallysmith/mailboxes/{project}/credentials/{participants['Bob']}.token"
        self.assertNotEqual(token.read_bytes(), before)
        self.assertEqual(stat.S_IMODE(token.stat().st_mode), 0o600)
