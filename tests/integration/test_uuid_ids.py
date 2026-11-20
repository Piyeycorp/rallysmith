"""UUID generation and rejection through the real MCP interfaces."""
from contextlib import closing
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
import uuid

from test_shared_mailer import Client, EXE, LocalMailbox
from test_desktop_binding import DesktopClient


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows build")
class UuidIdentityTests(unittest.TestCase):
    def assert_uuid(self, value, version=None):
        parsed = uuid.UUID(value)
        self.assertEqual(str(parsed), value)
        self.assertIn(parsed.version, (4, 8))
        if version is not None:
            self.assertEqual(parsed.version, version)

    def test_both_desktop_hosts_generate_ids_before_project_creation(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-uuid-") as temp:
            root = Path(temp)
            seen = set()
            for provider in ("codex", "claude"):
                host = str(uuid.uuid4())
                with closing(Client(desktop_join=(provider, root, root, host if provider == "claude" else None),
                                    client_name="codex-mcp-client" if provider == "codex" else "claude-code")) as raw:
                    tools = raw.request("tools/list", {})["tools"]
                    self.assertIn("generate_ids", {t["name"] for t in tools})
                    client = DesktopClient(raw, {"threadId": host} if provider == "codex" else None)
                    for count in (1, 32):
                        result = client.call("generate_ids", {"count": count})
                        self.assertTrue(result["ok"], result)
                        self.assertEqual(len(result["ids"]), count)
                        for value in result["ids"]:
                            self.assert_uuid(value, 4)
                            self.assertNotIn(value, seen)
                            seen.add(value)
                    for count in (0, 33):
                        self.assertEqual(client.call("generate_ids", {"count": count})["code"], "invalid_request")
            self.assertFalse((root / "Rallysmith/rallysmith.sqlite").exists())

    def test_legacy_message_artifact_and_reference_ids_are_rejected_without_writes(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-uuid-") as temp:
            mailbox = LocalMailbox(Path(temp), {"project_name": "Readable project", "participant_names": ["Sender", "Recipient"],
                "grants": [{"principal": "Sender", "peer": "Recipient", "action": action} for action in ("send", "artifact_write")]})
            self.assert_uuid(mailbox.project, 4)
            for participant in mailbox.ids.values():
                self.assert_uuid(participant, 4)
            with closing(mailbox.client(mailbox.ids["Sender"])) as client:
                values = client.call("generate_ids", {"count": 4})["ids"]
                message = {"project": mailbox.project, "sender": mailbox.ids["Sender"], "recipient": mailbox.ids["Recipient"],
                    "message_id": values[0], "dedupe_key": values[1], "data_class": "synthetic", "body": "Readable message"}
                for field in ("message_id", "dedupe_key", "correlation_id", "reply_to_message_id"):
                    self.assertEqual(client.call("send_message", {**message, field: "message-hello-mwbn0377-qtdf9sc3"})["code"], "invalid_request")
                self.assertEqual(client.call("send_message", {**message, "artifact_ids": ["artifact-hello-mwbn0377-qtdf9sc3"]})["code"], "invalid_request")
                artifact = {"project": mailbox.project, "artifact_id": values[2], "recipient": mailbox.ids["Recipient"],
                    "candidate": "revision-1", "artifact_type": "evidence", "content_hex": "6869"}
                for malformed in ("artifact-hello-mwbn0377-qtdf9sc3", values[2].upper(), "00000000-0000-0000-0000-000000000000"):
                    self.assertEqual(client.call("put_artifact", {**artifact, "artifact_id": malformed})["code"], "invalid_request")
                with closing(sqlite3.connect(mailbox.db)) as db:
                    for table in ("messages", "send_outbox", "artifacts"):
                        self.assertEqual(db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0], 0)
                self.assertEqual(client.call("put_artifact", artifact)["state"], "stored")
                self.assertEqual(client.call("send_message", message)["state"], "stored")
                self.assertEqual(client.call("send_message", message)["state"], "existing")
