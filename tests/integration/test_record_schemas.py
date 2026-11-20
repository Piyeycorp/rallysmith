"""Structural checks only; these do not implement broker semantics."""
import copy
import datetime
import json
import subprocess
import tempfile
import pathlib
import re
import unittest

from jsonschema import Draft202012Validator, FormatChecker
from test_shared_mailer import EXE, LocalMailbox

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCHEMA = json.loads((ROOT / "tests/integration/schemas/messages.schema.json").read_text(encoding="utf-8"))
FORMATS = FormatChecker()


@FORMATS.checks("date-time")
def is_timestamp(value):
    if not isinstance(value, str):
        return True  # The schema's type check handles non-strings.
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:Z|[+-](?:[01]\d|2[0-3]):[0-5]\d)", value):
        return False
    try:
        datetime.datetime.fromisoformat(value.replace("Z", "+00:00"))
        return True
    except ValueError:
        return False


def validate(name, value):
    schema = {"$schema": SCHEMA["$schema"], "$defs": SCHEMA["$defs"], "$ref": f"#/$defs/{name}"}
    return list(Draft202012Validator(schema, format_checker=FORMATS).iter_errors(value))


class RecordSchemaTests(unittest.TestCase):
    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to validate generated records")
    def test_generated_message_artifact_and_acknowledgment(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-schema-") as temp:
            config = {"project_name": "schema-test", "participant_names": ["alice", "bob"],
                      "grants": [{"principal": principal, "peer": peer, "action": action} for principal, peer, action in (
                          ("alice", "bob", "send"), ("alice", "bob", "artifact_write"),
                          ("bob", "alice", "read"), ("bob", "alice", "artifact_read"), ("bob", "alice", "ack"))]}
            mailbox = LocalMailbox(pathlib.Path(temp), config)
            project = mailbox.project
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]

            clients = []
            try:
                clients.append(mailbox.client(alice_id))
                clients.append(mailbox.client(bob_id))
                sender, recipient = clients
                artifact = {"project": project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e', "recipient": bob_id, "candidate": "rev1",
                            "artifact_type": "evidence", "content_hex": "6869"}
                self.assertEqual(sender.call("put_artifact", artifact)["state"], "stored")
                message = {"project": project, "sender": alice_id, "recipient": bob_id, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a',
                           "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic", "destination": "pilot-mailbox", "body": "Review",
                           "correlation_id": '0449e522-271b-451a-b76e-c25ed4031b14', "kind": "handoff", "preview": "Review", "artifact_ids": ['b3106a11-0f15-4f44-ad68-3f60f809cc4e']}
                self.assertEqual(sender.call("send_message", message)["state"], "stored")
                ref = {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
                records = {"message": recipient.call("read_message", ref)["message"],
                           "artifact": recipient.call("get_artifact", {"project": project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e'})["artifact"],
                           "acknowledgment": recipient.call("ack_message", ref)["acknowledgment"]}
                for name, record in records.items():
                    with self.subTest(name=name):
                        self.assertEqual([], validate(name, record))
            finally:
                for client in clients:
                    client.close()

    def test_schema_and_examples(self):
        Draft202012Validator.check_schema(SCHEMA)
        for name in ("overlay", "artifact", "message", "observation", "acknowledgment"):
            with self.subTest(name=name):
                record = json.loads((ROOT / f"examples/{name}.json").read_text(encoding="utf-8"))
                self.assertEqual([], validate(name, record))

    def test_message_requires_dedupe_and_valid_timestamp(self):
        message = json.loads((ROOT / "examples/message.json").read_text(encoding="utf-8"))
        for change in ("dedupe_key", "created_at", "offset"):
            bad = copy.deepcopy(message)
            if change == "dedupe_key":
                del bad[change]
            elif change == "created_at":
                bad[change] = "not-a-date"
            else:
                bad["created_at"] = "2026-10-28T18:00:00+01:99"
            with self.subTest(change=change):
                self.assertTrue(validate("message", bad))

    def test_confirmed_delivery_requires_evidence(self):
        state = json.loads((ROOT / "examples/observation.json").read_text(encoding="utf-8"))
        state["delivery"] = "confirmed"
        self.assertTrue(validate("observation", state))
        state["delivery_evidence"] = "adapter confirmed notification only"
        self.assertEqual([], validate("observation", state))

    def test_binding_requires_identity_and_generation(self):
        overlay = json.loads((ROOT / "examples/overlay.json").read_text(encoding="utf-8"))
        del overlay["bindings"][0]["agent_id"]
        self.assertTrue(validate("overlay", overlay))
        overlay = json.loads((ROOT / "examples/overlay.json").read_text(encoding="utf-8"))
        overlay["bindings"][0]["generation"] = 0
        self.assertTrue(validate("overlay", overlay))

    def test_artifact_requires_a_sha256_digest(self):
        artifact = json.loads((ROOT / "examples/artifact.json").read_text(encoding="utf-8"))
        del artifact["content_sha256"]
        self.assertTrue(validate("artifact", artifact))
        artifact["content_sha256"] = "not-a-digest"
        self.assertTrue(validate("artifact", artifact))
        artifact["content_sha256"] = "a" * 64 + "\n"
        self.assertTrue(validate("artifact", artifact))


if __name__ == "__main__":
    unittest.main()
