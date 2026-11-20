"""Owner Activity pagination against disposable local accounts and the real HTTP server."""
from contextlib import closing
import json
import os
import sqlite3
import unittest
import urllib.parse
import uuid

import test_runtime_view as fixture
from test_shared_mailer import EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows pilot build")
class ActivityTests(unittest.TestCase):
    setUp = fixture.RuntimeViewTests.setUp
    cli = fixture.RuntimeViewTests.cli
    client = fixture.RuntimeViewTests.client
    seed_chats = fixture.RuntimeViewTests.seed_chats
    adopt = fixture.RuntimeViewTests.adopt
    ready = fixture.RuntimeViewTests.ready
    create = fixture.RuntimeViewTests.create
    serve = fixture.RuntimeViewTests.serve
    http = fixture.RuntimeViewTests.http

    def seed_history(self):
        self.ready()
        self.task = '514c5c68-9c1a-4650-87b0-3d29f3cedb8f'
        self.assertTrue(self.create(self.client(self.manager_id, bound=True))["ok"])
        self.message_ids = [str(uuid.uuid4()) for _ in range(110)]
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("DELETE FROM runtime_task_events WHERE project=?", (self.project,))
            db.executemany("INSERT INTO runtime_task_events(project,team,task_id,actor,state,revision,at) VALUES(?,?,?,?,?,?,?)",
                           [(self.project, self.team, self.task, self.developer_id, "in_progress", n, "2026-01-01T00:00:00.000Z") for n in range(1, 141)])
            db.execute("INSERT INTO runtime_task_events(project,team,task_id,actor,state,revision,at) VALUES(?,?,?,?,?,?,?)",
                       (self.project, self.team, self.task, self.reviewer_id, "ancient-only-match", 141, "2020-01-01T00:00:00.000Z"))
            for mid in self.message_ids:
                db.execute("INSERT INTO messages VALUES(?,?,?,?,?,'synthetic','pilot-mailbox','Never expose this body',?,?)",
                           (self.project, self.developer_id, self.reviewer_id, mid, mid, "2026-01-01T00:00:00.000Z", "2026-01-01T00:00:00.000Z"))
                db.execute("INSERT INTO message_envelopes VALUES(?,?,'review','Synthetic preview','2026-01-01T00:00:00.000Z','synthetic')", (self.project, mid))
            db.execute("UPDATE chat_bindings SET display_name='Friendly Developer' WHERE participant=?", (self.developer_id,))
        _, self.url = self.serve()
        status, headers, _ = self.http(self.url, path="/?" + urllib.parse.urlsplit(self.url).query)
        self.assertEqual(status, 303)
        self.headers = {"Cookie": headers["set-cookie"].split(";")[0]}

    def page(self, **query):
        query = {"project": self.project, **query}
        status, _, body = self.http(self.url, path="/api/activity?" + urllib.parse.urlencode(query), headers=self.headers)
        self.assertEqual(status, 200, body)
        return json.loads(body)

    @staticmethod
    def identity(event):
        return tuple(event.get(k) for k in ("team_id", "kind", "id", "revision", "state", "at"))

    def test_full_mixed_history_equal_timestamps_and_newer_insert(self):
        # A per-source LIMIT 100 or an offset cursor loses recorded events here.
        self.seed_history()
        with closing(sqlite3.connect(self.db)) as db:
            before = "\n".join(db.iterdump())
        first = self.page(limit=37)
        self.assertTrue(first["ok"], first)
        self.assertEqual(len(first["events"]), 37)
        self.assertTrue(first["has_more"])
        self.assertIsInstance(first["next_cursor"], str)
        events = list(first["events"])
        with closing(sqlite3.connect(self.db)) as db, db:
            self.assertEqual(before, "\n".join(db.iterdump()))
            db.execute("INSERT INTO runtime_task_events(project,team,task_id,actor,state,revision,at) VALUES(?,?,?,?,?,?,?)",
                       (self.project, self.team, self.task, self.developer_id, "newer inserted", 142, "2099-01-01T00:00:00.000Z"))
            before = "\n".join(db.iterdump())
        cursor = first["next_cursor"]
        while cursor:
            page = self.page(limit=37, cursor=cursor)
            self.assertTrue(page["ok"], page)
            self.assertEqual(page["has_more"], page["next_cursor"] is not None)
            self.assertLessEqual(len(page["events"]), 37)
            events.extend(page["events"])
            cursor = page["next_cursor"]
        self.assertEqual(len(events), len({self.identity(e) for e in events}))
        self.assertEqual([e["at"] or "" for e in events], sorted([e["at"] or "" for e in events], reverse=True))
        self.assertEqual({e["revision"] for e in events if e["kind"] == "task_report"}, set(range(1, 142)))
        for kind in ("review_message", "message_receipt", "message_ack"):
            self.assertEqual({e["id"] for e in events if e["kind"] == kind}, set(self.message_ids))
        self.assertTrue({"chat_observation", "rules_adoption"}.issubset({e["kind"] for e in events}))
        self.assertEqual({e["team_id"] for e in events}, {self.team})
        self.assertTrue(all(e["team"] for e in events))
        self.assertNotIn("Never expose this body", json.dumps(events))
        self.assertEqual(self.page(limit=1)["events"][0]["state"], "newer inserted")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(before, "\n".join(db.iterdump()))

    def test_filters_search_all_history_and_authorized_readable_labels(self):
        self.seed_history()
        old = self.page(group="tasks", text="ancient-only-match", limit=1)
        self.assertTrue(old["ok"], old)
        self.assertEqual([(e["state"], e["revision"]) for e in old["events"]], [("ancient-only-match", 141)])
        self.assertFalse(old["has_more"])
        self.assertIsNone(old["next_cursor"])
        friendly = self.page(group="messages", text="friendly developer", member=self.developer_id)
        self.assertTrue(friendly["events"])
        self.assertTrue(all(e["kind"] == "review_message" for e in friendly["events"]))
        self.assertFalse(self.page(group="team", text="ancient-only-match")["events"])
        self.assertFalse(self.page(member=self.manager_id, group="messages")["events"])

    def test_readable_kind_state_and_source_searches_reach_older_pages(self):
        # Searching the labels shown by the UI must work before page selection.
        self.seed_history()
        with closing(sqlite3.connect(self.db)) as db, db:
            db.executemany("INSERT INTO chat_rules_adoptions VALUES(?,?,1,'2018-01-01T00:00:00.000Z')",
                           [(self.bindings[self.developer_id], revision) for revision in range(2, 113)])
        cases = [("task report", "tasks", None, "task_report", 141),
                 ("in progress", "tasks", None, "task_report", 140),
                 ("rules adoption", "team", self.developer_id, "rules_adoption", 112),
                 ("message acknowledgment", "messages", None, "message_ack", 110),
                 ("explicit mcp ack", "messages", None, "message_ack", 110)]
        for text, group, member, kind, count in cases:
            with self.subTest(text=text):
                query = {"text": text, "group": group, "limit": 37}
                if member:
                    query["member"] = member
                events = []
                while True:
                    result = self.page(**query)
                    self.assertTrue(result["ok"], result)
                    events.extend(result["events"])
                    if result["next_cursor"] is None:
                        break
                    query["cursor"] = result["next_cursor"]
                self.assertEqual(len(events), count)
                self.assertEqual({e["kind"] for e in events}, {kind})
                self.assertEqual(len({e["event_key"] for e in events}), count)

    def test_every_page_authenticates_and_rejects_invalid_scope_and_cursor(self):
        self.seed_history()
        cursor = self.page(limit=1)["next_cursor"]
        self.assertEqual(self.http(self.url, path="/api/activity?project=" + self.project)[0], 401)
        self.assertEqual(self.http(self.url, path="/api/activity?project=" + self.project,
                                   headers={"Cookie": "invalid=invalid"})[0], 401)
        self.assertEqual(self.http(self.url, path="/api/activity?project=" + self.project,
                                   headers={**self.headers, "Origin": "http://foreign.invalid"})[0], 403)
        for query in ({"cursor": "broken"}, {"cursor": cursor[:-1] + ("0" if cursor[-1] != "0" else "1")},
                      {"cursor": cursor, "team": self.team}, {"cursor": cursor, "group": "tasks"},
                      {"cursor": cursor, "member": self.developer_id}, {"cursor": cursor, "text": "changed"},
                      {"team": str(uuid.uuid4())}, {"project": str(uuid.uuid4())}, {"member": str(uuid.uuid4())},
                      {"team": "malformed"}, {"project": "malformed"}, {"limit": 0}, {"limit": 101}, {"group": "surprise"}):
            result = self.page(**query)
            self.assertFalse(result["ok"], (query, result))
            self.assertNotIn("events", result)
        resumed = self.page(limit=10, cursor=cursor)
        self.assertTrue(resumed["ok"], resumed)

    def test_assignment_history_uses_tasks_group_without_source_truncation(self):
        self.seed_history()
        ids = [str(uuid.uuid4()) for _ in range(120)]
        with closing(sqlite3.connect(self.db)) as db, db:
            for request_id in ids:
                record = json.dumps({"manager_id": self.manager_id, "created_at": "2019-01-01T00:00:00.000Z"})
                db.execute("INSERT INTO first_assignment_requests VALUES(?,?,?,?)", (self.project, self.team, request_id, record))
                db.execute("INSERT INTO first_assignment_observations VALUES(?,?,?,?,?)",
                           (self.project, self.team, request_id, str(uuid.uuid4()), "2019-01-01T00:00:01.000Z"))
        first = self.page(group="tasks", text="prompt_prepared", limit=100)
        self.assertEqual(len(first["events"]), 100)
        second = self.page(group="tasks", text="prompt_prepared", limit=100, cursor=first["next_cursor"])
        self.assertEqual({e["id"] for e in first["events"] + second["events"]}, set(ids))
        self.assertFalse(second["has_more"])
        observed = self.page(group="tasks", text="question_observed", limit=100)
        self.assertEqual(len(observed["events"]), 100)
        self.assertFalse(self.page(group="team", text="prompt_prepared")["events"])

    def test_owner_notices_adoptions_and_team_scope_keep_distinct_stable_events(self):
        self.seed_history()
        _, _, raw = self.http(self.url, headers=self.headers)
        csrf = json.loads(raw.decode().split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        change = {"project": self.project, "team": self.team, "task_id": self.task,
                  "expected_revision": 1, "status": "in_progress", "notify": True}
        status, _, raw = self.http(self.url, "POST", "/api/task", {**self.headers, "Content-Type": "application/json", "X-Rallysmith-CSRF": csrf}, json.dumps(change))
        self.assertEqual(status, 200, raw)
        changed = json.loads(raw)
        self.assertTrue(changed["ok"], changed)
        [notice] = changed["notices"]
        developer = self.client(self.developer_id, bound=True)
        for tool in ("mark_received", "ack_message"):
            result = developer.call(tool, {"project": self.project, "message_id": notice["message_id"]})
            self.assertTrue(result["ok"], result)
        binding = self.bindings[self.developer_id]
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("INSERT INTO chat_rules_adoptions VALUES(?,1,2,'2019-01-01T00:00:00.000Z')", (binding,))
            db.execute("INSERT INTO chat_onboarding_observations VALUES(?,'failed','synthetic_observation','2019-01-01T00:00:00.000Z')", (binding,))
        actions = self.page(group="tasks", text="owner_workspace")
        self.assertEqual([(e["kind"], e["state"]) for e in actions["events"]], [("owner_action", "status: todo -> in_progress")])
        owner_messages = self.page(group="messages", text=notice["message_id"])
        self.assertEqual({e["kind"] for e in owner_messages["events"]}, {"message_stored", "message_receipt", "message_ack"})
        stored = next(e for e in owner_messages["events"] if e["kind"] == "message_stored")
        self.assertEqual(stored["source"], "owner_workspace")
        adoptions = self.page(group="team", text="adopted", member=self.developer_id)["events"]
        self.assertEqual(len(adoptions), 2)
        self.assertEqual({e["id"] for e in adoptions}, {binding})
        self.assertEqual(len({e["event_key"] for e in adoptions}), 2)
        self.assertEqual(len(self.page(group="team", text="synthetic_observation")["events"]), 1)

        other_team = str(uuid.uuid4())
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("INSERT INTO teams VALUES(?,?,?,1,'Other Team')", (self.project, other_team, self.reviewer_id))
            db.execute("INSERT INTO team_members(project,team,participant,required,active,binding_generation) VALUES(?,?,?,1,1,1)", (self.project, other_team, self.reviewer_id))
        scoped = self.page(team=other_team, group="messages", text=self.message_ids[0])["events"]
        self.assertEqual({e["team_id"] for e in scoped}, {other_team})
        self.assertEqual(len(scoped), 3)
        self.assertFalse(self.page(team=other_team, text=notice["message_id"])["events"])
        shared = self.page(group="messages", text=self.message_ids[0])["events"]
        self.assertEqual(len(shared), 6)
        self.assertEqual(len({e["event_key"] for e in shared}), 6)
