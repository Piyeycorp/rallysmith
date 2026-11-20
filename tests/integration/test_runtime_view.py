"""Runtime state through real MCP; host observations below are explicit synthetic fixtures."""
import json
import hashlib
import os
import sqlite3
import unittest
from uuid import uuid4
from pathlib import Path
from jsonschema import Draft202012Validator, FormatChecker
from contextlib import closing
import test_team_onboarding as fixture
from test_shared_mailer import EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows pilot build")
class RuntimeViewTests(unittest.TestCase):
    setUp = fixture.TeamOnboardingTests.setUp
    cli = fixture.TeamOnboardingTests.cli
    client = fixture.TeamOnboardingTests.client
    seed_chats = fixture.TeamOnboardingTests.seed_chats
    adopt = fixture.TeamOnboardingTests.adopt

    def validate(self,name,record):
        schema=json.loads((Path(__file__).resolve().parents[2]/"tests/integration/schemas/runtime.schema.json").read_text())
        Draft202012Validator.check_schema(schema)
        self.assertEqual(list(Draft202012Validator({"$defs":schema["$defs"],"$ref":"#/$defs/"+name},format_checker=FormatChecker()).iter_errors(record)),[])

    def ready(self):
        self.seed_chats()
        for who in self.bindings: self.adopt(self.client(who, bound=True))

    def create(self, c, task='514c5c68-9c1a-4650-87b0-3d29f3cedb8f', owner=None, status=None):
        request = {"project":self.project, "team":self.team, "task_id":task,
                   "request_id":task,"title":"<img src=x onerror=alert(1)>","goal":"Synthetic goal",
                   "owner":owner or self.developer_id,"scope":"One synthetic file", "acceptance_criteria":["Evidence reported"]}
        if status: request["status"] = status
        return c.call("record_team_task", request)

    def test_registered_team_board_is_available_without_grant_backfill(self):
        ref = {"project": self.project, "team": self.team}
        for _ in range(2):
            c = self.client(self.manager_id)
            result = c.call("get_runtime_view", ref)
            self.assertTrue(result["ok"], result)
            view = result["runtime_view"]
            self.assertEqual(view["tasks"], [])
            self.assertEqual(view["freshness"]["mode"], "snapshot")
            self.assertFalse(view["team_status"]["ready_for_assignment"])
            self.assertEqual(view["columns"], ["backlog", "todo", "in_progress", "in_review", "done", "deferred"])
            self.validate("runtime_view", view)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM runtime_grants WHERE project=?", (self.project,)).fetchone()[0], 0)
        self.assertFalse(c.call("get_runtime_view", {**ref, "project": "91ff9e4e-b2f5-4f31-b01d-9baa470aa7a4"})["ok"])
        self.assertFalse(c.call("get_runtime_view", {**ref, "team": "91ff9e4e-b2f5-4f31-b01d-9baa470aa7a4"})["ok"])

    def test_obsolete_board_enable_command_is_rejected(self):
        result = self.cli("enable-runtime-view-local", self.project, self.team, text="ENABLE VIEW AND TASKS\n")
        self.assertNotEqual(result.returncode, 0)

    def test_dashboard_routes_require_the_session_and_serve_the_page_on_reload(self):
        from urllib.parse import urlsplit
        _, url = self.serve()
        routes = (f"/projects/{self.project}/teams/{self.team}/messages", "/archived")
        for route in routes:
            self.assertEqual(self.http(url, path=route)[0], 401)
        status, headers, _ = self.http(url, path="/?" + urlsplit(url).query)
        self.assertEqual(status, 303)
        cookie = {"Cookie": headers["set-cookie"].split(";")[0]}
        for route in routes:
            status, headers, body = self.http(url, path=route, headers=cookie)
            self.assertEqual(status, 200)
            self.assertIn("text/html", headers["content-type"])
            self.assertIn(b'id="snapshot"', body)
            self.assertIn("script-src 'nonce-", headers["content-security-policy"])
            self.assertEqual(self.http(url, method="POST", path=route, headers=cookie)[0], 403)
        self.assertEqual(self.http(url, path="/api/not-a-route", headers=cookie)[0], 404)

    def test_task_authority_cas_idempotency_and_explicit_completion(self):
        self.ready()
        manager, developer, reviewer = [self.client(x, bound=True) for x in self.bindings]
        first = self.create(manager)
        self.assertTrue(first["ok"], first)
        self.validate("task",first["task"])
        self.assertEqual(first, self.create(manager))
        self.assertFalse(self.create(developer, '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9')["ok"])
        change = {"project":self.project,"team":self.team,"task_id":'514c5c68-9c1a-4650-87b0-3d29f3cedb8f',"request_id":'30b0a577-fd5d-4584-8b9c-7a582dcfa46f',
                  "expected_revision":1,"status":"in_progress","blocker":None,"candidate":None,"evidence":[]}
        self.assertFalse(reviewer.call("update_team_task", change)["ok"])
        updated = developer.call("update_team_task", change)
        self.assertEqual(updated["task"]["revision"], 2)
        self.assertEqual(updated, developer.call("update_team_task", change))
        self.assertEqual(developer.call("update_team_task", {**change,"request_id":'e2028c7f-997f-4a1b-b883-8fcf9d8dfb58'})["code"],"revision_conflict")
        done = {**change,"request_id":'7b1e2b16-df13-4dd7-8c83-b6933d20b789',"expected_revision":2,"status":'done'}
        self.assertEqual(developer.call("update_team_task", done)["code"],"completion_evidence_required")
        artifact = developer.call("put_artifact", {"project":self.project,"artifact_id":'b3106a11-0f15-4f44-ad68-3f60f809cc4e',"recipient":self.manager_id,"candidate":"candidate-1","artifact_type":"evidence","content_hex":"6869"})
        self.assertTrue(artifact["ok"])
        completed = developer.call("update_team_task", {**done,"candidate":"candidate-1","evidence":[{"kind":"artifact","id":'b3106a11-0f15-4f44-ad68-3f60f809cc4e'}]})
        self.assertEqual(completed["task"]["status"], 'done')
        self.assertEqual(completed["task"]["verification"], "reported_not_independently_verified")
        view = manager.call("get_runtime_view", {"project":self.project,"team":self.team})["runtime_view"]
        self.assertEqual(view["tasks"][0]["status"], 'done')
        self.validate("runtime_view",view)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE grants SET revoked=1 WHERE principal=? AND peer=? AND action='artifact_write'", (self.developer_id, self.manager_id));db.commit()
        replay=developer.call("update_team_task",{**done,"candidate":"candidate-1","evidence":[{"kind":"artifact","id":'b3106a11-0f15-4f44-ad68-3f60f809cc4e'}]})
        self.assertEqual(replay["code"],"evidence_unavailable")
        for alteration in ("UPDATE participants SET expires_at=0 WHERE id=?", "UPDATE team_members SET active=0 WHERE participant=?"):
            with closing(sqlite3.connect(self.db)) as db:
                db.execute("UPDATE grants SET revoked=0");db.execute("UPDATE participants SET expires_at=4102444800");db.execute("UPDATE team_members SET active=1");db.execute(alteration, (self.manager_id,));db.commit()
            self.assertEqual(developer.call("update_team_task",{**done,"candidate":"candidate-1","evidence":[{"kind":"artifact","id":'b3106a11-0f15-4f44-ad68-3f60f809cc4e'}]})["code"],"evidence_unavailable")

    def test_manager_completion_artifact_is_atomic_and_bound_to_the_reviewed_task(self):
        self.ready()
        manager = self.client(self.manager_id, bound=True)
        member = self.client(self.developer_id, bound=True)
        unbound = self.client(self.manager_id)
        ref = {"project": self.project, "team": self.team}
        task_id, other_task, artifact_id = (str(uuid4()) for _ in range(3))
        self.assertTrue(self.create(manager, task_id, owner=self.manager_id)["ok"])
        self.assertTrue(self.create(manager, other_task)["ok"])
        tools = manager.request("tools/list", {})["tools"]
        schema = next(t["inputSchema"] for t in tools if t["name"] == "update_team_task")
        self.assertIn("completion_artifact", schema["properties"])
        review = {**ref, "task_id": task_id, "request_id": str(uuid4()), "expected_revision": 1,
                  "status": "in_review", "candidate": "fixture-review-1", "evidence": []}
        body = b"Synthetic owner-approved completion record"
        done = {**review, "request_id": str(uuid4()), "expected_revision": 2, "status": "done",
                "completion_artifact": {"artifact_id": artifact_id, "content_hex": body.hex()}}
        self.assertEqual(list(Draft202012Validator(schema).iter_errors(done)), [])
        self.assertEqual(manager.call("update_team_task", {**done, "expected_revision": 1})["code"],
                         "review_candidate_required")
        self.assertTrue(manager.call("update_team_task", review)["ok"])
        self.assertEqual(manager.call("update_team_task", {**done, "candidate": "another-candidate"})["code"],
                         "review_candidate_required")
        self.assertEqual(manager.call("update_team_task", {**done, "expected_revision": 1})["code"],
                         "revision_conflict")
        self.assertEqual(unbound.call("update_team_task", done)["code"], "chat_binding_required")
        self.assertEqual(member.call("update_team_task", {**done, "task_id": other_task})["code"],
                         "unauthorized")
        self.assertEqual(manager.call("update_team_task", {**done, "task_id": other_task})["code"],
                         "unauthorized")
        for field in ("project", "team"):
            self.assertFalse(manager.call("update_team_task", {**done, field: str(uuid4())})["ok"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM artifacts").fetchone()[0], 0)

        completed = manager.call("update_team_task", done)
        self.assertTrue(completed["ok"], completed)
        digest = hashlib.sha256(body).hexdigest()
        evidence = {"kind": "artifact", "id": artifact_id, "candidate": review["candidate"],
                    "content_sha256": digest}
        self.assertEqual(completed["task"]["status"], "done")
        self.assertEqual(completed["task"]["verification"], "reported_not_independently_verified")
        self.assertEqual(completed["task"]["evidence"], [evidence])
        self.validate("task", completed["task"])
        self.assertEqual(manager.call("update_team_task", done), completed)
        changed = {**done, "completion_artifact": {**done["completion_artifact"], "content_hex": "00"}}
        self.assertEqual(manager.call("update_team_task", changed)["code"], "dedupe_conflict")
        view = manager.call("get_runtime_view", ref)["runtime_view"]
        self.assertEqual(next(t for t in view["tasks"] if t["task_id"] == task_id)["evidence"], [evidence])
        self.assertEqual(view["artifacts"], [])
        self.assertEqual(member.call("get_runtime_view", ref)["runtime_view"]["tasks"][0]["evidence"], [])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT sha256,content FROM artifacts").fetchall(), [(digest, body)])
            replay_payload = db.execute("SELECT payload FROM runtime_task_requests WHERE request_id=?",
                                        (done["request_id"],)).fetchone()[0]
            self.assertIn(digest, replay_payload)
            self.assertNotIn(body.hex(), replay_payload)

        # A matching candidate alone cannot move the artifact to a different task.
        cross_task = {key: value for key, value in done.items() if key != "completion_artifact"}
        cross_task.update(task_id=other_task, request_id=str(uuid4()), expected_revision=1,
                          evidence=[{"kind": "artifact", "id": artifact_id}])
        self.assertEqual(manager.call("update_team_task", cross_task)["code"], "evidence_unavailable")

    def test_task_completion_artifact_stays_out_of_the_peer_mailbox_even_with_self_grants(self):
        self.ready()
        manager = self.client(self.manager_id, bound=True)
        ref = {"project": self.project, "team": self.team}
        task_id, artifact_id = str(uuid4()), str(uuid4())
        self.assertTrue(self.create(manager, task_id, owner=self.manager_id)["ok"])
        peer_artifact = {"project": self.project, "recipient": self.manager_id, "artifact_id": str(uuid4()),
                         "candidate": "fixture-1", "artifact_type": "evidence", "content_hex": "6162"}
        self.assertEqual(manager.call("put_artifact", peer_artifact)["code"], "unauthorized")
        review = {**ref, "task_id": task_id, "request_id": str(uuid4()), "expected_revision": 1,
                  "status": "in_review", "candidate": peer_artifact["candidate"], "evidence": []}
        self.assertTrue(manager.call("update_team_task", review)["ok"])
        done = {**review, "request_id": str(uuid4()), "expected_revision": 2, "status": "done",
                "completion_artifact": {"artifact_id": artifact_id, "content_hex": "6364"}}
        self.assertTrue(manager.call("update_team_task", done)["ok"])
        with closing(sqlite3.connect(self.db)) as db:
            for action in ("artifact_write", "artifact_read", "send"):
                db.execute("INSERT INTO grants(project,principal,peer,action) VALUES(?,?,?,?)",
                           (self.project, self.manager_id, self.manager_id, action))
            db.commit()
        self.assertEqual(manager.call("get_artifact", {"project": self.project, "artifact_id": artifact_id})["code"],
                         "not_found_or_unauthorized")
        reserved_type = f"task-completion:{self.team}:{task_id}"
        self.assertEqual(manager.call("put_artifact", {**peer_artifact, "artifact_type": reserved_type})["code"],
                         "invalid_request")
        send = {"project": self.project, "sender": self.manager_id, "recipient": self.manager_id,
                "message_id": str(uuid4()), "dedupe_key": str(uuid4()), "data_class": "synthetic",
                "body": "Fixture attachment", "artifact_ids": [artifact_id]}
        self.assertEqual(manager.call("send_message", send)["code"], "artifact_not_available")

    def test_view_filters_tasks_peer_messages_artifacts_and_revoked_grants(self):
        self.ready()
        manager, developer, reviewer = [self.client(x, bound=True) for x in self.bindings]
        self.create(manager)
        self.create(manager, 'ba4895bc-15c6-4c69-a546-71ddd85f38d3', owner=self.reviewer_id)
        msg = {"project":self.project,"sender":self.developer_id,"recipient":self.reviewer_id,"message_id":'26b3a859-cf26-4f94-a514-5ff285ce32ed',"dedupe_key":'26b3a859-cf26-4f94-a514-5ff285ce32ed',"data_class":"synthetic","destination":"pilot-mailbox","body":"private synthetic bytes"}
        developer.call("send_message", msg)
        ref={"project":self.project,"team":self.team}
        mview=manager.call("get_runtime_view",ref)["runtime_view"]
        self.assertNotIn('26b3a859-cf26-4f94-a514-5ff285ce32ed',json.dumps(mview))
        dview=developer.call("get_runtime_view",ref)["runtime_view"]
        self.assertEqual([t["task_id"] for t in dview["tasks"]],['514c5c68-9c1a-4650-87b0-3d29f3cedb8f'])
        self.assertIn('26b3a859-cf26-4f94-a514-5ff285ce32ed',json.dumps(dview))
        self.assertNotIn("private synthetic bytes",json.dumps(dview))
        reader = self.client(self.developer_id)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE team_members SET active=0 WHERE project=? AND participant=?", (self.project, self.developer_id));db.commit()
        self.assertEqual(reader.call("get_runtime_view",ref)["code"],"unauthorized")
        self.assertFalse(developer.call("get_runtime_view",ref)["ok"])

    def test_export_is_private_snapshot_and_untrusted_text_is_not_script(self):
        self.ready(); self.create(self.client(self.manager_id, bound=True))
        r=self.cli("export-team-view-local",self.project,self.team)
        self.assertEqual(r.returncode,0,r.stderr)
        output=json.loads(r.stdout)
        from pathlib import Path
        path=Path(output["path"])
        self.assertTrue(path.parent.samefile(self.base/f"Rallysmith/mailboxes/{self.project}"))
        html=path.read_text(encoding="utf-8")
        self.assertNotIn("<img src=x",html)
        self.assertIn("\\u003cimg",html)
        self.assertIn("Content-Security-Policy",html)
        # The React app renders agent text as text. React DOM itself mentions innerHTML, so check
        # for the compiled form of app code opting out (dangerouslySetInnerHTML: {__html}) instead.
        self.assertIn('<div id="root"></div>',html)
        self.assertNotIn("dangerouslySetInnerHTML:",html)
        self.assertIn("Read-only snapshot",html)
        self.assertNotIn((path.parent / "credentials" / f"{self.manager_id}.token").read_text(), html)

    def test_changed_rules_block_stale_task_reporting(self):
        self.ready()
        manager, dev=self.client(self.manager_id,bound=True),self.client(self.developer_id,bound=True)
        self.create(manager)
        ref={"project":self.project,"team":self.team}
        r=self.cli("approve-team-rules-local",self.project,self.team,text=json.dumps({"approval_id":'794dcb5c-b052-4090-9405-c36233c476b2',"publisher":self.manager_id,"expected_revision":1,"content":"New synthetic rules","owner_decision_ref":'8cf7c0b8-3154-46d4-887d-7af6dbd91052',"expires_at":4102444800}))
        self.assertEqual(r.returncode,0,r.stderr)
        manager.call("publish_team_rules",{**ref,"request_id":'794dcb5c-b052-4090-9405-c36233c476b2',"approval_id":'794dcb5c-b052-4090-9405-c36233c476b2',"expected_revision":1,"content":"New synthetic rules"})
        update={**ref,"task_id":'514c5c68-9c1a-4650-87b0-3d29f3cedb8f',"request_id":'51559acf-77c7-450f-bc78-9fb7a914020b',"expected_revision":1,"status":"in_progress","blocker":None,"candidate":None,"evidence":[]}
        self.assertEqual(dev.call("update_team_task",update)["code"],"rules_adoption_required")

    def test_board_role_and_membership_changes_apply_on_each_request(self):
        self.ready()
        manager = self.client(self.manager_id, bound=True)
        self.assertTrue(self.create(manager)["ok"])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE teams SET manager=?,roster_revision=roster_revision+1 WHERE project=? AND team=?", (self.reviewer_id, self.project, self.team))
        self.assertEqual(self.create(manager, '91ff9e4e-b2f5-4f31-b01d-9baa470aa7a4')["code"], "unauthorized")
        view = manager.call("get_runtime_view", {"project": self.project, "team": self.team})["runtime_view"]
        self.assertEqual(view["access"], "own_tasks_and_messages")
        reader = self.client(self.manager_id)
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE team_members SET active=0 WHERE project=? AND team=? AND participant=?", (self.project, self.team, self.manager_id))
        self.assertEqual(reader.call("get_runtime_view", {"project": self.project, "team": self.team})["code"], "unauthorized")
        self.assertFalse(manager.call("get_runtime_view", {"project": self.project, "team": self.team})["ok"])

    def test_question_observations_count_toward_activity_truncation(self):
        self.ready();manager=self.client(self.manager_id,bound=True);self.create(manager)
        ref={"project":self.project,"team":self.team}
        prepared=manager.call("request_first_assignment",ref)["assignment_request"]
        with closing(sqlite3.connect(self.db)) as db:
            db.executemany("INSERT INTO runtime_task_events(project,team,task_id,actor,state,revision) VALUES(?,?,'514c5c68-9c1a-4650-87b0-3d29f3cedb8f',?,'todo',?)",[(self.project, self.team, self.manager_id, i) for i in range(2,94)])
            host=db.execute("SELECT host_id FROM chat_bindings WHERE participant=?", (self.manager_id,)).fetchone()[0]
            db.execute("INSERT INTO first_assignment_observations(project,team,request_id,host_id) VALUES(?,?,?,?)",(self.project,self.team,prepared["request_id"],host));db.commit()
        view=manager.call("get_runtime_view",ref)["runtime_view"]
        self.assertEqual(len(view["activity"]),100)
        self.assertTrue(view["limits"]["activity_truncated"])

    def test_backlog_and_review_lanes_keep_explicit_rules(self):
        self.ready()
        manager, developer = self.client(self.manager_id, bound=True), self.client(self.developer_id, bound=True)
        self.assertEqual(self.create(manager, "bad", status='done')["code"], "invalid_request")
        backlog = self.create(manager, '514c5c68-9c1a-4650-87b0-3d29f3cedb8f', status="backlog")
        self.assertTrue(backlog["ok"], backlog)
        self.assertEqual(backlog["task"]["status"], "backlog")
        self.assertEqual(backlog["task"]["contract_version"], "0.8")
        self.validate("task", backlog["task"])
        change = {"project":self.project,"team":self.team,"task_id":'514c5c68-9c1a-4650-87b0-3d29f3cedb8f',"request_id":'f328ceb5-d763-44e1-8e56-2b0e30feca17',"expected_revision":1,
                  "status":"in_review","blocker":None,"candidate":None,"evidence":[]}
        self.assertEqual(developer.call("update_team_task", change)["code"], "review_candidate_required")
        self.assertEqual(developer.call("update_team_task", {**change,"request_id":'956ca12b-65bb-4ab3-aff3-bf351ea6cba8',"status":"blocked"})["code"], "invalid_request")
        review = developer.call("update_team_task", {**change,"request_id":'0dbf6894-680b-42b7-9bbd-6aadd652c194',"candidate":"candidate-1","blocker":"Waiting for reviewer"})
        self.assertEqual(review["task"]["status"], "in_review")
        self.assertEqual(review["task"]["blocker"], "Waiting for reviewer")
        view = manager.call("get_runtime_view", {"project":self.project,"team":self.team})["runtime_view"]
        self.assertEqual(view["contract_version"], "0.8")
        self.validate("runtime_view", view)

    def test_workspace_export_includes_registered_teams_without_enablement(self):
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE teams SET name=? WHERE project=? AND team=?",
                       ("Build <Team>", self.project, self.team))
        r = self.cli("export-workspace-local")
        self.assertEqual(r.returncode, 0, r.stderr)
        output = json.loads(r.stdout)
        path = Path(output["path"])
        self.assertTrue(path.parent.samefile(self.base / "Rallysmith"))
        html = path.read_text(encoding="utf-8")
        data = json.loads(html.split('id="snapshot">', 1)[1].split("</script>", 1)[0])
        self.validate("workspace", data)
        [project] = [p for p in data["projects"] if p["project_id"] == self.project]
        self.assertEqual(project["project_name"], "Chat Fixture")
        self.assertEqual(project["teams"][0]["team_name"], "Build <Team>")
        self.assertEqual([t["state"] for t in project["teams"]], ["available"])
        self.assertEqual(project["teams"][0]["view"]["tasks"], [])
        self.ready(); self.create(self.client(self.manager_id, bound=True), '514c5c68-9c1a-4650-87b0-3d29f3cedb8f', status="backlog")
        r = self.cli("export-workspace-local")
        self.assertEqual(r.returncode, 0, r.stderr)
        html = Path(json.loads(r.stdout)["path"]).read_text(encoding="utf-8")
        self.assertNotIn("<img src=x", html)
        self.assertIn("\\u003cimg", html)
        self.assertIn("Content-Security-Policy", html)
        self.assertNotIn("dangerouslySetInnerHTML:", html)
        self.assertNotIn((self.base/f"Rallysmith/mailboxes/{self.project}/credentials/{self.manager_id}.token").read_text(), html)
        data = json.loads(html.split('id="snapshot">', 1)[1].split("</script>", 1)[0])
        self.validate("workspace", data)
        [project] = [p for p in data["projects"] if p["project_id"] == self.project]
        [team] = project["teams"]
        self.assertEqual(team["state"], "available")
        self.assertEqual(team["team_name"], "Build <Team>")
        self.assertEqual(team["view"]["project_name"], "Chat Fixture")
        self.assertEqual(team["view"]["team_name"], "Build <Team>")
        self.assertEqual([t["status"] for t in team["view"]["tasks"]], ["backlog"])
        self.assertEqual(self.cli("export-workspace-local", "extra").returncode == 0, False)

    def test_ui_flag_uses_requested_loopback_port_and_reports_conflicts(self):
        import socket
        from urllib.parse import urlsplit

        with socket.socket() as occupied:
            occupied.bind(("127.0.0.1", 0))
            occupied.listen()
            port = str(occupied.getsockname()[1])
            conflict = self.cli("--web", "--port", port, "--no-open")
            self.assertNotEqual(conflict.returncode, 0)
            self.assertIn(f"127.0.0.1:{port}", conflict.stderr)
        for invalid in ("0", "65536", "oops"):
            self.assertNotEqual(self.cli("--web", "--port", invalid, "--no-open").returncode, 0)
        _, url = self.serve("--web", "--port", port)
        self.assertEqual((urlsplit(url).hostname, urlsplit(url).port), ("127.0.0.1", int(port)))
        self.assertEqual(self.http(url, path="/?" + urlsplit(url).query)[0], 303)

    def test_ui_console_output_is_readable_and_plain_when_redirected(self):
        from urllib.parse import urlsplit

        process, url = self.serve()
        output = process.startup_output
        self.assertTrue(output.startswith("Rallysmith UI is running\n\n"), output)
        self.assertIn(f"  Address:        http://127.0.0.1:{urlsplit(url).port}/\n", output)
        self.assertNotIn("Idle shutdown", output)
        self.assertIn("Keep this window open.\n\nStop the UI from the browser.\n", output)
        self.assertNotIn("Q  Quit", output)
        self.assertIn("Open this link in your browser:\n" + url, output)
        self.assertNotIn("Opening your browser", output)
        self.assertNotIn("\x1b[", output)
        self.assertNotIn('"ok"', output)
        status, headers, _ = self.http(url, path="/?" + urlsplit(url).query)
        self.assertEqual(status, 303)
        cookie = {"Cookie": headers["set-cookie"].split(";")[0]}
        _, _, page = self.http(url, headers=cookie)
        csrf = json.loads(page.decode("utf-8").split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        self.assertEqual(self.http(url, "POST", "/api/stop", {**cookie, "Content-Type": "application/json", "X-Rallysmith-CSRF": csrf}, "{}")[0], 200)
        process.wait(timeout=10)
        self.assertEqual(process.returncode, 0)
        self.assertEqual(process.stdout.read().strip(), "Rallysmith UI stopped.")

    def test_owner_workspace_lists_all_project_messages_without_widening_agent_access(self):
        import uuid
        from urllib.parse import urlsplit

        self.ready()
        other_team, other_manager = [str(uuid.uuid4()) for _ in range(2)]
        other = self.cli("start-team-local", "Other Project", "small-team", text="\n" * 10 + "CREATE\n")
        self.assertEqual(other.returncode, 0, other.stderr)
        foreign = json.loads(other.stdout.splitlines()[-1])["setup"]["proposal"]
        foreign_project = foreign["project_id"]
        foreign_sender, foreign_recipient = [m["participant_id"] for m in foreign["members"][:2]]
        private_ids = [str(uuid.uuid4()) for _ in range(151)]
        report_id, exchange_id, foreign_id = [str(uuid.uuid4()) for _ in range(3)]
        private_body = "Private synthetic message\n  <img src=x onerror=alert(1)>\nUTF-8: café 🧪\n"
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("INSERT INTO participants SELECT project,?,?,0,1,expires_at FROM participants WHERE project=? AND id=?",
                       (other_manager, hashlib.sha256(uuid.uuid4().bytes).digest(), self.project, self.manager_id))
            self.assertEqual(db.execute("SELECT typeof(verifier),length(verifier) FROM participants WHERE project=? AND id=?",
                                        (self.project, other_manager)).fetchone(), ("blob", 32))
            db.execute("INSERT INTO teams(project,team,name,manager,roster_revision) VALUES(?,?,?,?,1)",
                       (self.project, other_team, "Other team", other_manager))
            db.execute("INSERT INTO team_members(project,team,participant,required,binding_generation,active) VALUES(?,?,?,1,1,1)",
                       (self.project, other_team, other_manager))
            for action in ("send", "read", "receipt", "ack"):
                db.execute("INSERT INTO grants(project,principal,peer,action) VALUES(?,?,?,?)",
                           (self.project, self.manager_id, other_manager, action))
            rows = [(self.project, self.developer_id, self.reviewer_id, mid, mid, private_body) for mid in private_ids]
            rows += [(self.project, self.reviewer_id, self.manager_id, report_id, report_id, "report body"),
                     (self.project, self.manager_id, other_manager, exchange_id, exchange_id, "manager exchange body"),
                     (foreign_project, foreign_sender, foreign_recipient, foreign_id, foreign_id, "foreign project body")]
            db.executemany("INSERT INTO messages(project,sender,recipient,message_id,dedupe,data_class,destination,body) VALUES(?,?,?,?,?,'synthetic','pilot-mailbox',?)", rows)
            db.execute("UPDATE messages SET receipt_at='2026-11-14T01:00:00.000Z',ack_at='2026-11-14T01:00:01.000Z' WHERE message_id=?", (report_id,))

        expected = set(private_ids + [report_id, exchange_id])
        result = self.cli("export-workspace-local")
        self.assertEqual(result.returncode, 0, result.stderr)
        html = Path(json.loads(result.stdout)["path"]).read_text(encoding="utf-8")
        data = json.loads(html.split('id="snapshot">', 1)[1].split("</script>", 1)[0])
        self.validate("workspace", data)
        project = next(p for p in data["projects"] if p["project_id"] == self.project)
        self.assertIn("messages", project)
        self.assertEqual({m["message_id"] for m in project["messages"]}, expected)
        self.assertEqual(len(project["messages"]), len(expected))
        exchange = next(m for m in project["messages"] if m["message_id"] == exchange_id)
        self.assertEqual(set(exchange["team_ids"]), {self.team, other_team})
        report = next(m for m in project["messages"] if m["message_id"] == report_id)
        self.assertEqual((report["state"], report["receipt_at"], report["acknowledged_at"]),
                         ("acknowledged", "2026-11-14T01:00:00.000Z", "2026-11-14T01:00:01.000Z"))
        self.assertTrue(all("body" not in m for m in project["messages"]))
        agent = self.client(self.manager_id, bound=True)
        ref = {"project": self.project, "team": self.team}
        self.assertEqual([m["message_id"] for m in agent.call("get_runtime_view", ref)["runtime_view"]["messages"]], [report_id])
        self.assertFalse(agent.call("read_message", {"project": self.project, "message_id": private_ids[0]})["ok"])

        # Historical owner visibility does not depend on current participant credentials/grants.
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE grants SET revoked=1 WHERE project=? AND principal=?", (self.project, self.reviewer_id))
            db.execute("UPDATE participants SET revoked=1 WHERE project=? AND id=?", (self.project, self.reviewer_id))
        _, url = self.serve()
        self.assertEqual(self.http(url, path="/api/workspace")[0], 401)
        message_route = f"/api/messages/{self.project}/{private_ids[0]}"
        self.assertEqual(self.http(url, path=message_route)[0], 401)
        status, headers, _ = self.http(url, path="/?" + urlsplit(url).query)
        self.assertEqual(status, 303)
        cookie = {"Cookie": headers["set-cookie"].split(";")[0]}
        status, _, raw = self.http(url, path="/api/workspace", headers=cookie)
        self.assertEqual(status, 200)
        served = next(p for p in json.loads(raw)["projects"] if p["project_id"] == self.project)
        self.assertEqual({m["message_id"] for m in served["messages"]}, expected)
        self.assertNotIn(foreign_id, json.dumps(served))
        self.assertTrue(all("body" not in m for m in served["messages"]))
        status, headers, raw = self.http(url, path=message_route, headers=cookie)
        self.assertEqual(status, 200)
        self.assertEqual(headers["cache-control"], "no-store")
        self.assertEqual(json.loads(raw), {"body": private_body})
        self.assertEqual(self.http(url, path=message_route, headers={**cookie, "Origin": "https://other.invalid"})[0], 403)
        self.assertEqual(self.http(url, path=f"/api/messages/{self.project}/{foreign_id}", headers=cookie)[0], 404)
        self.assertEqual(self.http(url, path=f"/api/messages/{self.project}/invalid", headers=cookie)[0], 400)
        view = agent.call("get_runtime_view", ref)["runtime_view"]
        self.assertEqual(view["messages"], [])
        with closing(sqlite3.connect(self.db)) as db, db:
            self.assertEqual(db.execute("SELECT receipt_at,ack_at FROM messages WHERE project=? AND message_id=?",
                                        (self.project, private_ids[0])).fetchone(), (None, None))
            db.execute("INSERT INTO workspace_archives(project,team) VALUES(?, '')", (self.project,))
        self.assertEqual(self.http(url, path=message_route, headers=cookie)[0], 404)

    def test_ui_default_port_reports_conflict_without_dynamic_fallback(self):
        import socket
        import subprocess
        with socket.socket() as occupied:
            try:
                occupied.bind(('127.0.0.1', 5869))
                occupied.listen()
            except OSError as error:
                if error.winerror != 10048:
                    raise
                # An existing listener already supplies the conflict; do not touch it.
            process = subprocess.Popen([str(EXE), '--web', '--no-open'], env=self.env,
                                       stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                try:
                    _, stderr = process.communicate(timeout=3)
                except subprocess.TimeoutExpired:
                    self.fail('Default UI chose another port instead of reporting the fixed-port conflict')
                self.assertNotEqual(process.returncode, 0)
                self.assertIn('127.0.0.1:5869', stderr)
            finally:
                if process.poll() is None:
                    process.kill()
                process.communicate(timeout=5)

    def test_slow_unauthenticated_request_does_not_block_owner_requests_or_stop(self):
        import http.client
        import re
        import socket
        import threading
        from urllib.parse import urlsplit
        process, url = self.serve()
        address = urlsplit(url)
        _, headers, _ = self.http(url, path='/?' + address.query)
        cookie = {'Cookie': headers['set-cookie'].split(';')[0]}
        _, _, page = self.http(url, headers=cookie)
        csrf = json.loads(page.decode().split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        stopped = threading.Event()
        with socket.create_connection((address.hostname, address.port)) as slow:
            slow.sendall(b'GET / HTTP/1.1\r\nX-Progress: ')
            def drip():
                while not stopped.wait(0.1):
                    try:
                        slow.sendall(b'x')
                    except OSError:
                        break
            worker = threading.Thread(target=drip)
            worker.start()
            try:
                owner = http.client.HTTPConnection(address.hostname, address.port, timeout=1.5)
                try:
                    owner.request('GET', '/api/workspace', headers=cookie)
                    response = owner.getresponse()
                    self.assertEqual(response.status, 200)
                    self.assertEqual(json.loads(response.read())['kind'], 'workspace')
                    owner.request('POST', '/api/stop', '{}', headers={**cookie,
                                  'Content-Type': 'application/json', 'X-Rallysmith-CSRF': csrf})
                    response = owner.getresponse()
                    self.assertEqual(response.status, 200)
                    response.read()
                finally:
                    owner.close()
                self.assertEqual(process.wait(timeout=1.5), 0)
            finally:
                stopped.set()
                worker.join(timeout=2)

    def test_slow_progress_headers_and_bodies_have_an_absolute_deadline(self):
        import re
        import socket
        import threading
        import time
        from urllib.parse import urlsplit
        _, url = self.serve()
        address = urlsplit(url)
        _, headers, _ = self.http(url, path='/?' + address.query)
        cookie = headers['set-cookie'].split(';')[0]
        _, _, page = self.http(url, headers={'Cookie': cookie})
        csrf = json.loads(page.decode().split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        for phase in ('headers', 'body'):
            with self.subTest(phase=phase), socket.create_connection((address.hostname, address.port)) as slow:
                stopped = threading.Event()
                initial = b'GET / HTTP/1.1\r\nX-Progress: ' if phase == 'headers' else (
                    f'POST /api/task HTTP/1.1\r\nHost: {address.netloc}\r\nCookie: {cookie}\r\n'
                    f'X-Rallysmith-CSRF: {csrf}\r\nContent-Type: application/json\r\n'
                    'Content-Length: 65536\r\n\r\n').encode()
                slow.sendall(initial)
                def drip():
                    while not stopped.wait(0.1):
                        try:
                            slow.sendall(b'x')
                        except OSError:
                            break
                worker = threading.Thread(target=drip)
                worker.start()
                try:
                    slow.settimeout(3.5)
                    start = time.monotonic()
                    self.assertEqual(slow.recv(1024).split(b'\r\n')[0], b'HTTP/1.1 400 Bad Request')
                    self.assertLess(time.monotonic() - start, 3.5)
                finally:
                    stopped.set()
                    worker.join(timeout=2)

    def test_connection_limit_closes_excess_requests_and_recovers_capacity(self):
        from contextlib import ExitStack
        import socket
        import time
        from urllib.parse import urlsplit
        _, url = self.serve()
        address = urlsplit(url)
        with ExitStack() as cleanup:
            for _ in range(16):
                connection = cleanup.enter_context(socket.create_connection((address.hostname, address.port), timeout=1))
                connection.sendall(b'GET / HTTP/1.1\r\nX-Incomplete: ')
            time.sleep(0.2)
            with socket.create_connection((address.hostname, address.port), timeout=1) as excess:
                excess.settimeout(0.8)
                self.assertEqual(excess.recv(1), b'', 'Excess connections must close without allocating another worker')
            time.sleep(2.1)
            self.assertEqual(self.http(url)[0], 401, 'Expired requests must release capacity')

    def serve(self, *args):
        import subprocess
        import socket
        if not args:
            with socket.socket() as reserved:
                reserved.bind(('127.0.0.1', 0))
                args = ('--web', '--port', str(reserved.getsockname()[1]))
        p = subprocess.Popen([str(EXE), *args, "--no-open"], env=self.env,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding="utf-8")
        def stop():
            if p.poll() is None:
                p.kill()
            p.wait(timeout=10)
            p.stdout.close(); p.stderr.close()
        self.addCleanup(stop)
        lines = [p.stdout.readline()]
        self.assertEqual(lines[0].strip(), "Rallysmith UI is running")
        for _ in range(14):
            line = p.stdout.readline()
            self.assertTrue(line, "UI stopped before printing its access link")
            lines.append(line)
            if line.startswith("http://127.0.0.1:"):
                p.startup_output = "".join(lines)
                return p, line.strip()
        self.fail("UI startup did not print its access link")

    def test_concurrent_dashboards_share_a_browser_without_overwriting_sessions(self):
        from http.cookiejar import CookieJar
        from urllib.request import build_opener, HTTPCookieProcessor, ProxyHandler
        from urllib.parse import urljoin

        _, first = self.serve()
        _, second = self.serve()
        browser = build_opener(ProxyHandler({}), HTTPCookieProcessor(CookieJar()))
        for url in (first, second):
            with browser.open(url, timeout=5) as response:
                self.assertEqual(response.status, 200)
        for url in (first, second):
            with browser.open(urljoin(url, '/api/workspace'), timeout=5) as response:
                self.assertEqual(response.status, 200)

    def http(self, url, method="GET", path="/", headers=None, body=None):
        import http.client, urllib.parse
        u = urllib.parse.urlsplit(url)
        c = http.client.HTTPConnection(u.hostname, u.port, timeout=10)
        try:
            c.request(method, path, body=body, headers=headers or {})
            r = c.getresponse()
            return r.status, dict((k.lower(), v) for k, v in r.getheaders()), r.read()
        finally:
            c.close()

    def test_local_workspace_creates_one_audited_task_per_request(self):
        import urllib.parse
        _, url = self.serve()
        status, headers, _ = self.http(url, path="/?" + urllib.parse.urlsplit(url).query)
        self.assertEqual(status, 303)
        h = {"Cookie": headers["set-cookie"].split(";")[0], "Content-Type": "application/json"}
        _, _, page = self.http(url, headers=h)
        csrf = json.loads(page.decode("utf-8").split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        create = {"project": self.project, "team": self.team, "task_id": 'f6f4e663-ec92-438c-91bc-d5822265b29a',
                  "request_id": 'f37e6ac7-f5bb-424a-ba06-b754281af894', "owner": self.developer_id, "title": "Synthetic task",
                  "goal": "Verify creation", "scope": "One test", "acceptance_criteria": ["Task stored"],
                  "status": "backlog"}

        def post(payload):
            status, _, body = self.http(url, "POST", "/api/task/create", h, json.dumps(payload))
            return status, json.loads(body) if status == 200 else None

        self.assertEqual(post(create)[0], 403)
        h["X-Rallysmith-CSRF"] = csrf
        self.assertEqual(post({**create, "team": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})[1]["code"], "team_not_found")
        self.assertEqual(post({**create, "owner": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})[1]["code"], "invalid_task_owner")
        self.assertEqual(post({**create, "status": 'done'})[1]["code"], "invalid_request")
        status, result = post(create)
        self.assertEqual(status, 200)
        self.assertTrue(result["ok"], result)
        task = result["task"]
        self.validate("task", task)
        self.assertEqual((task["status"], task["revision"], task["reported_by"], task["reported_via"]),
                         ("backlog", 1, 'c7bd9f98-536d-4dd7-b35c-38e4cd944739', "owner_workspace"))
        self.assertEqual(post(create)[1], result)
        self.assertEqual(post({**create, "title": "Changed"})[1]["code"], "dedupe_conflict")
        self.assertEqual(post({**create, "request_id": 'e433fa18-8768-45e5-88ce-6a5fac61fa45'})[1]["code"], "revision_conflict")
        _, _, body = self.http(url, path="/api/workspace", headers=h)
        view = json.loads(body)["projects"][0]["teams"][0]["view"]
        self.assertEqual(view["tasks"], [{**task, "hidden_evidence_count": 0}])
        self.assertEqual([(e["task_id"], e["state"]) for e in view["activity"] if e["kind"] == "owner_action"],
                         [('f6f4e663-ec92-438c-91bc-d5822265b29a', "Created in backlog")])
        self.assertEqual(view["messages"], [])
        self.ready()
        agent = self.client(self.developer_id, bound=True)
        update = agent.call("update_team_task", {
            "project": self.project, "team": self.team, "task_id": 'f6f4e663-ec92-438c-91bc-d5822265b29a',
            "request_id": '74ea0e22-499f-46fe-be64-849a1ae1c64c', "expected_revision": 1, "status": "in_progress",
            "blocker": None, "candidate": None, "evidence": [],
        })
        self.assertTrue(update["ok"], update)
        self.assertEqual(update["task"]["reported_by"], self.developer_id)
        self.assertNotIn("reported_via", update["task"])

    def test_dashboard_archive_restore_and_member_removal_preserve_history(self):
        from urllib.parse import urlsplit
        import uuid

        self.ready()
        manager = self.client(self.manager_id, bound=True)
        developer = self.client(self.developer_id, bound=True)
        task = self.create(manager)["task"]
        artifact_id = str(uuid.uuid4())
        self.assertTrue(developer.call("put_artifact", {
            "project": self.project, "artifact_id": artifact_id, "recipient": self.manager_id,
            "candidate": "archive-fixture", "artifact_type": "evidence", "content_hex": "6869",
        })["ok"])
        self.assertTrue(manager.call("update_team_task", {
            "project": self.project, "team": self.team, "task_id": task["task_id"],
            "request_id": str(uuid.uuid4()), "expected_revision": 1, "status": "in_progress",
            "candidate": "archive-fixture", "blocker": None,
            "evidence": [{"kind": "artifact", "id": artifact_id}],
        })["ok"])
        message_id = str(uuid.uuid4())
        with closing(sqlite3.connect(self.db)) as db:
            # A mailbox from the installed build has no archive table yet.
            db.execute("DROP TABLE workspace_archives")
            db.execute("INSERT INTO messages(project,sender,recipient,message_id,dedupe,data_class,destination,body) "
                       "VALUES(?,?,?,?,?,'synthetic','pilot-mailbox','synthetic archive fixture')",
                       (self.project, self.developer_id, self.manager_id, message_id, str(uuid.uuid4())))
            db.commit()
            bindings = db.execute("SELECT * FROM chat_bindings ORDER BY binding_id").fetchall()
            revision = db.execute("SELECT roster_revision FROM teams").fetchone()[0]

        _, url = self.serve()
        status, headers, _ = self.http(url, path="/?" + urlsplit(url).query)
        self.assertEqual(status, 303)
        headers = {"Cookie": headers["set-cookie"].split(";")[0], "Content-Type": "application/json"}
        _, _, page = self.http(url, headers=headers)
        csrf = json.loads(page.decode().split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        project = {"project": self.project}
        team = {**project, "team": self.team}
        member = {**team, "participant": self.developer_id}

        def post(path, payload):
            status, _, body = self.http(url, "POST", path, headers, json.dumps(payload))
            self.assertEqual(status, 200)
            return json.loads(body)

        def workspace():
            status, _, body = self.http(url, path="/api/workspace", headers=headers)
            self.assertEqual(status, 200)
            data = json.loads(body)
            self.validate("workspace", data)
            return data

        archive_path = "/api/archive"
        remove_path = "/api/team/remove-member"
        for path, payload in ((archive_path, {**team, "archived": True}), (remove_path, member)):
            self.assertEqual(self.http(url, "POST", path, headers, json.dumps(payload))[0], 403)
        headers["X-Rallysmith-CSRF"] = csrf

        initial = workspace()
        self.assertEqual(initial["archives"], [])
        original = initial["projects"][0]["teams"][0]["view"]
        self.assertEqual(post(archive_path, {**team, "archived": True})["state"], "archived")
        hidden = workspace()
        self.assertEqual(hidden["projects"][0]["teams"], [])
        self.assertEqual(hidden["archives"][0]["team_id"], self.team)
        self.assertEqual(post(remove_path, member)["code"], "archived_scope")
        self.assertEqual(post("/api/task", {**team, "task_id": task["task_id"], "expected_revision": 2,
                                           "status": "backlog"})["code"], "archived_scope")
        self.assertTrue(developer.call("get_runtime_view", team)["ok"])

        self.assertEqual(post(archive_path, {**project, "archived": True})["state"], "archived")
        self.assertEqual(workspace()["projects"], [])
        self.assertEqual(post(archive_path, {**project, "archived": False})["state"], "restored")
        self.assertEqual(workspace()["projects"][0]["teams"], [])
        self.assertEqual(post(archive_path, {**team, "archived": False})["state"], "restored")
        data = workspace()
        self.assertEqual(data["archives"], [])
        restored = data["projects"][0]["teams"][0]["view"]
        for field in ("tasks", "messages", "artifacts", "roster"):
            self.assertEqual(restored[field], original[field])

        self.assertEqual(post(archive_path, {**project, "archived": True})["state"], "archived")
        self.assertEqual(post(remove_path, member)["code"], "archived_scope")
        self.assertEqual(post(archive_path, {**project, "archived": False})["state"], "restored")
        self.assertEqual(post(remove_path, {**member, "participant": self.manager_id})["code"],
                         "manager_removal_not_supported")
        self.assertEqual(post(remove_path, {**member, "participant": str(uuid.uuid4())})["code"], "member_not_found")
        for _ in range(2):
            self.assertEqual(post(remove_path, member)["state"], "removed")
        self.assertFalse(developer.call("get_runtime_view", team)["ok"])
        saved = manager.call("get_artifact", {**project, "artifact_id": artifact_id})
        self.assertEqual(saved["content_hex"], "6869")
        after = workspace()["projects"][0]
        view = after["teams"][0]["view"]
        self.assertNotIn(self.developer_id, [m["participant_id"] for m in view["roster"]])
        self.assertIn(self.developer_id, after["member_names"])
        self.assertEqual(view["tasks"], original["tasks"])
        self.assertIn(message_id, [m["message_id"] for m in after["messages"]])
        self.assertIn(artifact_id, [a["artifact_id"] for a in view["artifacts"]])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT * FROM chat_bindings ORDER BY binding_id").fetchall(), bindings)
            self.assertEqual(db.execute("SELECT roster_revision FROM teams").fetchone()[0], revision + 1)
            self.assertEqual(db.execute("SELECT revoked FROM participants WHERE id=?", (self.developer_id,)).fetchone(), (1,))

    def test_local_workspace_app_guards_owner_changes_and_stores_notices(self):
        import urllib.parse
        self.ready()
        self.create(self.client(self.manager_id, bound=True), '514c5c68-9c1a-4650-87b0-3d29f3cedb8f')
        p, url = self.serve()
        u = urllib.parse.urlsplit(url)
        self.assertEqual(u.hostname, "127.0.0.1")
        token = urllib.parse.parse_qs(u.query)["k"][0]
        self.assertEqual(self.http(url, path="/api/workspace")[0], 401)
        self.assertEqual(self.http(url, path="/?k=" + "0" * 64)[0], 401)
        self.assertEqual(self.http(url, path="/?k=" + token, headers={"Host": "rebind.test"})[0], 403)
        status, headers, _ = self.http(url, path="/?k=" + token)
        self.assertEqual(status, 303)
        self.assertIn("HttpOnly", headers["set-cookie"]); self.assertIn("SameSite=Strict", headers["set-cookie"])
        cookie = headers["set-cookie"].split(";")[0]
        status, headers, page = self.http(url, headers={"Cookie": cookie})
        self.assertEqual(status, 200)
        self.assertIn("connect-src 'self'", headers["content-security-policy"])
        html = page.decode("utf-8")
        self.assertNotIn(token, html)
        self.assertNotIn("dangerouslySetInnerHTML:", html)
        csrf = json.loads(html.split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
        status, _, body = self.http(url, path="/api/workspace", headers={"Cookie": cookie})
        data = json.loads(body)
        self.validate("workspace", data)
        self.assertEqual((data["mode"], data["read_only"]), ("served", False))

        def post(change, key=None, origin=None, path="/api/task"):
            h = {"Cookie": cookie, "Content-Type": "application/json", "X-Rallysmith-CSRF": key or csrf}
            if origin: h["Origin"] = origin
            status, _, body = self.http(url, "POST", path, h, json.dumps(change))
            return status, json.loads(body) if status == 200 else None
        base = {"project": self.project, "team": self.team, "task_id": '514c5c68-9c1a-4650-87b0-3d29f3cedb8f', "expected_revision": 1}
        self.assertEqual(post({**base, "owner": self.reviewer_id}, key="0" * 64)[0], 403)
        self.assertEqual(post({**base, "owner": self.reviewer_id}, origin="http://rebind.test")[0], 403)
        self.assertEqual(post({**base, "status": 'done'})[1]["code"], "completion_evidence_required")
        self.assertEqual(post({**base, "status": "deferred"})[1]["code"], "blocker_required")
        self.assertEqual(post({**base, "status": "in_review"})[1]["code"], "review_candidate_required")
        self.assertEqual(post({**base, "owner": 'ac0f0610-87e0-405b-9592-8ae080d97c92'})[1]["code"], "invalid_task_owner")
        self.assertEqual(post({**base, "surprise": True})[1]["code"], "invalid_request")
        change = {**base, "owner": self.reviewer_id, "status": "in_progress", "set_blocker": True, "blocker": "Waiting for fixture", "notify": True}
        self.validate("owner_change", change)
        status, result = post(change)
        self.assertTrue(result["ok"], result)
        task = result["task"]
        self.validate("task", task)
        self.assertEqual((task["revision"], task["owner"], task["status"], task["blocker"]), (2, self.reviewer_id, "in_progress", "Waiting for fixture"))
        self.assertEqual((task["reported_by"], task["reported_via"]), ('c7bd9f98-536d-4dd7-b35c-38e4cd944739', "owner_workspace"))
        self.assertCountEqual([n["recipient"] for n in result["notices"]], [self.developer_id, self.reviewer_id])
        self.assertEqual({n["state"] for n in result["notices"]}, {"stored"})
        self.assertEqual(post({**base, "status": "backlog"})[1]["code"], "revision_conflict")
        # The agent can really read and acknowledge the owner's notice through MCP.
        reviewer = self.client(self.reviewer_id, bound=True)
        unread = reviewer.call("list_unread", {"project": self.project, "limit": 10})
        [notice] = [m["message_id"] for m in unread["messages"] if m["sender"] == 'c7bd9f98-536d-4dd7-b35c-38e4cd944739']
        self.assertIn("task 514c5c68-9c1a-4650-87b0-3d29f3cedb8f", json.dumps(reviewer.call("read_message", {"project": self.project, "message_id": notice})))
        reviewer.call("mark_received", {"project": self.project, "message_id": notice})
        self.assertTrue(reviewer.call("ack_message", {"project": self.project, "message_id": notice})["ok"])
        status, _, body = self.http(url, path="/api/workspace", headers={"Cookie": cookie})
        data = json.loads(body)
        self.validate("workspace", data)
        [project] = [x for x in data["projects"] if x["project_id"] == self.project]
        view = project["teams"][0]["view"]
        states = {(m["recipient"], m["state"]) for m in view["messages"] if m["sender"] == 'c7bd9f98-536d-4dd7-b35c-38e4cd944739'}
        self.assertEqual(states, {(self.developer_id, "stored"), (self.reviewer_id, "acknowledged")})
        actions = sorted(a["state"] for a in view["activity"] if a["kind"] == "owner_action")
        self.assertEqual(actions, ["blocker set", f"owner: {self.developer_id} -> {self.reviewer_id}",
                                   "status: todo -> in_progress"])
        own = reviewer.call("get_runtime_view", {"project": self.project, "team": self.team})["runtime_view"]
        self.validate("runtime_view", own)
        self.assertEqual({m["recipient"] for m in own["messages"] if m["sender"] == 'c7bd9f98-536d-4dd7-b35c-38e4cd944739'}, {self.reviewer_id})
        # Joining a project happens in agent chats, never from the workspace app.
        self.assertIn(post({}, path="/api/join-project")[0], (403, 404))
        self.assertEqual(post({}, path="/api/stop")[1]["state"], "stopping")
        self.assertEqual(p.wait(timeout=10), 0)
