"""Owner chat-adapter boundaries; ordinary tests never contact model hosts."""
import json
import os
from pathlib import Path
import subprocess
import queue
import threading
import tempfile
import unittest

from test_shared_mailer import EXE
from jsonschema import Draft202012Validator, FormatChecker


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows pilot build")
class TeamChatsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="rallysmith-chats-")
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.env = {**os.environ, "LOCALAPPDATA": str(self.base)}
        r = self.cli("start-team-local", "Chat Fixture", "small-team", text="\n" * 10 + "CREATE\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        proposal = json.loads(r.stdout.splitlines()[-1])["setup"]["proposal"]
        self.project, self.team = proposal["project_id"], proposal["team_id"]
        self.manager_id, self.developer_id, self.reviewer_id = (
            member["participant_id"] for member in proposal["members"]
        )
        self.db = self.base / "Rallysmith/rallysmith.sqlite"

    def cli(self, *args, text=None):
        return subprocess.run([str(EXE), *args], input=text, env=self.env,
                              text=True, encoding="utf-8", capture_output=True, timeout=20)

    def test_empty_chat_state_is_truthful_and_cancel_creates_no_sessions(self):
        r = self.cli("get-team-chats-local", self.project, self.team)
        self.assertEqual(r.returncode, 0, r.stderr)
        record = json.loads(r.stdout)
        schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/chat-state.schema.json").read_text())
        Draft202012Validator.check_schema(schema)
        self.assertEqual(list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(record)), [])
        self.assertEqual(record["chats"], [])
        self.assertFalse(record["all_created"])
        self.assertEqual(record["native_sidebar_nesting"], "not_supported")
        r = self.cli("create-team-chats-local", self.project, self.team, str(self.base), text="CANCEL\n")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(json.loads(r.stdout.splitlines()[-1])["state"], "cancelled")
        self.assertEqual(json.loads(self.cli("get-team-chats-local", self.project, self.team).stdout)["chats"], [])

    def test_invalid_team_workspace_or_early_eof_does_not_launch(self):
        for args in ((self.project, '090944c8-9df1-419d-a553-8b80d65be61c', str(self.base)),
                     (self.project, self.team, str(self.base / '090944c8-9df1-419d-a553-8b80d65be61c')),
                     (self.project, self.team, str(self.base))):
            r = self.cli("create-team-chats-local", *args, text="")
            self.assertNotEqual(r.returncode, 0)
        self.assertEqual(json.loads(self.cli("get-team-chats-local", self.project, self.team).stdout)["chats"], [])

    def test_interrupted_claim_is_not_recreated(self):
        env = {**self.env, "RALLYSMITH_PILOT_CHECKPOINT": "chat-after-claim"}
        p = subprocess.Popen([str(EXE), "create-team-chats-local", self.project, self.team, str(self.base)],
                             env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                             stderr=subprocess.PIPE, text=True, encoding="utf-8")
        lines = queue.Queue()
        reader = threading.Thread(target=lambda: [lines.put(x.strip()) for x in p.stderr], daemon=True)
        reader.start()
        try:
            p.stdin.write("CREATE CHATS\n"); p.stdin.close()
            self.assertEqual(lines.get(timeout=10), "CHECKPOINT:chat-after-claim")
        finally:
            if p.poll() is None: p.kill()
            p.wait(timeout=10); reader.join(timeout=5); p.stderr.close()
        record = json.loads(self.cli("get-team-chats-local", self.project, self.team).stdout)
        self.assertFalse(record["all_created"])
        self.assertEqual(len(record["chats"]), 1)
        self.assertEqual(record["chats"][0]["state"], "creating")
        self.assertIsNone(record["chats"][0]["host_chat_id"])
        self.assertEqual(json.loads(self.cli("reconcile-team-chat-local", self.project, self.team, self.manager_id).stdout)["chats"], record["chats"])
