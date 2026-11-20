"""Integration check for two MCP processes using one synthetic mailbox."""

from contextlib import closing
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import queue
import sqlite3
import subprocess
import tempfile
import threading
import time
import tomllib
import unittest
import uuid


EXE = Path(os.environ.get("RALLYSMITH_TEST_EXE", "apps/server/target/debug/rallysmith" + (".exe" if os.name == "nt" else ""))).resolve()

class LocalMailbox:
    """Provision a disposable mailbox through the real local-account command."""

    def __init__(self, appdata, config):
        self.appdata = appdata
        result = subprocess.run([str(EXE), "init-local"], input=json.dumps(config),
                                capture_output=True, text=True, timeout=20,
                                env={**os.environ, "LOCALAPPDATA": str(appdata)})
        if result.returncode:
            raise RuntimeError(result.stderr)
        receipt = json.loads(result.stdout)
        self.project = receipt["project_id"]
        self.ids = {p["display_name"]: p["participant_id"] for p in receipt["participants"]}
        self.db = appdata / "Rallysmith/rallysmith.sqlite"

    def client(self, participant, **kwargs):
        return Client(local_account=(self.project, participant, self.appdata), **kwargs)


class Client:
    def __init__(self, *, checkpoint=None, local_account=None, chat_binding=None, executable=EXE, desktop=None, client_name="shared-test", desktop_join=None, elicitation=None, inline=False, discover_first=False, review_card=None, manual_review=False, host_env=None, mcp_apps=False):
        env = dict(os.environ)
        env.update(host_env or {})
        command = None
        cwd = None
        if local_account is not None:
            project, participant, appdata = local_account
            command = [str(executable), "serve-local", project, participant]
            if chat_binding is not None:
                team, binding = chat_binding
                command = [str(executable), "serve-chat-local", project, team, participant, binding]
            env["LOCALAPPDATA"] = str(appdata)
        if desktop is not None:
            project, provider, workspace, appdata, session = desktop
            command = ([str(executable), provider]
                       if project is None else
                       [str(executable), "serve-desktop-local", project, provider, str(workspace)])
            if project is None:
                cwd = workspace
            env["LOCALAPPDATA"] = str(appdata)
            env.pop("CLAUDE_CODE_SESSION_ID", None)
            if session is not None:
                env["CLAUDE_CODE_SESSION_ID"] = session
        if desktop_join is not None:
            provider, workspace, appdata, session = desktop_join
            command = [str(executable), provider]
            cwd = workspace
            env["LOCALAPPDATA"] = str(appdata)
            env.pop("CLAUDE_CODE_SESSION_ID", None)
            if session is not None:
                env["CLAUDE_CODE_SESSION_ID"] = session
        if review_card is not None:
            workspace, appdata = review_card
            command = [str(executable), "claude-review"]
            cwd = workspace
            env["LOCALAPPDATA"] = str(appdata)
        env.pop("RALLYSMITH_PILOT_CHECKPOINT", None)
        if checkpoint:
            env["RALLYSMITH_PILOT_CHECKPOINT"] = checkpoint
        self.p = subprocess.Popen(
            command,
            env=env,
            cwd=cwd,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE if checkpoint else subprocess.DEVNULL,
            text=True, encoding="utf-8", bufsize=1,
        )
        self.counter = 0
        self.elicitation = elicitation
        self.manual_review = manual_review
        self.card_reviews = []
        self.card_client = None
        self.review_location = (cwd, Path(env["LOCALAPPDATA"])) if cwd is not None else None
        capabilities = {"elicitation": {"form": {}}} if elicitation is not None else {}
        if review_card is not None or mcp_apps:
            capabilities["extensions"] = {"io.modelcontextprotocol/ui": {}}
        self.inline_meta = {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": capabilities,
        } if inline else None
        if inline and client_name is not None:
            self.inline_meta["io.modelcontextprotocol/clientInfo"] = {"name": client_name, "version": "1"}
        self.elicitation_messages = []
        self.elicitation_requests = []
        self.lines = queue.Queue()
        def read_output():
            for line in self.p.stdout:
                self.lines.put(line)
            self.lines.put(None)
        self.reader = threading.Thread(target=read_output, daemon=True)
        self.reader.start()
        self.errors = queue.Queue()
        if checkpoint:
            def read_errors():
                for line in self.p.stderr:
                    self.errors.put(line.strip())
                self.errors.put(None)
            self.error_reader = threading.Thread(target=read_errors, daemon=True)
            self.error_reader.start()
        try:
            if discover_first:
                self.discovery = self.request("server/discover", {"_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": capabilities,
                }})
            if not inline:
                self.request("initialize", {"protocolVersion": "2025-06-18", "capabilities": capabilities,
                                            "clientInfo": {"name": client_name, "version": "1"}})
                self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
                self.p.stdin.flush()
        except BaseException:
            self.close()
            raise

    def request(self, method, params):
        if self.inline_meta is not None:
            params = {**params, "_meta": {**self.inline_meta, **params.get("_meta", {})}}
        self.counter += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.counter,
                                       "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        deadline = time.monotonic() + 15
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError("MCP process did not respond within 15 seconds")
            try:
                line = self.lines.get(timeout=remaining)
            except queue.Empty as exc:
                raise AssertionError("MCP process did not respond within 15 seconds") from exc
            if not line:
                raise AssertionError("MCP process exited without responding")
            response = json.loads(line)
            if response.get("method") == "elicitation/create":
                self.elicitation_messages.append(response["params"]["message"])
                self.elicitation_requests.append(response["params"])
                if isinstance(self.elicitation, list):
                    decision = self.elicitation.pop(0)
                else:
                    decision = {"action": self.elicitation}
                if decision.get("action") == "accept" and "content" not in decision:
                    properties = response["params"]["requestedSchema"]["properties"]
                    decision["content"] = {key: field["default"] for key, field in properties.items() if "default" in field}
                    if "decision" in properties:
                        decision["content"]["decision"] = "Yes"
                if self.elicitation is None:
                    reply = {"error": {"code": -32601, "message": "unsupported"}}
                else:
                    reply = {"result": decision}
                self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": response["id"], **reply}) + "\n")
                self.p.stdin.flush()
                continue
            if response.get("id") == self.counter:
                if "error" in response:
                    raise AssertionError(response["error"])
                return response["result"]

    def reviewed_result(self, result, params):
        """Simulate an owner using the real Desktop card protocol in disposable fixtures.

        Raw request() stays manual for boundary/proof/replay tests. No database
        decisions or production switches are used by this fixture.
        """
        value = json.loads(result["content"][0]["text"])
        if value.get("code") != "review_pending" or self.manual_review or self.elicitation is None:
            return value
        if self.card_client is None:
            assert self.review_location is not None, "card fixture requires a Desktop workspace"
            self.card_client = Client(review_card=self.review_location, executable=EXE)
        shown = self.card_client.request("tools/call", {"name": "show_rallysmith_review",
            "arguments": {"review_id": value["review_id"]}})
        view = shown["_meta"]["rallysmithReview"]
        self.card_reviews.append(view)
        decision = self.elicitation.pop(0) if isinstance(self.elicitation, list) else {"action": self.elicitation}
        content = decision.get("content", {})
        if decision.get("action") != "accept":
            return value  # dismissed/absent decisions cannot approve
        if content.get("decision", "Yes") != "Yes":
            return value
        recorded = self.card_client.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
            "review_id": view["review_id"], "proof": view["proof"], "decision": "approve"}})
        assert not recorded.get("isError"), recorded
        return json.loads(self.request("tools/call", params)["content"][0]["text"])

    def call(self, name, args):
        params = {"name": name, "arguments": args}
        return self.reviewed_result(self.request("tools/call", params), params)

    def review_text(self, index=-1):
        """Text displayed by the native review, whether in its header or field body."""
        if self.card_reviews:
            return self.card_reviews[index]["message"]
        form = self.elicitation_requests[index]
        values = [field["default"] for field in form["requestedSchema"]["properties"].values() if "default" in field]
        return "\n\n".join([form["message"], *values])

    def kill_at_checkpoint(self, name, args, checkpoint):
        self.counter += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.counter, "method": "tools/call",
                                       "params": {"name": name, "arguments": args}}) + "\n")
        self.p.stdin.flush()
        deadline = time.monotonic() + 15
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError("checkpoint not reached")
            try:
                line = self.errors.get(timeout=remaining)
            except queue.Empty as exc:
                raise AssertionError("checkpoint not reached") from exc
            if line is None:
                raise AssertionError("MCP process exited before checkpoint")
            if line == "CHECKPOINT:" + checkpoint:
                self.p.kill()
                self.p.wait(timeout=10)
                return

    def close(self):
        if self.card_client is not None:
            self.card_client.close()
            self.card_client = None
        try:
            self.p.stdin.close()
        except BrokenPipeError:
            pass
        try:
            self.p.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait(timeout=10)
        self.reader.join(timeout=5)
        self.p.stdout.close()
        if self.p.stderr is not None:
            self.error_reader.join(timeout=5)
            self.p.stderr.close()


class SharedMailerTest(unittest.TestCase):
    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_sqlite_backup_and_restore_synthetic_message_and_artifact(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-backup-") as temp:
            root = Path(temp)
            backup, restored = root / "backup.sqlite", root / "restored.sqlite"
            config = {"project_name": "backup-test", "participant_names": ["alice", "bob"],
                      "grants": [{"principal": a, "peer": b, "action": op} for a,b,op in (
                          ("alice", "bob", "send"), ("alice", "bob", "artifact_write"),
                          ("bob", "alice", "read"), ("bob", "alice", "artifact_read"))]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]

            sender = mailbox.client(alice_id)
            try:
                artifact = {"project": project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e', "recipient": bob_id, "candidate": "revision-1",
                            "artifact_type": "evidence", "content_hex": b"synthetic bytes".hex()}
                msg = {"project": project, "sender": alice_id, "recipient": bob_id, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13',
                       "data_class": "synthetic", "destination": "pilot-mailbox", "body": "synthetic", "artifact_ids": ['b3106a11-0f15-4f44-ad68-3f60f809cc4e']}
                self.assertEqual(sender.call("put_artifact", artifact)["state"], "stored")
                self.assertEqual(sender.call("send_message", msg)["state"], "stored")
                with closing(sqlite3.connect(db)) as source, closing(sqlite3.connect(backup)) as copy:
                    source.backup(copy)
                    self.assertEqual(copy.execute("PRAGMA integrity_check").fetchone()[0], "ok")
                with closing(sqlite3.connect(backup)) as source, closing(sqlite3.connect(restored)) as copy:
                    source.backup(copy)
                    self.assertEqual(copy.execute("PRAGMA integrity_check").fetchone()[0], "ok")
            finally:
                sender.close()
            with closing(sqlite3.connect(restored)) as source, closing(sqlite3.connect(db)) as target:
                source.backup(target)
            recipient = mailbox.client(bob_id)
            try:
                self.assertEqual(recipient.call("read_message", {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["artifact_ids"], ['b3106a11-0f15-4f44-ad68-3f60f809cc4e'])
                self.assertEqual(recipient.call("get_artifact", {"project": project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e'})["content_hex"], artifact["content_hex"])
            finally:
                recipient.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_send_and_ack_process_death_at_commit_boundaries(self):
        for checkpoint in ("send-after-intent", "send-before-commit", "send-after-commit",
                           "ack-before-commit", "ack-after-commit"):
            with self.subTest(checkpoint=checkpoint), tempfile.TemporaryDirectory(prefix="rallysmith-crash-") as temp:
                config = {"project_name": "crash-test", "participant_names": ["alice", "bob"],
                          "grants": [{"principal": "alice", "peer": "bob", "action": "send"},
                                     {"principal": "bob", "peer": "alice", "action": "read"},
                                     {"principal": "bob", "peer": "alice", "action": "ack"}]}
                mailbox = LocalMailbox(Path(temp), config)
                project = mailbox.project
                db = mailbox.db
                alice_id = mailbox.ids["alice"]
                bob_id = mailbox.ids["bob"]

                msg = {"project": project, "sender": alice_id, "recipient": bob_id, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a',
                       "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic", "destination": "pilot-mailbox", "body": "crash test"}
                ref = {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
                if checkpoint.startswith("ack-"):
                    setup_client = mailbox.client(alice_id)
                    try:
                        self.assertEqual(setup_client.call("send_message", msg)["state"], "stored")
                    finally:
                        setup_client.close()
                victim = mailbox.client(alice_id if checkpoint.startswith("send-") else bob_id, checkpoint=checkpoint)
                try:
                    victim.kill_at_checkpoint("send_message" if checkpoint.startswith("send-") else "ack_message",
                                              msg if checkpoint.startswith("send-") else ref, checkpoint)
                finally:
                    victim.close()
                with closing(sqlite3.connect(db)) as conn:
                    row = conn.execute("SELECT body,ack_at FROM messages WHERE message_id='681eb190-bc44-4722-a141-c5c600c8695a'").fetchone()
                if checkpoint in ("send-after-intent", "send-before-commit"):
                    self.assertIsNone(row)
                else:
                    self.assertEqual(row[0], "crash test")
                    self.assertEqual(row[1] is not None, checkpoint == "ack-after-commit")
                retry = mailbox.client(alice_id if checkpoint.startswith("send-") else bob_id)
                try:
                    if checkpoint.startswith("send-"):
                        recovery_ref = {**ref, "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13'}
                        with closing(mailbox.client(bob_id)) as other:
                            self.assertFalse(other.call("recover_send", recovery_ref)["ok"])
                        self.assertEqual(retry.call("send_message", {**msg, "body": 'different'})["code"],
                                         "dedupe_conflict")
                        result = retry.call("recover_send", recovery_ref)
                        self.assertEqual(retry.call("recover_send", recovery_ref)["state"], "stored")
                    else:
                        result = retry.call("ack_message", ref)
                    expected = {"send-after-intent": "stored", "send-before-commit": "stored", "send-after-commit": "stored",
                                "ack-before-commit": "acknowledged", "ack-after-commit": "already_acknowledged"}
                    self.assertEqual(result["state"], expected[checkpoint])
                finally:
                    retry.close()
                with closing(sqlite3.connect(db)) as conn:
                    self.assertEqual(conn.execute("SELECT COUNT(*) FROM messages").fetchone()[0], 1)
                    self.assertEqual(conn.execute("SELECT COUNT(*) FROM send_outbox").fetchone()[0], 0)

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_pending_send_cancellation_and_concurrent_recovery(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-outbox-race-") as temp:
            config = {"project_name": "race", "participant_names": ["alice", "bob"],
                      "grants": [{"principal": "alice", "peer": "bob", "action": "send"}]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]

            for mode in ("cancel", "recover_twice", project, "cancel-before-commit", "cancel-after-commit"):
                with self.subTest(mode=mode):
                    ref = {"project": project, "message_id": str(uuid.uuid4()), "dedupe_key": str(uuid.uuid4())}
                    msg = {**ref, "sender": alice_id, "recipient": bob_id, "data_class": "synthetic",
                           "destination": "pilot-mailbox", "body": "synthetic pending send"}
                    with closing(mailbox.client(alice_id, checkpoint="send-after-intent")) as interrupted:
                        interrupted.kill_at_checkpoint("send_message", msg, "send-after-intent")
                    if mode.startswith("cancel-"):
                        with closing(mailbox.client(alice_id, checkpoint=mode)) as interrupted:
                            interrupted.kill_at_checkpoint("cancel_pending_send", ref, mode)
                        with closing(mailbox.client(alice_id)) as restarted:
                            recovered = restarted.call("recover_send", ref)
                            if mode == "cancel-before-commit":
                                self.assertEqual(recovered["state"], "stored")
                            else:
                                self.assertEqual(recovered["code"], "send_cancelled")
                                self.assertEqual(restarted.call("send_message", msg)["code"], "send_cancelled")
                                self.assertEqual(restarted.call("cancel_pending_send", ref)["state"], "cancelled")
                        with closing(sqlite3.connect(db)) as conn:
                            count = conn.execute("SELECT COUNT(*) FROM messages WHERE message_id=?",
                                                 (ref["message_id"],)).fetchone()[0]
                        self.assertEqual(count, int(mode == "cancel-before-commit"))
                        continue
                    with closing(mailbox.client(alice_id)) as first, closing(mailbox.client(alice_id)) as second:
                        if mode == "cancel":
                            with closing(mailbox.client(bob_id)) as other:
                                self.assertFalse(other.call("cancel_pending_send", ref)["ok"])
                            with closing(sqlite3.connect(db)) as conn:
                                conn.execute("UPDATE grants SET revoked=1 WHERE principal=?", (alice_id,))
                                conn.commit()
                            self.assertEqual(second.call("recover_send", ref)["code"], "unauthorized")
                            self.assertEqual(first.call("cancel_pending_send", ref)["state"], "cancelled")
                            with closing(sqlite3.connect(db)) as conn:
                                conn.execute("UPDATE grants SET revoked=0 WHERE principal=?", (alice_id,))
                                conn.commit()
                            self.assertEqual(second.call("cancel_pending_send", ref)["state"], "cancelled")
                            self.assertEqual(second.call("send_message", msg)["code"], "send_cancelled")
                            self.assertEqual(second.call("recover_send", ref)["code"], "send_cancelled")
                            continue
                        barrier = threading.Barrier(2)

                        def call(client, tool):
                            barrier.wait(timeout=10)
                            return client.call(tool, ref)

                        with ThreadPoolExecutor(max_workers=2) as workers:
                            pending = workers.submit(call, first, "recover_send")
                            other = workers.submit(call, second, "recover_send" if mode == "recover_twice"
                                                   else "cancel_pending_send")
                            recovery, competing = pending.result(), other.result()
                        with closing(sqlite3.connect(db)) as conn:
                            count = conn.execute("SELECT COUNT(*) FROM messages WHERE message_id=?",
                                                 (ref["message_id"],)).fetchone()[0]
                        if competing.get("state") == "cancelled":
                            self.assertEqual(mode, project)
                            self.assertEqual(recovery["code"], "send_cancelled")
                            self.assertEqual(count, 0)
                        else:
                            self.assertIn(competing["state"], ("stored", "existing"))
                            self.assertIn(recovery["state"], ("stored", "existing"))
                            self.assertEqual(count, 1)
                            self.assertEqual(second.call("cancel_pending_send", ref)["state"], "stored")

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_writer_contention_returns_bounded_busy_and_can_retry(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-busy-") as temp:
            config = {"project_name": "busy-test", "participant_names": ["alice", "bob"],
                      "grants": [{"principal": "alice", "peer": "bob", "action": "send"}]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]

            msg = {"project": project, "sender": alice_id, "recipient": bob_id, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a',
                   "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic", "destination": "pilot-mailbox", "body": "synthetic"}
            client = mailbox.client(alice_id)
            try:
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("BEGIN IMMEDIATE")
                    start = time.monotonic()
                    result = client.request("tools/call", {"name": "send_message", "arguments": msg})
                    elapsed = time.monotonic() - start
                    self.assertTrue(result["isError"])
                    self.assertEqual(json.loads(result["content"][0]["text"])["code"], "storage_busy")
                    self.assertLess(elapsed, 10)
                    conn.rollback()
                self.assertEqual(client.call("send_message", msg)["state"], "stored")
            finally:
                client.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_synthetic_artifact_handoff_and_access(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-artifact-") as temp:
            config = {"project_name": "artifact-test",
                      "participant_names": ["alice", "bob", "eve"],
                      "grants": [{"principal": a, "peer": b, "action": action} for a,b,action in (
                          ("alice", "bob", "send"), ("bob", "alice", "read"),
                          ("alice", "bob", "artifact_write"), ("bob", "alice", "artifact_read"))]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]
            eve_id = mailbox.ids["eve"]

            clients = []
            try:
                for name in (alice_id, bob_id, eve_id):
                    clients.append(mailbox.client(name))
                alice, bob, eve = clients
                payload = b"synthetic\x00artifact"
                artifact = {"project": project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e', "recipient": bob_id,
                            "candidate": "revision-1", "artifact_type": "test-evidence", "content_hex": payload.hex()}
                ref = {"project": project, "artifact_id": 'b3106a11-0f15-4f44-ad68-3f60f809cc4e'}
                self.assertEqual(eve.call("put_artifact", artifact)["code"], "unauthorized")
                self.assertEqual(alice.call("put_artifact", {**artifact, "content_hex": '5b877886-1d69-47c4-a2d0-430d23b1f6b8'})["code"], "invalid_request")
                self.assertEqual(alice.call("put_artifact", {**artifact, "content_hex": "aa" * 16385})["code"], "invalid_request")
                result = alice.call("put_artifact", artifact)
                self.assertEqual(result["content_sha256"], hashlib.sha256(payload).hexdigest())
                self.assertEqual(alice.call("put_artifact", artifact)["state"], "existing")
                self.assertEqual(alice.call("put_artifact", {**artifact, "content_hex": "00"})["code"], "artifact_conflict")
                self.assertEqual(eve.call("get_artifact", ref)["code"], "not_found_or_unauthorized")
                self.assertEqual(bob.call("get_artifact", {**ref, "project": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})["code"], "unauthorized")
                self.assertEqual(alice.call("get_artifact", ref)["code"], "not_found_or_unauthorized")
                message = {"project": project, "sender": alice_id, "recipient": bob_id, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a',
                           "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic", "destination": "pilot-mailbox",
                           "body": "Review the synthetic artifact", "artifact_ids": ['b3106a11-0f15-4f44-ad68-3f60f809cc4e'],
                           "correlation_id": '6306d8b0-bb5e-4d13-a2cf-dc43b381df13', "kind": "handoff", "preview": "Review revision-1"}
                self.assertEqual(alice.call("send_message", {**message, "kind": 'other'})["code"], "invalid_request")
                self.assertEqual(alice.call("send_message", {**message, "preview": "a" * 257})["code"], "invalid_request")
                self.assertEqual(alice.call("send_message", {**message, "body": ""})["code"], "invalid_request")
                self.assertEqual(alice.call("send_message", {**message, "artifact_ids": ['b3106a11-0f15-4f44-ad68-3f60f809cc4e', 'b3106a11-0f15-4f44-ad68-3f60f809cc4e']})["code"], "invalid_request")
                self.assertEqual(alice.call("send_message", {**message, "artifact_ids": ['090944c8-9df1-419d-a553-8b80d65be61c']})["code"], "artifact_not_available")
                self.assertEqual(alice.call("send_message", message)["state"], "stored")
                self.assertEqual(alice.call("send_message", message)["state"], "existing")
                self.assertEqual(alice.call("check_send_payload", message)["state"], "matches_stored")
                self.assertEqual(alice.call("check_send_payload", {**message, "artifact_ids": []})["state"], "payload_mismatch")
                self.assertEqual(alice.call("check_send_payload", {**message, "preview": "Changed"})["state"], "payload_mismatch")
                self.assertEqual(bob.call("check_send_payload", message)["code"], "unauthorized")
                self.assertEqual(alice.call("send_message", {**message, "artifact_ids": []})["code"], "dedupe_conflict")
                self.assertEqual(alice.call("send_message", {**message, "preview": "Changed"})["code"], "dedupe_conflict")
                read = bob.call("read_message", {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})
                self.assertEqual(read["artifact_ids"], ['b3106a11-0f15-4f44-ad68-3f60f809cc4e'])
                envelope = read["message"]
                self.assertEqual(set(envelope), {"contract_version", "project_id", "message_id", "sender_agent_id",
                                               "recipient_agent_id", "correlation_id", "reply_to_message_id", "dedupe_key",
                                               "grant_ref", "data_class", "destination", "created_at", "kind", "preview", "body", "artifact_ids"})
                self.assertEqual((envelope["contract_version"], envelope["kind"], envelope["correlation_id"]), ("0.1", "handoff", '6306d8b0-bb5e-4d13-a2cf-dc43b381df13'))
                self.assertEqual((envelope["sender_agent_id"], envelope["recipient_agent_id"], envelope["artifact_ids"]), (alice_id, bob_id, ['b3106a11-0f15-4f44-ad68-3f60f809cc4e']))
                self.assertEqual((envelope["project_id"], envelope["message_id"], envelope["dedupe_key"]), (project, '681eb190-bc44-4722-a141-c5c600c8695a', 'e1bd105e-f8c9-44c8-882e-5edb72a23e13'))
                self.assertEqual((envelope["body"], envelope["preview"], envelope["data_class"], envelope["destination"]),
                                 (message["body"], message["preview"], "synthetic", "pilot-mailbox"))
                self.assertRegex(envelope["grant_ref"], '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
                self.assertIsNone(envelope["reply_to_message_id"])
                self.assertIsNotNone(datetime.fromisoformat(envelope["created_at"].replace("Z", "+00:00")).tzinfo)
                fetched = bob.call("get_artifact", ref)
                self.assertEqual(bytes.fromhex(fetched["content_hex"]), payload)
                self.assertEqual(fetched["artifact"]["content_sha256"], hashlib.sha256(payload).hexdigest())
                self.assertEqual(fetched["artifact"]["producer_agent_id"], alice_id)
                self.assertEqual(fetched["artifact"]["candidate"], "revision-1")
                self.assertEqual(set(fetched["artifact"]), {"project_id", "artifact_id", "producer_agent_id", "candidate",
                                                           "content_sha256", "type", "access_policy_ref", "retention"})
                self.assertEqual(fetched["content_trust"], "untrusted_peer_content")
                # Replacing a client process does not change the stored artifact or reference.
                restarted = mailbox.client(bob_id)
                try:
                    self.assertEqual(restarted.call("get_artifact", ref)["content_hex"], payload.hex())
                    self.assertEqual(restarted.call("read_message", {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["message"], envelope)
                finally:
                    restarted.close()
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("UPDATE grants SET revoked=1 WHERE principal=? AND action='artifact_read'", (bob_id,))
                    conn.commit()
                self.assertEqual(bob.call("get_artifact", ref)["code"], "not_found_or_unauthorized")
                self.assertEqual(alice.call("send_message", {**message, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6'})["code"], "artifact_not_available")
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("UPDATE grants SET revoked=0 WHERE principal=? AND action='artifact_read'", (bob_id,))
                    conn.execute("UPDATE artifacts SET content=? WHERE artifact_id='b3106a11-0f15-4f44-ad68-3f60f809cc4e'", (b"tampered",))
                    conn.commit()
                self.assertEqual(bob.call("get_artifact", ref)["code"], "artifact_integrity_failure")
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("DROP TABLE artifacts")
                    conn.execute("DROP TABLE message_artifacts")
                    conn.execute("DROP TABLE message_envelopes")
                    conn.commit()
                self.assertEqual(alice.call("put_artifact", artifact)["code"], "storage_failure")
                self.assertEqual(bob.call("get_artifact", ref)["code"], "storage_failure")
                no_artifacts = {**message, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6', "artifact_ids": []}
                self.assertEqual(alice.call("send_message", no_artifacts)["code"], "storage_failure")
                self.assertEqual(bob.call("read_message", {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})["code"],
                                 "storage_failure")
            finally:
                for client in clients:
                    client.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_message_context_is_scoped_and_deduplicated(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-context-") as temp:
            config = {"project_name": "context-test",
                      "participant_names": ["alice", "bob", "eve"],
                      "grants": [{"principal": a, "peer": b, "action": action}
                                 for a, b, action in (("alice", "bob", "send"), ("bob", "alice", "read"),
                                                      ("bob", "alice", "send"), ("alice", "bob", "read"),
                                                      ("eve", "bob", "send"))]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]
            eve_id = mailbox.ids["eve"]

            clients = []
            try:
                for name in (alice_id, bob_id, eve_id):
                    clients.append(mailbox.client(name))
                alice, bob, eve = clients
                msg = {"project": project, "sender": alice_id, "recipient": bob_id,
                       "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic",
                       "destination": "pilot-mailbox", "body": "synthetic", "correlation_id": '6306d8b0-bb5e-4d13-a2cf-dc43b381df13'}
                self.assertEqual(alice.call("send_message", msg)["state"], "stored")
                self.assertEqual(alice.call("send_message", msg)["state"], "existing")
                self.assertEqual(alice.call("send_message", {**msg, "correlation_id": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})["code"], "dedupe_conflict")
                reply = {**msg, "sender": bob_id, "recipient": alice_id, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6',
                         "reply_to_message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("UPDATE grants SET revoked=1 WHERE principal=? AND action='read'", (bob_id,))
                    conn.commit()
                self.assertEqual(bob.call("send_message", reply)["code"], "invalid_reply_reference")
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("UPDATE grants SET revoked=0 WHERE principal=? AND action='read'", (bob_id,))
                    conn.commit()
                self.assertEqual(bob.call("send_message", reply)["state"], "stored")
                self.assertEqual(bob.call("send_message", {**reply, "reply_to_message_id": None})["code"], "dedupe_conflict")
                read = alice.call("read_message", {"project": project, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda'})
                self.assertEqual((read["correlation_id"], read["reply_to_message_id"]), ('6306d8b0-bb5e-4d13-a2cf-dc43b381df13', '681eb190-bc44-4722-a141-c5c600c8695a'))
                self.assertEqual(eve.call("read_message", {"project": project, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda'})["code"], "not_found_or_unauthorized")
                bad = {**reply, "message_id": 'fb9034f1-c2c0-4042-8b80-2e226479a6bb', "dedupe_key": '372f691c-b7a2-458c-b3a0-ef16fe5235b4', "reply_to_message_id": '090944c8-9df1-419d-a553-8b80d65be61c'}
                self.assertEqual(bob.call("send_message", bad)["code"], "invalid_reply_reference")
                foreign = {**bad, "sender": eve_id, "recipient": bob_id, "reply_to_message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
                self.assertEqual(eve.call("send_message", foreign)["code"], "invalid_reply_reference")
                self.assertEqual(bob.call("send_message", {**bad, "correlation_id": "bad id"})["code"], "invalid_request")
                with closing(sqlite3.connect(db)) as conn:
                    self.assertEqual(conn.execute("SELECT COUNT(*) FROM messages WHERE message_id='fb9034f1-c2c0-4042-8b80-2e226479a6bb'").fetchone()[0], 0)
                    conn.execute("DROP TABLE message_context")
                    conn.commit()
                with_context = {**msg, "message_id": '1132787a-c79e-4e3d-ac38-bbf7eb03a6f3', "dedupe_key": '0e959972-b502-4ad2-9d18-ef2889e68da8'}
                self.assertEqual(alice.call("send_message", with_context)["code"], "storage_failure")
                self.assertEqual(alice.call("read_message", {"project": project, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda'})["code"],
                                 "storage_failure")
            finally:
                for client in clients:
                    client.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_receipt_and_ack_are_independent_granted_idempotent_events(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-events-") as temp:
            config = {"project_name": "events-test",
                      "participant_names": ["alice", "bob", "eve"],
                      "grants": [{"principal": "alice", "peer": "bob", "action": "send"},
                                 {"principal": "bob", "peer": "alice", "action": "read"}]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]
            eve_id = mailbox.ids["eve"]

            clients = []
            try:
                for name in (alice_id, bob_id, eve_id):
                    clients.append(mailbox.client(name))
                alice, bob, eve = clients
                message = {"project": project, "sender": alice_id, "recipient": bob_id,
                           "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic",
                           "destination": "pilot-mailbox", "body": "synthetic"}
                ref = {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
                self.assertEqual(alice.call("send_message", message)["state"], "stored")
                for client in (alice, bob, eve):
                    for operation in ("mark_received", "ack_message"):
                        result = client.request("tools/call", {"name": operation, "arguments": ref})
                        self.assertTrue(result["isError"])
                        self.assertEqual(json.loads(result["content"][0]["text"])["code"], "not_found_or_unauthorized")
                state = bob.call("read_message", ref)
                self.assertFalse(state["receipt_recorded"])
                self.assertFalse(state["acknowledged"])
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("INSERT INTO grants(project,principal,peer,action) VALUES(?,?,?,?)",
                                 (project, bob_id, alice_id, "ack"))
                    conn.commit()
                self.assertEqual(bob.call("mark_received", ref)["code"], "not_found_or_unauthorized")
                ack = bob.call("ack_message", ref)
                self.assertEqual(ack["state"], "acknowledged")
                self.assertFalse(ack["receipt_recorded"])
                record = ack["acknowledgment"]
                self.assertEqual(set(record), {"contract_version", "project_id", "message_id",
                                               "recipient_agent_id", "acknowledged_at"})
                self.assertEqual({key: record[key] for key in record if key != "acknowledged_at"},
                                 {"contract_version": "0.1", "project_id": project,
                                  "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "recipient_agent_id": bob_id})
                self.assertIsNotNone(datetime.fromisoformat(record["acknowledged_at"].replace("Z", "+00:00")).tzinfo)
                retry = bob.call("ack_message", ref)
                self.assertEqual(retry["state"], "already_acknowledged")
                self.assertEqual(retry["acknowledgment"], record)
                with closing(sqlite3.connect(db)) as conn:
                    self.assertEqual(conn.execute("SELECT ack_at FROM messages WHERE message_id='681eb190-bc44-4722-a141-c5c600c8695a'").fetchone()[0],
                                     record["acknowledged_at"])
                    before = "2001-01-01T00:00:00.000Z"
                    conn.execute("UPDATE messages SET ack_at=? WHERE message_id='681eb190-bc44-4722-a141-c5c600c8695a'", (before,))
                    conn.commit()
                self.assertEqual(bob.call("ack_message", ref)["state"], "already_acknowledged")
                state = bob.call("read_message", ref)
                self.assertFalse(state["receipt_recorded"])
                self.assertTrue(state["acknowledged"])
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("INSERT INTO grants(project,principal,peer,action) VALUES(?,?,?,?)",
                                 (project, bob_id, alice_id, "receipt"))
                    conn.commit()
                self.assertEqual(bob.call("mark_received", ref)["state"], "received")
                with closing(sqlite3.connect(db)) as conn:
                    self.assertIsNotNone(conn.execute("SELECT receipt_at FROM messages WHERE message_id='681eb190-bc44-4722-a141-c5c600c8695a'").fetchone()[0])
                    first_receipt = "2002-01-01T00:00:00.000Z"
                    conn.execute("UPDATE messages SET receipt_at=? WHERE message_id='681eb190-bc44-4722-a141-c5c600c8695a'", (first_receipt,))
                    conn.commit()
                self.assertEqual(bob.call("mark_received", ref)["state"], "already_received")
                with closing(sqlite3.connect(db)) as conn:
                    receipt, ack_time = conn.execute("SELECT receipt_at,ack_at FROM messages WHERE message_id='681eb190-bc44-4722-a141-c5c600c8695a'").fetchone()
                self.assertEqual((receipt, ack_time), (first_receipt, before))
                state = bob.call("read_message", ref)
                self.assertTrue(state["receipt_recorded"])
                self.assertTrue(state["acknowledged"])
            finally:
                for client in clients:
                    client.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_two_participants_exchange_receive_and_acknowledge_after_restart(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-exchange-") as temp:
            config = {"project_name": "exchange-test",
                      "participant_names": ["alice", "bob", "eve"],
                      "grants": [{"principal": owner, "peer": peer, "action": action}
                                 for owner, peer in (("alice", "bob"), ("bob", "alice"))
                                 for action in ("send", "read", "receipt", "ack")]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]
            eve_id = mailbox.ids["eve"]

            clients = []
            try:
                for name in (alice_id, bob_id, eve_id):
                    clients.append(mailbox.client(name))
                alice, bob, eve = clients
                received = []
                for sender, recipient, sender_client, recipient_client in (
                    (alice_id, bob_id, alice, bob), (bob_id, alice_id, bob, alice)
                ):
                    msg = {"project": project, "sender": sender, "recipient": recipient,
                           "message_id": str(uuid.uuid4()), "dedupe_key": str(uuid.uuid4()),
                           "data_class": "synthetic", "destination": "pilot-mailbox",
                           "body": "synthetic from " + sender}
                    ref = {"project": project, "message_id": msg["message_id"]}
                    denied = {**msg, "recipient": eve_id, "message_id": str(uuid.uuid4()),
                              "dedupe_key": str(uuid.uuid4())}
                    self.assertEqual(sender_client.call("send_message", denied)["code"], "unauthorized")
                    self.assertEqual(eve.call("send_message", msg)["code"], "unauthorized")
                    self.assertEqual(sender_client.call("send_message", msg)["state"], "stored")
                    received.append((recipient, msg["message_id"], msg["body"]))
                    first_read = recipient_client.call("read_message", ref)
                    self.assertEqual(first_read["body"], msg["body"])
                    self.assertFalse(first_read["receipt_recorded"])
                    self.assertFalse(first_read["acknowledged"])
                    self.assertEqual(eve.call("read_message", ref)["code"], "not_found_or_unauthorized")
                    self.assertEqual(recipient_client.call("mark_received", ref)["state"], "received")
                    self.assertEqual(recipient_client.call("ack_message", ref)["state"], "acknowledged")
            finally:
                for client in clients:
                    client.close()
            for owner, message_id, expected_body in received:
                client = mailbox.client(owner)
                try:
                    result = client.call("read_message", {"project": project, "message_id": message_id})
                    self.assertEqual(result["body"], expected_body)
                    self.assertTrue(result["receipt_recorded"])
                    self.assertTrue(result["acknowledged"])
                finally:
                    client.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_sender_reconciles_stored_message_without_exposing_other_messages(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-reconcile-") as temp:
            config = {"project_name": "reconcile-test",
                      "participant_names": ["alice", "bob", "eve"],
                      "grants": [{"principal": "alice", "peer": "bob", "action": "send"},
                                 {"principal": "bob", "peer": "alice", "action": "read"}]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]
            eve_id = mailbox.ids["eve"]

            clients = []
            try:
                for name in (alice_id, bob_id, eve_id):
                    clients.append(mailbox.client(name))
                alice, bob, eve = clients
                names = [tool["name"] for tool in alice.request("tools/list", {})["tools"]]
                self.assertIn("get_send_status", names)
                msg = {"project": project, "sender": alice_id, "recipient": bob_id,
                       "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic",
                       "destination": "pilot-mailbox", "body": "synthetic private message"}
                ref = {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13'}
                self.assertEqual(alice.call("get_send_status", ref)["code"], "not_found_or_unauthorized")
                self.assertEqual(alice.call("check_send_payload", msg)["code"], "not_found_or_unauthorized")
                alice.call("send_message", msg)  # Model an accepted result lost to the caller.
                status = alice.call("get_send_status", ref)
                self.assertEqual(status, {"ok": True, "state": "stored", "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'})
                self.assertEqual(alice.call("check_send_payload", msg)["state"], "matches_stored")
                self.assertEqual(alice.call("check_send_payload", {**msg, "body": 'different'})["state"], "payload_mismatch")
                self.assertEqual(bob.call("check_send_payload", msg)["code"], "unauthorized")
                self.assertEqual(alice.call("send_message", {**msg, "body": 'different'})["code"], "dedupe_conflict")
                self.assertEqual(alice.call("get_send_status", ref)["state"], "stored")  # Does not verify body.
                self.assertEqual(alice.call("get_send_status", {**ref, "dedupe_key": '3c77771d-20d9-4bbd-8984-7461c86a9742'})["code"], "not_found_or_unauthorized")
                self.assertEqual(alice.call("get_send_status", {**ref, "message_id": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})["code"], "not_found_or_unauthorized")
                self.assertEqual(alice.call("get_send_status", {**ref, "project": 'fd8b6c77-3082-448b-9ddc-d8815e08755f'})["code"], "unauthorized")
                self.assertEqual(bob.call("get_send_status", ref)["code"], "not_found_or_unauthorized")
                self.assertEqual(eve.call("get_send_status", ref)["code"], "not_found_or_unauthorized")
                pending = {**ref, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6'}
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("BEGIN IMMEDIATE")
                    conn.execute("INSERT INTO messages(project,sender,recipient,message_id,dedupe,data_class,destination,body) "
                                 "VALUES(?,?,?,?,?,?,?,?)", (project, alice_id, bob_id, 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6', "synthetic", "pilot-mailbox", "pending"))
                    self.assertEqual(alice.call("get_send_status", pending)["code"], "not_found_or_unauthorized")
                    pending_payload = {**msg, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6', "body": "pending"}
                    self.assertEqual(alice.call("check_send_payload", pending_payload)["code"], "not_found_or_unauthorized")
                    conn.commit()
                self.assertEqual(alice.call("get_send_status", pending)["state"], "stored")
                self.assertEqual(alice.call("check_send_payload", pending_payload)["state"], "matches_stored")
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("UPDATE participants SET revoked=1 WHERE id=?", (bob_id,))
                    conn.commit()
                self.assertEqual(alice.call("get_send_status", ref)["code"], "not_found_or_unauthorized")
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("UPDATE participants SET revoked=0 WHERE id=?", (bob_id,))
                    conn.execute("UPDATE grants SET revoked=1 WHERE principal=? AND action='send'", (alice_id,))
                    conn.commit()
                self.assertEqual(alice.call("get_send_status", ref)["code"], "not_found_or_unauthorized")
            finally:
                for client in clients:
                    client.close()

    def test_host_examples_use_the_same_shared_command(self):
        root = Path(__file__).resolve().parents[2] / "examples" / "shared-mailer"
        with (root / "codex.toml").open("rb") as stream:
            codex = tomllib.load(stream)["mcp_servers"]["rallysmith_pilot"]
        claude = json.loads((root / "claude.json").read_text(encoding="utf-8"))["mcpServers"]["rallysmith_pilot"]
        self.assertEqual(codex["command"], claude["command"])
        self.assertEqual(codex["args"], ["codex"])
        self.assertEqual(claude["args"], ["claude"])

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_legacy_commands_are_rejected(self):
        for command in ("init", "rotate", "rotation-status", "serve"):
            with self.subTest(command=command):
                result = subprocess.run([str(EXE), command, "unused"], capture_output=True, text=True, timeout=10)
                self.assertNotEqual(result.returncode, 0)

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_send_distinguishes_duplicate_conflicts_and_storage_failure(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-storage-") as temp:
            config = {"project_name": "storage-test", "participant_names": ["alice", "bob"],
                      "grants": [{"principal": "alice", "peer": "bob", "action": "send"}]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            db = mailbox.db
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]

            msg = {"project": project, "sender": alice_id, "recipient": bob_id,
                   "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic",
                   "destination": "pilot-mailbox", "body": "synthetic"}
            client = mailbox.client(alice_id)
            try:
                self.assertEqual(client.call("send_message", msg)["state"], "stored")
                self.assertEqual(client.call("send_message", msg)["state"], "existing")
                for payload, code in (({**msg, "body": "changed"}, "dedupe_conflict"),
                                      ({**msg, "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6'}, "message_id_conflict")):
                    result = client.request("tools/call", {"name": "send_message", "arguments": payload})
                    self.assertTrue(result.get("isError"))
                    self.assertEqual(json.loads(result["content"][0]["text"])["code"], code)
                with closing(sqlite3.connect(db)) as conn:
                    conn.execute("CREATE TRIGGER reject_test_insert BEFORE INSERT ON messages "
                                 "BEGIN SELECT RAISE(ABORT, 'synthetic storage failure'); END")
                    conn.commit()
                result = client.request("tools/call", {"name": "send_message", "arguments":
                                        {**msg, "message_id": 'f4c4b861-1449-46a1-bf5f-f2ff3553afda', "dedupe_key": 'b8fc3d7a-f1a9-4191-8541-977bb3ad63a6'}})
                self.assertTrue(result.get("isError"))
                self.assertEqual(json.loads(result["content"][0]["text"])["code"], "storage_failure")
                with closing(sqlite3.connect(db)) as conn:
                    self.assertEqual(conn.execute("SELECT count(*) FROM messages").fetchone()[0], 1)
            finally:
                client.close()

    @unittest.skipUnless(EXE.is_file(), "build the synthetic mailer to run this integration test")
    def test_two_processes_share_a_mailbox_and_respect_grants(self):
        with tempfile.TemporaryDirectory(prefix="rallysmith-test-") as temp:
            config = {"project_name": "synthetic-project",
                      "participant_names": ["alice", "bob", "eve"],
                      "grants": [{"principal": "alice", "peer": "bob", "action": "send"},
                                 {"principal": "bob", "peer": "alice", "action": "read"},
                                 {"principal": "bob", "peer": "alice", "action": "ack"}]}
            mailbox = LocalMailbox(Path(temp), config)
            project = mailbox.project
            alice_id = mailbox.ids["alice"]
            bob_id = mailbox.ids["bob"]
            eve_id = mailbox.ids["eve"]

            clients = []
            try:
                for name in (alice_id, bob_id, eve_id):
                    clients.append(mailbox.client(name))
                alice, bob, eve = clients
                msg = {"project": project, "sender": alice_id, "recipient": bob_id,
                       "message_id": '681eb190-bc44-4722-a141-c5c600c8695a', "dedupe_key": 'e1bd105e-f8c9-44c8-882e-5edb72a23e13', "data_class": "synthetic",
                       "destination": "pilot-mailbox", "body": "synthetic handoff"}
                ref = {"project": project, "message_id": '681eb190-bc44-4722-a141-c5c600c8695a'}
                self.assertEqual(alice.call("send_message", msg)["state"], "stored")
                self.assertEqual(alice.call("send_message", msg)["state"], "existing")
                self.assertEqual(bob.call("read_message", ref)["body"], "synthetic handoff")
                self.assertEqual(eve.call("read_message", ref)["code"], "not_found_or_unauthorized")
                self.assertEqual(bob.call("ack_message", ref)["state"], "acknowledged")
                self.assertEqual(bob.call("ack_message", ref)["state"], "already_acknowledged")
            finally:
                for client in clients:
                    client.close()


if __name__ == "__main__":
    unittest.main()
