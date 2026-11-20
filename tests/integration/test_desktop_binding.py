"""Exercise the built stdio server with simulated Desktop transport identity."""
from contextlib import closing
from concurrent.futures import ThreadPoolExecutor
import copy
import json
import os
import sqlite3
import tempfile
import unittest
import uuid
from pathlib import Path
from jsonschema import Draft202012Validator, FormatChecker

import test_runtime_view as fixture
from test_shared_mailer import Client, EXE


class DesktopClient:
    def __init__(self, client, meta=None):
        self.client = client
        self.meta = meta

    def call(self, name, args):
        params = {"name": name, "arguments": args}
        if self.meta is not None:
            params["_meta"] = self.meta
        result = self.client.request("tools/call", params)
        return self.client.reviewed_result(result, params)


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows pilot build")
class DesktopBindingTests(unittest.TestCase):
    setUp = fixture.RuntimeViewTests.setUp
    cli = fixture.RuntimeViewTests.cli
    adopt = fixture.RuntimeViewTests.adopt
    create = fixture.RuntimeViewTests.create
    validate = fixture.RuntimeViewTests.validate
    serve = fixture.RuntimeViewTests.serve
    http = fixture.RuntimeViewTests.http

    def bind(self, participant, host, confirmation="BIND DESKTOP CHAT\n"):
        return self.cli("bind-desktop-chat-local", self.project, self.team, participant,
                        str(self.base), host, text=confirmation)

    def desktop(self, provider, session=None, workspace=None, name=None):
        client = Client(desktop=(self.project, provider, workspace or self.base,
                                           self.base, session),
                        client_name=name or {"codex": "codex-mcp-client", "claude": "claude-code"}[provider])
        self.addCleanup(client.close)
        return client

    def publish_fixture_project_rules(self, manager, content):
        ref = {"project": self.project, "team": self.team}
        revision = manager.call("get_team_rules", ref)["rules"]["revision"]
        approval_id = str(uuid.uuid4())
        approved = self.cli("approve-team-rules-local", self.project, self.team, text=json.dumps({
            "approval_id": approval_id, "publisher": self.manager_id, "expected_revision": revision,
            "content": content, "owner_decision_ref": '3ef265fb-c853-4a49-be3e-b898926d97ff', "expires_at": 4102444800}))
        self.assertEqual(approved.returncode, 0, approved.stderr)
        published = manager.call("publish_team_rules", {**ref, "request_id": approval_id,
            "approval_id": approval_id, "expected_revision": revision, "content": content})
        self.assertTrue(published["ok"], published)

    def test_discovery_allows_either_initialized_or_inline_mcp_sessions(self):
        for inline in (False, True):
            with self.subTest(inline=inline), closing(Client(
                desktop_join=("claude", self.base, self.base, None),
                client_name="claude-code", discover_first=True, inline=inline,
            )) as client:
                self.assertIn("2026-07-28", client.discovery["supportedVersions"])
                self.assertIn("get_my_identity", {tool["name"] for tool in client.request("tools/list", {})["tools"]})
                connection = client.call("inspect_desktop_join_connection", {})["connection"]
                self.assertEqual(connection["reported_client"], "claude-code")
                self.assertEqual(connection["client_metadata_source"], "request" if inline else "initialize")
                if inline:
                    client.inline_meta = None
                    with self.assertRaisesRegex(AssertionError, "_meta is missing"):
                        client.request("tools/list", {})

    def test_codex_marketplace_binds_each_thread_to_the_workspace_in_its_host_record(self):
        plugin = self.base / "plugin cache"
        plugin.mkdir()
        codex_home = self.base / "codex"
        sessions = codex_home / "sessions" / "2026" / "11" / "06"
        sessions.mkdir(parents=True)
        raw = Client(desktop_join=("codex-marketplace", plugin, self.base, None),
                     client_name="codex-mcp-client", elicitation="accept",
                     host_env={"CODEX_HOME": str(codex_home)})
        self.addCleanup(raw.close)
        self.assertIn("get_my_identity", {tool["name"] for tool in raw.request("tools/list", {})["tools"]})
        prior_project = None
        for index in range(2):
            workspace = self.base / f"checkout {index}"
            workspace.mkdir()
            thread = str(uuid.uuid4())
            client = DesktopClient(raw, {"threadId": thread})
            self.assertEqual(client.call("get_my_identity", {})["code"], "workspace_unverified")
            rollout = sessions / f"rollout-2026-11-06T00-00-00-{thread}.jsonl"
            def record(host, cwd):
                return json.dumps({"type": "session_meta", "payload": {"id": host, "cwd": cwd}}) + "\n"
            rollout.write_text(record(str(uuid.uuid4()), str(workspace)), encoding="utf-8")
            self.assertEqual(client.call("get_my_identity", {})["code"], "workspace_unverified")
            rollout.write_text(record(thread, str(workspace)), encoding="utf-8")
            created = client.call("create_manager_project", {"project": f"Marketplace workspace {index}", "setup": {
                "team_name": "Marketplace team", "manager_name": "Manager", "manager_provider": "codex",
                "rules": "Synthetic marketplace rules.",
                "members": [{"provider": "codex", "role": "reviewer", "display_name": "Reviewer"}],
            }})
            self.assertTrue(created["ok"], created)
            identity = client.call("get_my_identity", {"project": created["project"]})["identity"]
            self.assertTrue(Path(identity["workspace"]).samefile(workspace))
            if prior_project is not None:
                self.assertEqual(client.call("get_my_identity", {"project": prior_project})["code"], "chat_not_bound")
            prior_project = created["project"]

    def test_guided_setup_collects_all_answers_in_one_form_and_cancels_without_writes(self):
        for provider, session, metadata in (("codex", None, {"threadId": str(uuid.uuid4())}),
                                             ("claude", "local_" + str(uuid.uuid4()), None)):
            setup = {"team_size": "Small", "project_name": "test project", "team_name": "test team"}
            joined = {"team_size": "Custom", "team_name": "invited-team"}
            def wire_fields(answers):
                return {f"{i}_{field}": value for i, (field, value) in enumerate(answers.items(), 1)}

            client = Client(desktop_join=(provider, self.base, self.base, session),
                            client_name={"codex": "codex-mcp-client", "claude": "claude-code"}[provider],
                            elicitation=[{"action": "accept", "content": wire_fields(setup)},
                                         {"action": "accept", "content": wire_fields(joined)},
                                         {"action": "accept", "content": {}},
                                         {"action": "cancel"}])
            self.addCleanup(client.close)
            manager = DesktopClient(client, metadata)
            descriptions = {tool["name"]: tool["description"] for tool in client.request("tools/list", {})["tools"]}
            self.assertIn("Collect setup answers only", descriptions["ask_team_setup_question"])
            self.assertIn("approval form", descriptions["create_manager_project"])
            self.assertIn("join review", descriptions["join_manager_project"])
            guidance = manager.call("get_manager_setup_guidance", {})
            self.assertTrue(guidance["ok"], guidance)
            for name in ("create_manager_project", "join_manager_project", "ask_team_setup_question"):
                self.assertIn(name, guidance["guidance"])
            self.assertIn("final setup review", guidance["guidance"])
            self.assertIn("one native review", guidance["guidance"])
            self.assertIn("onboard_team_member", guidance["guidance"])
            for name in ("logan", "luke", "jean"):
                self.assertNotIn(name, guidance["guidance"].lower())
            for step, expected in (("setup", setup), ("join_setup", joined)):
                before = len(client.elicitation_requests)
                self.assertEqual(manager.call("ask_team_setup_question", {"step": step}), {"ok": True, **expected})
                self.assertEqual(len(client.elicitation_requests), before + 1)
                schema = client.elicitation_requests[-1]["requestedSchema"]
                wire_keys = list(wire_fields(expected))
                self.assertEqual(list(schema["properties"]), wire_keys)
                self.assertEqual(schema["required"], wire_keys)
                self.assertEqual(schema["properties"][wire_keys[0]]["enum"], ["Small", "Medium", "Large", "Custom"])
                for field in wire_keys[1:]:
                    self.assertEqual(schema["properties"][field]["minLength"], 1)
            missing = manager.call("ask_team_setup_question", {"step": "setup"})
            self.assertEqual(missing["code"], "missing_answer")
            cancelled = manager.call("ask_team_setup_question", {"step": "setup"})
            self.assertEqual(cancelled["code"], "cancelled")
            self.assertFalse((self.base / "Rallysmith/mailboxes/test-project").exists())

    def test_guided_question_rejects_invalid_input_and_reports_unavailable_forms(self):
        client = Client(desktop_join=("claude", self.base, self.base, None),
                        client_name="claude-code", elicitation=[{"action": "accept", "content": {"answer": "   "}}])
        self.addCleanup(client.close)
        manager = DesktopClient(client, {"threadId": str(uuid.uuid4())})
        self.assertEqual(manager.call("ask_team_setup_question", {"step": "project_name"})["code"], "invalid_answer")
        self.assertEqual(manager.call("ask_team_setup_question", {"step": '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9'})["code"], "unknown_question")
        unavailable = Client(desktop_join=("codex", self.base, self.base, None),
                             client_name="codex-mcp-client")
        self.addCleanup(unavailable.close)
        self.assertEqual(DesktopClient(unavailable, {"threadId": str(uuid.uuid4())}).call(
            "ask_team_setup_question", {"step": "team_size"}), {
                "ok": False, "code": "question_unavailable", "reason": "client_did_not_offer_forms"})

    def test_created_and_invited_desktop_teams_have_boards_automatically(self):
        for provider in ("codex", "claude"):
            with self.subTest(founder=provider):
                def connect(host_provider):
                    host = str(uuid.uuid4())
                    raw = Client(desktop_join=(host_provider, self.base, self.base, host if host_provider == "claude" else None),
                                 client_name="claude-code" if host_provider == "claude" else "codex-mcp-client", elicitation="accept")
                    self.addCleanup(raw.close)
                    return DesktopClient(raw, {"threadId": host} if host_provider == "codex" else None)
                owner = connect(provider)
                created = owner.call("create_manager_project", {"project": "Automatic board " + provider, "setup": {
                    "team_name": "Founding board team", "manager_name": "Board manager", "manager_provider": provider,
                    "rules": "Synthetic board rules.", "members": [{"provider": provider, "role": "reviewer", "display_name": "Board reviewer"}]}})
                self.assertTrue(created["ok"], created)
                result = owner.call("get_runtime_view", {"project": created["project"], "team": created["team"]})
                self.assertTrue(result["ok"], result)
                view = result["runtime_view"]
                self.assertEqual(view["access"], "manager")
                self.assertEqual(view["tasks"], [])
                code = owner.call("issue_manager_invitation", {"project": created["project"], "team": created["team"], "request_id": str(uuid.uuid4())})["code"]
                other_provider = "claude" if provider == "codex" else "codex"
                invitee = connect(other_provider)
                joined = invitee.call("join_manager_project", {"code": code, "setup": {
                    "team_name": "Invited board team", "manager_name": "Invited board manager", "manager_provider": other_provider,
                    "rules": "Inherited.", "members": [{"provider": other_provider, "role": "reviewer", "display_name": "Invited board reviewer"}]}})
                self.assertTrue(joined["ok"], joined)
                self.assertTrue(invitee.call("get_runtime_view", {"project": created["project"], "team": joined["team"]})["ok"])
                self.assertFalse(invitee.call("get_runtime_view", {"project": created["project"], "team": created["team"]})["ok"])
                self.assertFalse(owner.call("get_runtime_view", {"project": created["project"], "team": joined["team"]})["ok"])

    def test_codex_combined_review_shows_roster_text_and_scrollable_rules_before_creation(self):
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept", inline=True)
        self.addCleanup(client.close)
        call = {"name": "create_manager_project", "arguments": {"project": "Readable project", "setup": {
            "team_name": "Visible team", "manager_provider": "codex", "manager_name": "Captain",
            "members": [{"role": "developer", "provider": "codex", "display_name": "Binary"},
                        {"role": "reviewer", "provider": "codex", "display_name": "Bug Hunter"}],
            "rules": "First rule.\nSecond rule."}}, "_meta": {"threadId": str(uuid.uuid4())}}
        def count():
            with closing(sqlite3.connect(self.db)) as db:
                return db.execute("SELECT COUNT(*) FROM participants").fetchone()[0]
        before = count()
        details = client.request("tools/call", call)
        self.assertEqual(details["resultType"], "input_required")
        form = details["inputRequests"]["owner_review"]["params"]
        prompt = form["message"]
        self.assertTrue(prompt.startswith("Review project and team:\nProject: Readable project\nTeam: Visible team"))
        self.assertIn("Manager: Captain (this chat)", prompt)
        for person in ("Binary — developer", "Bug Hunter — reviewer"):
            self.assertIn(person, prompt)
        fields = form["requestedSchema"]["properties"]
        self.assertEqual(set(fields), {"1_rules"})
        self.assertEqual(fields["1_rules"]["title"], "Project rules")
        self.assertIn(call["arguments"]["setup"]["rules"], fields["1_rules"]["default"])
        self.assertNotIn("Manager: Captain", fields["1_rules"]["default"])
        self.assertIn("authorizes opening one new chat", fields["1_rules"]["default"])
        shown = prompt + fields["1_rules"]["default"]
        self.assertEqual(shown.count("Project: Readable project"), 1)
        self.assertEqual(shown.count("Team: Visible team"), 1)
        self.assertNotIn("First rule.", prompt)
        self.assertEqual(fields["1_rules"]["type"], "string")
        self.assertGreaterEqual(fields["1_rules"]["maxLength"], 160)
        self.assertNotIn("description", fields["1_rules"])
        self.assertEqual(count(), before, "the combined review must not create participants before Accept")
        approval = {"owner_review": {"action": "accept", "content": {key: field["default"] for key, field in fields.items()}}}
        altered = copy.deepcopy(call)
        altered["arguments"]["setup"]["rules"] = "Altered rules."
        rejected = client.request("tools/call", {**altered, "requestState": details["requestState"], "inputResponses": approval})
        self.assertEqual(json.loads(rejected["content"][0]["text"])["code"], "owner_approval_required")
        accepted = client.request("tools/call", {**call, "requestState": details["requestState"], "inputResponses": approval})
        result = json.loads(accepted["content"][0]["text"])
        self.assertTrue(result["ok"], result)
        self.assertGreater(count(), before)
        replay = client.request("tools/call", {**call, "requestState": details["requestState"], "inputResponses": approval})
        self.assertEqual(count(), before + 3, "replaying approval must not duplicate participants")

    def test_codex_combined_review_deny_and_cancel_do_not_create(self):
        for action in ("decline", "cancel"):
            with self.subTest(action=action):
                client = Client(desktop_join=("codex", self.base, self.base, None),
                                client_name="codex-mcp-client", elicitation="accept", inline=True)
                self.addCleanup(client.close)
                call = {"name": "create_manager_project", "arguments": {"project": "Changes project", "setup": {
                    "team_name": "Changes team", "manager_provider": "codex", "manager_name": "Manager",
                    "members": [{"role": "reviewer", "provider": "codex", "display_name": "Reviewer"}],
                    "rules": "Keep scope."}}, "_meta": {"threadId": str(uuid.uuid4())}}
                with closing(sqlite3.connect(self.db)) as db:
                    before = db.execute("SELECT COUNT(*) FROM participants").fetchone()[0]
                pending = client.request("tools/call", call)
                result = client.request("tools/call", {**call, "requestState": pending["requestState"],
                    "inputResponses": {"owner_review": {"action": action}}})
                if action == "decline":
                    self.assertEqual(result["resultType"], "input_required")
                    self.assertIn("changes", result["inputRequests"]["owner_review"]["params"]["requestedSchema"]["properties"])
                    result = client.request("tools/call", {**call, "requestState": result["requestState"],
                        "inputResponses": {"owner_review": {"action": "accept", "content": {"changes": "Rename the reviewer."}}}})
                    self.assertEqual(json.loads(result["content"][0]["text"]), {
                        "ok": False, "code": "changes_requested", "changes": "Rename the reviewer."})
                else:
                    self.assertEqual(json.loads(result["content"][0]["text"])["code"], "owner_approval_required")
                with closing(sqlite3.connect(self.db)) as db:
                    self.assertEqual(db.execute("SELECT COUNT(*) FROM participants").fetchone()[0], before)

    def test_codex_editing_native_review_requests_changes_and_requires_new_review(self):
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept", inline=True)
        self.addCleanup(client.close)
        call = {"name": "create_manager_project", "arguments": {"project": "Editable project", "setup": {
            "team_name": "Editable team", "manager_provider": "codex", "manager_name": "Manager",
            "members": [{"role": "reviewer", "provider": "codex", "display_name": "Reviewer"}],
            "rules": "Keep scope."}}, "_meta": {"threadId": str(uuid.uuid4())}}
        for content in ({}, {"1_rules": "Edited rules"}):
            details = client.request("tools/call", call)
            result = client.request("tools/call", {**call, "requestState": details["requestState"],
                "inputResponses": {"owner_review": {"action": "accept", "content": content}}})
            value = json.loads(result["content"][0]["text"])
            self.assertEqual(value["code"], "changes_requested" if content else "owner_approval_required")
            if content:
                self.assertIn("Edited rules", value["changes"])
            self.assertFalse(value["ok"])
        changed = copy.deepcopy(call)
        changed["arguments"]["setup"]["rules"] = "Edited rules"
        renewed = client.request("tools/call", changed)
        self.assertTrue(renewed["inputRequests"]["owner_review"]["params"]["message"].startswith("Review project and team:"))
        self.assertIn("Edited rules", renewed["inputRequests"]["owner_review"]["params"]["requestedSchema"]["properties"]["1_rules"]["default"])

    def test_codex_combined_join_review_keeps_invitation_unused_until_approval(self):
        owner_raw = Client(desktop_join=("codex", self.base, self.base, None),
                           client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(owner_raw.close)
        owner = DesktopClient(owner_raw, {"threadId": str(uuid.uuid4())})
        created = owner.call("create_manager_project", {"project": "Readable invitation project", "setup": {
            "team_name": "Owner team", "manager_provider": "codex", "manager_name": "Owner",
            "members": [{"role": "reviewer", "provider": "codex", "display_name": "Owner reviewer"}],
            "rules": "Inherited project policy."}})
        self.assertTrue(created["ok"], created)
        code = owner.call("issue_manager_invitation", {"project": created["project"], "team": created["team"],
            "request_id": str(uuid.uuid4())})["code"]
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept", inline=True)
        self.addCleanup(client.close)
        call = {"name": "join_manager_project", "arguments": {"code": code, "setup": {
            "team_name": "Invited team", "manager_provider": "codex", "manager_name": "Invitee",
            "members": [{"role": "reviewer", "provider": "codex", "display_name": "Invited reviewer"}],
            "rules": "This must not replace inherited rules."}}, "_meta": {"threadId": str(uuid.uuid4())}}
        def state():
            with closing(sqlite3.connect(self.db)) as db:
                return (db.execute("SELECT COUNT(*) FROM teams").fetchone()[0],
                        db.execute("SELECT redeemed_team FROM manager_invitation_codes WHERE issuer=?", (created["manager"],)).fetchone()[0])
        before = state()
        details = client.request("tools/call", call)
        prompt = details["inputRequests"]["owner_review"]["params"]["message"]
        self.assertIn("Project: Readable invitation project", prompt)
        self.assertNotIn(created["project"], prompt)
        fields = details["inputRequests"]["owner_review"]["params"]["requestedSchema"]["properties"]
        self.assertIn("Inherited project policy.", fields["1_rules"]["default"])
        self.assertNotIn(call["arguments"]["setup"]["rules"], fields["1_rules"]["default"])
        self.assertEqual(state(), before)
        result = client.request("tools/call", {**call, "requestState": details["requestState"],
            "inputResponses": {"owner_review": {"action": "accept", "content": {key: field["default"] for key, field in fields.items()}}}})
        joined = json.loads(result["content"][0]["text"])
        self.assertTrue(joined["ok"], joined)
        self.assertEqual(state(), (before[0] + 1, joined["team"]))

    def test_custom_roster_and_rules_are_preserved_after_approval(self):
        host = str(uuid.uuid4())
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation=[
                            {"action": "accept", "content": {"approve": False}},
                            {"action": "cancel"},
                            {"action": "accept", "content": {"decision": "Yes"}},
                            {"action": "decline"},
                            {"action": "accept", "content": {"changes": "Rename the reviewer to Morgan."}},
                            {"action": "accept"},
                        ])
        self.addCleanup(client.close)
        manager = DesktopClient(client, {"threadId": host})
        request = {"project": "custom test", "setup": {"team_name": "custom team",
                       "manager_provider": "codex", "preset_id": "custom", "manager_name": "Manager",
                       "members": [{"role": "developer", "provider": "codex", "display_name": "🤖 Luke"},
                                   {"role": "reviewer", "provider": "codex", "display_name": "👀 Mike"}],
                       "rules": "Review the exact final candidate."
                   }}
        with self.assertRaises((AssertionError, ValueError)):
            manager.call("create_manager_project", {**request, "manager": "custom-manager"})
        self.assertEqual(manager.call("create_manager_project", {**request, "project": ""})["code"],
                         "invalid_project_name")
        self.assertEqual(client.elicitation_messages, [])
        for _ in range(3):
            self.assertEqual(manager.call("create_manager_project", request)["code"], "owner_approval_required")
            self.assertFalse((self.base / "Rallysmith/mailboxes/custom-test").exists())
        self.assertEqual(manager.call("create_manager_project", request), {
            "ok": False, "code": "changes_requested", "changes": "Rename the reviewer to Morgan."})
        self.assertEqual(client.elicitation_messages[-1], "What would you like to change?")
        self.assertFalse((self.base / "Rallysmith/mailboxes/custom-test").exists())
        request["setup"]["members"][1]["display_name"] = "👀 Morgan"
        created = manager.call("create_manager_project", request)
        self.assertTrue(created["ok"], created)
        self.assertIn("member_chats", created["next_step"])
        self.assertIn("onboard_team_member", created["next_step"])
        self.assertEqual(len(created["member_chats"]["codex_desktop_launch"]["requests"]), 2)
        self.assertRegex(created["project"], '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
        self.assertRegex(created["team"], '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
        self.assertEqual(created["team_name"], "custom team")
        prompt = client.review_text()
        for text in ("🤖 Luke", "👀 Morgan", request["setup"]["rules"]):
            self.assertIn(text, prompt)
        record = json.loads(self.cli("get-team-setup-local", created["project"], created["team"]).stdout)["setup"]
        schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/desktop-setup.schema.json").read_text(encoding="utf-8"))
        self.assertEqual(list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(record)), [])
        self.assertEqual(record["proposal"]["preset_id"], "custom")
        self.assertEqual([m["display_name"] for m in record["proposal"]["members"]], ["Manager", "🤖 Luke", "👀 Morgan"])

    def test_create_fresh_project_with_current_manager(self):
        host = str(uuid.uuid4())
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(client.close)
        manager = DesktopClient(client, {"threadId": host})
        guidance = manager.call("get_manager_setup_guidance", {"preset_id": "small-team"})
        self.assertTrue(all(member["provider"] == "codex" for member in guidance["preset"]["members"]))
        request = {"project": "fresh-test", "setup": {"team_name": "fresh-team",
                       "manager_provider": "codex", "manager_name": "Manager Ada", "preset_id": "medium",
                       "members": [{"role": "developer", "provider": "codex", "display_name": "🤖 Developer Lin"}],
                       "rules": (Path(__file__).resolve().parents[2] / "apps/server/resources/defaults/presets/recommended-rules.md").read_text(encoding="utf-8")
                   }}
        created = manager.call("create_manager_project", request)
        self.assertTrue(created["ok"], created)
        self.assertEqual(manager.call("get_my_identity", {})["identity"]["participant_id"], created["manager"])
        self.assertEqual(manager.call("get_team_rules", {
            "project": created["project"], "team": created["team"], "include_content": True,
        })["rules"]["content"], request["setup"]["rules"])
        member_id = created["member_chats"]["codex_desktop_launch"]["requests"][0]["participant"]
        approval = client.review_text()
        self.assertEqual(created["manager_chat_title"], "Manager Ada")
        self.assertIn("Rename this manager chat", created["next_step"])
        for expected in ("fresh-test", "fresh-team", "Manager Ada", "🤖 Developer Lin",
                         "Recommended team rules", "project messages and artifacts"):
            self.assertIn(expected, approval)
        self.assertIn(request["setup"]["rules"].strip(), approval)
        self.assertEqual(set(client.elicitation_requests[-1]["requestedSchema"]["properties"]), {"1_rules"})
        for internal in ("codex", "claude", "manager_provider", "participant_id", "binding_id", "workspace", "sha256"):
            self.assertNotIn(internal, approval)
        self.assertEqual(len(client.elicitation_messages), 1)
        self.assertIn("authorizes opening one new chat", approval)
        self.assertIn("onboard_team_member", created["next_step"])
        retried = manager.call("create_manager_project", request)
        self.assertTrue(retried["ok"])
        self.assertEqual(retried["member_chats"]["codex_desktop_launch"]["requests"], [])
        other = DesktopClient(client, {"threadId": str(uuid.uuid4())})
        self.assertTrue(other.call("create_manager_project", {**request, "project": 'fd8b6c77-3082-448b-9ddc-d8815e08755f'})["ok"])
        changed = {**request, "setup": {**request["setup"], "manager_name": "Different"}}
        self.assertEqual(manager.call("create_manager_project", changed)["code"], "setup_unavailable_or_incomplete")
        command = self.cli("get-team-chats-local", created["project"], created["team"])
        self.assertEqual(command.returncode, 0, command.stderr)
        chats = json.loads(command.stdout)["chats"]
        self.assertEqual(len(chats), 2)
        manager_record = next(chat for chat in chats if chat["participant_id"] == created["manager"])
        self.assertEqual(manager_record["host_chat_id"], host)
        self.assertEqual(manager_record["display_name"], "Manager Ada")
        setup = json.loads(self.cli("get-team-setup-local", created["project"], created["team"]).stdout)
        self.assertEqual(setup["setup"]["proposal"]["preset_id"], "medium")
        db = self.base / "Rallysmith/rallysmith.sqlite"
        bound = Client(desktop=(created["project"], "codex", self.base, self.base, None),
                       client_name="codex-mcp-client")
        self.addCleanup(bound.close)
        rules = DesktopClient(bound, {"threadId": host}).call(
            "get_team_rules", {"project": created["project"], "team": created["team"], "include_content": True})
        self.assertEqual(rules["rules"]["content"], request["setup"]["rules"])
        auto = Client(desktop=(None, "codex", self.base, self.base, None), client_name="codex-mcp-client")
        self.addCleanup(auto.close)
        routed = DesktopClient(auto, {"threadId": host})
        args = {"project": created["project"], "team": created["team"]}
        unbound = DesktopClient(auto, {"threadId": str(uuid.uuid4())})
        self.assertEqual(unbound.call("onboard_team_member", args)["code"], "chat_not_bound")
        self.assertEqual(unbound.call("onboard_team_member", {
            **args, "claim_id": str(uuid.uuid4()),
        })["code"], "codex_startup_unverified")
        onboarding = routed.call("onboard_team_member", args)
        self.assertEqual(onboarding["rules"]["content"], request["setup"]["rules"])
        self.assertIn("ack_team_rules", onboarding["onboarding_instructions"])
        self.assertNotIn("adoption", onboarding)
        fetch = onboarding["fetch"]
        ack = routed.call("ack_team_rules", {**args, **{key: fetch[key] for key in (
            "revision", "content_sha256", "fetch_id",
        )}})
        self.assertEqual(ack["state"], "adopted")
        self.assertEqual(routed.call("get_team_rules", {"project": created["project"], "team": created["team"], "include_content": True})["rules"]["content"], request["setup"]["rules"])
        self.assertEqual(routed.call("get_team_rules", {"project": self.project, "team": self.team, "include_content": True})["code"], "chat_not_bound")
        self.assertEqual(routed.call("get_team_rules", {"project": "../bad", "team": self.team, "include_content": True})["code"], "unauthorized")
        decline = Client(desktop=(created["project"], "codex", self.base, self.base, None),
                         client_name="codex-mcp-client", elicitation="decline")
        self.addCleanup(decline.close)
        cancelled = DesktopClient(decline, {"threadId": host}).call(
            "create_team_chats", {"project": created["project"], "team": created["team"]})
        self.assertEqual(cancelled["code"], "owner_approval_required")
        launch_approval = decline.review_text()
        self.assertEqual(decline.elicitation_requests[-1]["requestedSchema"]["properties"], {})
        for expected in (created["project"], created["team"], "🤖 Developer Lin", "previous attempt needs review"):
            self.assertIn(expected, launch_approval)
        for internal in ("codex", "claude", "participant_id", "binding_id", "workspace", "sha256", "owner_decision_ref"):
            self.assertNotIn(internal, launch_approval)
        after = json.loads(self.cli("get-team-chats-local", created["project"], created["team"]).stdout)
        self.assertEqual(len(after["chats"]), 2)
        approve = Client(desktop=(created["project"], "codex", self.base, self.base, None),
                         client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(approve.close)
        approved = DesktopClient(approve, {"threadId": host})
        args = {"project": created["project"], "team": created["team"]}
        planned = approved.call("create_team_chats", args)
        self.assertFalse(planned["all_created"])
        self.assertEqual(planned["codex_desktop_launch"]["requests"], [])
        launch = created["member_chats"]["codex_desktop_launch"]
        self.assertEqual(launch["manager_thread_id"], host)
        self.assertTrue(Path(launch["workspace"]).samefile(self.base))
        setup_request = request
        request, = launch["requests"]
        self.assertEqual(request["title"], "🤖 Developer Lin")
        self.assertIn(request["claim_id"], request["prompt"])
        self.assertIn("Call onboard_team_member", request["prompt"])
        self.assertNotIn("SESSION_CREATED", request["prompt"])
        self.assertEqual(approved.call("create_team_chats", args)["codex_desktop_launch"]["requests"], [])
        child_id = str(uuid.uuid4())
        codex_home = self.base / "codex"
        sessions = codex_home / "sessions" / "2026" / "11" / "06"
        sessions.mkdir(parents=True)
        (codex_home / "session_index.jsonl").write_text(json.dumps({
            "id": child_id, "thread_name": request["title"],
        }) + "\n", encoding="utf-8")
        rollout = sessions / f"rollout-2026-11-06T00-00-00-{child_id}.jsonl"
        def save_codex_launch(creator):
            rows = [
                {"type": "session_meta", "payload": {"id": child_id, "cwd": str(self.base)}},
                {"type": "response_item", "payload": {
                    "type": "function_call_output", "namespace": "codex_app", "name": "create_thread",
                    "output": f"<codex_delegation>\n  <source_thread_id>{creator}</source_thread_id>\n  <input>{request['prompt']}</input>\n</codex_delegation>",
                }},
            ]
            rollout.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")
        child_client = Client(desktop=(None, "codex", self.base, self.base, None),
                              client_name="codex-mcp-client", host_env={"CODEX_HOME": str(codex_home)})
        self.addCleanup(child_client.close)
        child = DesktopClient(child_client, {"threadId": child_id})
        onboard = {**args, "claim_id": request["claim_id"]}
        save_codex_launch(str(uuid.uuid4()))
        report = {**onboard, "child_id": child_id}
        self.assertEqual(child.call("onboard_team_member", onboard)["code"], "launch_registration_pending")
        self.assertTrue(approved.call("record_desktop_member_launch", report)["ok"])
        self.assertTrue(approved.call("record_desktop_member_launch", report)["ok"])
        self.assertEqual(approved.call("record_desktop_member_launch", {
            **report, "child_id": str(uuid.uuid4()),
        })["code"], "launch_identity_conflict")
        wrong_child = DesktopClient(child_client, {"threadId": str(uuid.uuid4())})
        self.assertEqual(wrong_child.call("onboard_team_member", onboard)["code"], "codex_startup_unverified")
        self.assertEqual(child.call("onboard_team_member", onboard)["code"], "codex_startup_unverified")
        save_codex_launch(host)
        # The approved launch exists, but an unsaved title must stay unverified.
        (codex_home / "session_index.jsonl").write_text(json.dumps({
            "id": child_id, "thread_name": "",
        }) + "\n", encoding="utf-8")
        missing_title = child.call("onboard_team_member", onboard)
        self.assertEqual(missing_title["code"], "codex_startup_unverified")
        self.assertIn("native rename tool", missing_title["next_step"])
        (codex_home / "session_index.jsonl").write_text(json.dumps({
            "id": child_id, "thread_name": request["title"],
        }) + "\n", encoding="utf-8")
        linked = child.call("onboard_team_member", onboard)["chat_relationship"]
        self.assertEqual(linked["creator_chat_id"], host)
        self.assertEqual(linked["member_chat_id"], child_id)
        self.assertFalse(linked["native_parent_verified"])
        recovered_child = Client(desktop=(None, "codex", self.base, self.base, None),
                                 client_name="codex-mcp-client")
        self.addCleanup(recovered_child.close)
        child_identity = DesktopClient(recovered_child, {"threadId": child_id}).call("get_my_identity", {})["identity"]
        self.assertEqual(child_identity["participant_id"], member_id)
        self.assertEqual(child_identity["chat_session_id"], child_id)
        self.assertEqual(child_identity["chat_relationship"], linked)
        self.assertEqual(approved.call("get_team_status", args)["chat_relationships"], [linked])
        with closing(sqlite3.connect(db)) as connection:
            connection.execute("UPDATE team_rules_versions SET sha256=? WHERE project=? AND team=?",
                               ("0" * 64, created["project"], created["team"]))
            connection.commit()
        changed_rules = manager.call("create_manager_project", setup_request)
        self.assertEqual(changed_rules["member_chats"]["code"], "setup_changed")

    def test_generated_ids_and_manager_identity_survive_restarts_for_both_hosts(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                host = str(uuid.uuid4())
                name = "codex-mcp-client" if provider == "codex" else "claude-code"
                session = host if provider == "claude" else None
                client = Client(desktop_join=(provider, self.base, self.base, session),
                                client_name=name, elicitation="accept")
                self.addCleanup(client.close)
                manager = DesktopClient(client, {"threadId": host} if provider == "codex" else None)
                request = {"project": str(uuid.uuid4()), "setup": {"team_name": "new team",
                    "manager_provider": provider, "manager_name": "🧭 Same Name (Manager)",
                    "preset_id": "small", "rules": "Synthetic rules.",
                    "members": [{"role": "developer", "provider": provider, "display_name": "🤖 Same Name (Developer)"},
                                {"role": "reviewer", "provider": provider, "display_name": "🔍 Same Name (Reviewer)"}]}}
                for forbidden in ({"manager": "chosen-manager"}, {"members": ["chosen-member"]}, {"team": "chosen-team"}):
                    rejected = client.request("tools/call", {"name": "create_manager_project",
                        "arguments": {**request, **forbidden},
                        "_meta": {"threadId": host} if provider == "codex" else {}})
                    self.assertTrue(rejected.get("isError"), rejected)
                created = manager.call("create_manager_project", request)
                self.assertTrue(created["ok"], created)
                route = f"{provider}_desktop_launch"
                ids = [created["manager"], *[row["participant"] for row in created["member_chats"][route]["requests"]]]
                self.assertEqual(len(set(ids)), 3)
                for participant in ids:
                    self.assertRegex(participant, '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
                    self.assertNotIn("name", participant)
                self.assertEqual(manager.call("create_manager_project", request)["member_chats"][route]["requests"], [])
                # A new server receives only host metadata, with no remembered project or participant.
                restarted = Client(desktop=(None, provider, self.base, self.base, session), client_name=name)
                self.addCleanup(restarted.close)
                recovered = DesktopClient(restarted, {"threadId": host} if provider == "codex" else None)
                tool = next(tool for tool in restarted.request("tools/list", {})["tools"] if tool["name"] == "get_my_identity")
                self.assertTrue(tool["annotations"]["readOnlyHint"])
                self.assertNotIn("project", tool["inputSchema"].get("required", []))
                identity = recovered.call("get_my_identity", {})["identity"]
                self.assertEqual(identity["participant_id"], created["manager"])
                self.assertEqual(identity["chat_session_id"], host)
                self.assertEqual(identity["project"], created["project"])
                self.assertEqual(identity["project_name"], request["project"])
                self.assertEqual(identity["team"], created["team"])
                self.assertEqual(identity["role"], "manager")
                self.assertNotIn("token", json.dumps(identity))
                second = manager.call("create_manager_project", {**request, "project": f"second-{provider}"})
                self.assertFalse(second["ok"])
                self.assertEqual(recovered.call("get_my_identity", {"project": created["project"]})["identity"], identity)

    def test_free_text_names_have_separate_ids_and_project_scoped_uniqueness(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                host = str(uuid.uuid4())
                name = "codex-mcp-client" if provider == "codex" else "claude-code"
                client = Client(desktop_join=(provider, self.base, self.base,
                                host if provider == "claude" else None),
                                client_name=name, elicitation="accept")
                self.addCleanup(client.close)
                manager = DesktopClient(client, {"threadId": host} if provider == "codex" else None)
                project = f"free-names-{provider}"
                team_name = "🧪 Equipo / 日本語 · R&D!? " + "é" * 90
                member_name = "👩‍💻 Développeuse / 日本語 " + "名" * 90
                request = {"project": project, "setup": {
                    "manager_provider": provider, "team_name": team_name,
                    "manager_name": "🧭 Coordinación", "rules": "Synthetic rules.",
                    "members": [{"provider": provider, "role": "developer", "display_name": member_name}]}}
                created = manager.call("create_manager_project", request)
                self.assertTrue(created["ok"], created)
                self.assertEqual(created["project_name"], project)
                self.assertRegex(created["project"], '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
                project = created["project"]
                self.assertRegex(created["team"], '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
                self.assertEqual(created["team_name"], team_name)
                self.assertIn(team_name, client.review_text())
                self.assertIn(member_name, client.review_text())
                record = json.loads(self.cli("get-team-setup-local", project, created["team"]).stdout)["setup"]
                self.assertEqual(record["proposal"]["team_name"], team_name)
                self.assertEqual(record["proposal"]["members"][1]["display_name"], member_name)
                schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/desktop-setup.schema.json").read_text(encoding="utf-8"))
                self.assertEqual(list(Draft202012Validator(schema).iter_errors(record)), [])
                retried = manager.call("create_manager_project", request)
                self.assertEqual(retried["team"], created["team"])
                self.assertEqual(retried["member_chats"][f"{provider}_desktop_launch"]["requests"], [])

                bound = Client(desktop=(None, provider, self.base, self.base,
                               host if provider == "claude" else None), client_name=name)
                self.addCleanup(bound.close)
                owner = DesktopClient(bound, {"threadId": host} if provider == "codex" else None)
                self.assertEqual(owner.call("get_my_identity", {})["identity"]["team_name"], team_name)
                code = owner.call("issue_manager_invitation", {
                    "project": project, "team": created["team"], "request_id": '65d20299-76fe-4612-ba00-70ac7ae7bccb'})["code"]
                other_host = str(uuid.uuid4())
                other = Client(desktop_join=(provider, self.base, self.base,
                               other_host if provider == "claude" else None), client_name=name, elicitation="accept")
                self.addCleanup(other.close)
                invitee = DesktopClient(other, {"threadId": other_host} if provider == "codex" else None)
                joined_setup = {"manager_provider": provider, "team_name": "Other / 🧪",
                                "manager_name": "Other manager", "rules": "Synthetic rules.",
                                "members": [{"provider": provider, "role": "reviewer", "display_name": "Other reviewer"}]}
                joined_request = {"code": code, "setup": joined_setup}
                joined_setup["team_name"] = "  " + team_name.upper() + "  "
                self.assertEqual(invitee.call("join_manager_project", joined_request)["code"], "duplicate_team_name")
                joined_setup["team_name"] = "Other / 🧪"
                joined_setup["members"][0]["display_name"] = member_name
                self.assertEqual(invitee.call("join_manager_project", joined_request)["code"], "duplicate_member_name")
                joined_setup["members"][0]["display_name"] = " OTHER MANAGER "
                self.assertEqual(invitee.call("join_manager_project", joined_request)["code"], "duplicate_member_name")
                joined_setup["members"][0]["display_name"] = "Other reviewer"
                joined = invitee.call("join_manager_project", joined_request)
                self.assertTrue(joined["ok"], joined)
                self.assertEqual(joined["team_name"], "Other / 🧪")
                self.assertNotEqual(joined["team"], created["team"])
                invited_bound = Client(desktop=(None, provider, self.base, self.base,
                                       other_host if provider == "claude" else None), client_name=name)
                self.addCleanup(invited_bound.close)
                invited = DesktopClient(invited_bound, {"threadId": other_host} if provider == "codex" else None)
                self.assertEqual(invited.call("get_my_identity", {"project": project})["identity"]["project_name"], request["project"])
                contacts = invited.call("get_my_identity", {"project": project})["identity"]["authorized_manager_contacts"]
                self.assertEqual([contact["participant_id"] for contact in contacts], [created["manager"]])
                contacts = owner.call("get_my_identity", {"project": project})["identity"]["authorized_manager_contacts"]
                self.assertEqual([contact["participant_id"] for contact in contacts], [joined["manager"]])
                message = {"project": project, "sender": joined["manager"], "recipient": created["manager"],
                           "message_id": '0b707b3d-5772-43e8-bdb1-04019f77d208', "dedupe_key": '0b707b3d-5772-43e8-bdb1-04019f77d208',
                           "data_class": "synthetic", "body": "Synthetic manager message"}
                invalid = invited.call("send_message", {**message, "destination": joined["team"]})
                self.assertEqual(invalid["code"], "invalid_destination")
                self.assertEqual(invalid["field"], "destination")
                self.assertEqual(invited.call("send_message", message)["state"], "stored")
                self.assertEqual(owner.call("read_message", {"project": project, "message_id": '0b707b3d-5772-43e8-bdb1-04019f77d208'})["body"], message["body"])
                with closing(sqlite3.connect(self.base / "Rallysmith/rallysmith.sqlite")) as db:
                    db.execute("UPDATE grants SET revoked=1 WHERE principal=? AND peer=? AND action='send'",
                               (joined["manager"], created["manager"]))
                    db.commit()
                self.assertEqual(invited.call("get_my_identity", {"project": project})["identity"]["authorized_manager_contacts"], [])
                # Display names may repeat in an unrelated project.
                separate = invitee.call("create_manager_project", {**request, "project": project + "-other"})
                self.assertTrue(separate["ok"], separate)

    def test_custom_roles_survive_both_hosts_create_join_and_member_launch(self):
        roles = ["Business Analyst", "研发 / QA 🧪, R&D", "Business Analyst", "manager"]
        schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/desktop-setup.schema.json").read_text(encoding="utf-8"))
        for provider in ("codex", "claude"):
            with self.subTest(founder=provider):
                def connect(host_provider):
                    host = str(uuid.uuid4())
                    raw = Client(desktop_join=(host_provider, self.base, self.base, host if host_provider == "claude" else None),
                                 client_name="codex-mcp-client" if host_provider == "codex" else "claude-code", elicitation="accept")
                    self.addCleanup(raw.close)
                    return raw, DesktopClient(raw, {"threadId": host} if host_provider == "codex" else None)
                def setup(host_provider, prefix):
                    return {"team_name": prefix + " team", "manager_name": prefix + " owner", "manager_provider": host_provider,
                            "preset_id": "custom", "rules": "Synthetic rules.",
                            "members": [{"provider": host_provider, "role": role, "display_name": f"{prefix} member {index}"} for index, role in enumerate(roles)]}
                raw, owner = connect(provider)
                draft = setup(provider, "Founding " + provider)
                for invalid in ["", " ", "x\nrole", "x\u202e", "名" * 129]:
                    bad = {**draft, "members": [{**draft["members"][0], "role": invalid}]}
                    rejected = owner.call("create_manager_project", {"project": "Custom roles " + provider, "setup": bad})
                    self.assertEqual(rejected["code"], "invalid_roster_or_rules")
                    self.assertIn("setup.members[0].role", rejected["message"])
                self.assertEqual(raw.elicitation_messages, [])
                created = owner.call("create_manager_project", {"project": "Custom roles " + provider, "setup": draft})
                self.assertTrue(created["ok"], created)
                invitation = owner.call("issue_manager_invitation", {"project": created["project"], "team": created["team"], "request_id": str(uuid.uuid4())})["code"]
                other = "claude" if provider == "codex" else "codex"
                other_raw, invitee = connect(other)
                joined = invitee.call("join_manager_project", {"code": invitation, "setup": setup(other, "Invited " + other)})
                self.assertTrue(joined["ok"], joined)
                for host_provider, result, wire in [(provider, created, raw), (other, joined, other_raw)]:
                    record = json.loads(self.cli("get-team-setup-local", created["project"], result["team"]).stdout)["setup"]
                    self.assertEqual(list(Draft202012Validator(schema).iter_errors(record)), [])
                    self.assertEqual([m["role"] for m in record["proposal"]["members"][1:]], roles)
                    self.assertEqual(record["proposal"]["rules_permissions"]["publish"], [result["manager"]] if result is created else [])
                    requests = result["member_chats"][host_provider + "_desktop_launch"]["requests"]
                    self.assertEqual(len(requests), 4)
                    self.assertEqual({r["participant"] for r in requests}, {m["participant_id"] for m in record["proposal"]["members"][1:]})
                    self.assertIn("Business Analyst", wire.review_text())
                    self.assertIn("研发 / QA 🧪", wire.review_text())
                    manager_like = record["proposal"]["members"][-1]["participant_id"]
                    self.assertNotEqual(self.cli("issue-manager-code-local", created["project"], manager_like).returncode, 0)

    def test_duplicate_new_roster_names_do_not_leave_a_partial_mailbox(self):
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(client.close)
        manager = DesktopClient(client, {"threadId": str(uuid.uuid4())})
        request = {"project": "duplicate-names", "setup": {
            "manager_provider": "codex", "team_name": "A team", "manager_name": "Alex",
            "members": [{"provider": "codex", "role": "developer", "display_name": " alex "}],
            "rules": "Synthetic rules."}}
        self.assertEqual(manager.call("create_manager_project", request)["code"], "duplicate_member_name")
        self.assertFalse((self.base / "Rallysmith/mailboxes/duplicate-names").exists())
        request["setup"]["members"][0]["display_name"] = "Another name"
        self.assertTrue(manager.call("create_manager_project", request)["ok"])

    def test_join_generates_participant_ids_without_display_name_collisions(self):
        inviting_host = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, inviting_host).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": inviting_host})
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                code = issuer.call("issue_manager_invitation", {
                    "project": self.project, "team": self.team, "request_id": str(uuid.uuid4()),
                })["code"]
                host = str(uuid.uuid4())
                name = "codex-mcp-client" if provider == "codex" else "claude-code"
                session = host if provider == "claude" else None
                client = Client(desktop_join=(provider, self.base, self.base, session),
                                client_name=name, elicitation="accept")
                self.addCleanup(client.close)
                manager = DesktopClient(client, {"threadId": host} if provider == "codex" else None)
                request = {"code": code, "setup": {"team_name": f"joined-{provider}",
                    "manager_provider": provider, "manager_name": f"🧭 {provider} Name (Manager)",
                    "preset_id": "custom", "rules": "Synthetic rules.",
                    "members": [{"role": "developer", "provider": provider, "display_name": f"🤖 {provider} Name (Developer)"}]}}
                for forbidden in ({"manager": "chosen-manager"}, {"members": ["chosen-member"]}, {"team": "chosen-team"}):
                    rejected = client.request("tools/call", {"name": "join_manager_project",
                        "arguments": {**request, **forbidden},
                        "_meta": {"threadId": host} if provider == "codex" else {}})
                    self.assertTrue(rejected.get("isError"), rejected)
                joined = manager.call("join_manager_project", request)
                self.assertTrue(joined["ok"], joined)
                self.assertRegex(joined["manager"], '^[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$')
                route = f"{provider}_desktop_launch"
                child, = joined["member_chats"][route]["requests"]
                self.assertNotEqual(child["participant"], joined["manager"])
                self.assertEqual(manager.call("join_manager_project", request)["member_chats"][route]["requests"], [])

    def test_identity_recovery_preserves_bound_ids_and_rejects_spoofing_and_revocation(self):
        manager_host, member_host = str(uuid.uuid4()), str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, manager_host).returncode, 0)
        self.assertEqual(self.bind(self.developer_id, member_host).returncode, 0)
        server = Client(desktop=(None, "codex", self.base, self.base, None),
                        client_name="codex-mcp-client")
        self.addCleanup(server.close)
        member = DesktopClient(server, {"threadId": member_host})
        own = member.call("get_my_identity", {})["identity"]
        self.assertEqual(own["participant_id"], self.developer_id)
        self.assertEqual(own["chat_session_id"], member_host)
        self.assertEqual(own["role"], "developer")
        spoof = member.call("get_my_identity", {"participant_id": self.manager_id, "chat_session_id": manager_host})
        self.assertEqual(spoof["code"], "invalid_request")
        self.assertEqual(DesktopClient(server, {"threadId": str(uuid.uuid4())}).call("get_my_identity", {})["code"], "chat_not_bound")
        self.assertEqual(member.call("get_my_identity", {"project": 'fd8b6c77-3082-448b-9ddc-d8815e08755f'})["code"], "chat_not_bound")
        other_workspace = self.base / "other-checkout"
        other_workspace.mkdir()
        other = Client(desktop=(None, "codex", other_workspace, self.base, None),
                       client_name="codex-mcp-client")
        self.addCleanup(other.close)
        self.assertEqual(DesktopClient(other, {"threadId": member_host}).call("get_my_identity", {})["code"], "chat_not_bound")
        self.assertEqual(self.cli("revoke-local", self.project, self.developer_id).returncode, 0)
        self.assertEqual(member.call("get_my_identity", {})["code"], "chat_not_bound")
        self.assertEqual(DesktopClient(server, {"threadId": manager_host}).call("get_my_identity", {})["identity"]["participant_id"], self.manager_id)

    def test_requested_nine_chat_roster_joins_and_validation_identifies_the_field(self):
        issuer_host = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, issuer_host).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": issuer_host})
        code = issuer.call("issue_manager_invitation", {
            "project": self.project, "team": self.team, "request_id": '12cc31a8-b730-47ef-8e7d-813c077ab764',
        })["code"]
        host = str(uuid.uuid4())
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(client.close)
        manager = DesktopClient(client, {"threadId": host})
        ids = ["atlas", "pixel", "forge", "bolt", "ember", "sentinel", "probe", "echo"]
        roles = ["architect", "designer", "developer", "developer", "developer", "reviewer", "tester", "tester"]
        request = {"code": code,
                   "setup": {"team_name": "Requested team","manager_provider": "codex", "manager_name": "🚀 Nova (Manager)",
                             "preset_id": "large", "rules": "Read and adopt these synthetic team rules.",
                             "members": [{"role": role, "provider": "codex", "display_name": name}
                                         for name, role in zip(ids, roles)]}}
        invalid_setups = [
            ({"members": [{**request["setup"]["members"][0], "role": ''},
                          *request["setup"]["members"][1:]]}, "setup.members[0].role"),
            ({"preset_id": 'unknown'}, "setup.preset_id"),
            ({"manager_name": " "}, "setup.manager_name"),
        ]
        for changes, message in invalid_setups:
            with self.subTest(message=message):
                rejected = manager.call("join_manager_project", {
                    **request, "setup": {**request["setup"], **changes},
                })
                self.assertEqual(rejected["code"], "invalid_roster_or_rules")
                self.assertIn(message, rejected["message"])
        self.assertEqual(client.elicitation_messages, [])
        joined = manager.call("join_manager_project", request)
        self.assertTrue(joined["ok"], joined)
        self.assertEqual(len(client.elicitation_messages), 1)
        self.assertIn("8 members, 9 chats", client.review_text())
        launch = joined["member_chats"]["codex_desktop_launch"]
        generated = [item["participant"] for item in launch["requests"]]
        self.assertEqual(len(generated), len(ids))
        self.assertEqual(len(set(generated)), len(ids))
        self.assertTrue(all(__import__("re").fullmatch('[0-9a-f]{8}-[0-9a-f]{4}-[48][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}', value) for value in generated))
        retried = manager.call("join_manager_project", request)
        self.assertTrue(retried["ok"], retried)
        self.assertEqual(retried["member_chats"]["codex_desktop_launch"]["requests"], [])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM chat_bindings WHERE team=?", (joined["team"],)).fetchone()[0], 9)
        state = json.loads(self.cli("get-team-chats-local", self.project, joined["team"]).stdout)
        schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/chat-state.schema.json").read_text())
        self.assertEqual(list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(state)), [])

    def test_roster_above_previous_backend_limits_is_complete_in_contracts_and_runtime(self):
        host = str(uuid.uuid4())
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(client.close)
        manager = DesktopClient(client, {"threadId": host})
        count = 65
        ids = [f"member-{i}" for i in range(count)]
        request = {"project": "large-roster-test", "setup": {"team_name": "large-team", "manager_name": "Invited Manager","manager_provider": "codex", "preset_id": "custom",
                       "members": [{"provider": "codex", "role": "developer", "display_name": name} for name in ids],
                       "rules": "Synthetic rules for the full roster."}}
        created = manager.call("create_manager_project", request)
        self.assertTrue(created["ok"], created)
        self.assertEqual(len(created["member_chats"]["codex_desktop_launch"]["requests"]), count)
        setup = json.loads(self.cli("get-team-setup-local", created["project"], created["team"]).stdout)["setup"]
        schema = json.loads((Path(__file__).resolve().parents[2] / "tests/integration/schemas/desktop-setup.schema.json").read_text())
        self.assertEqual(list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(setup)), [])
        bound = Client(desktop=(None, "codex", self.base, self.base, None),
                       client_name="codex-mcp-client")
        self.addCleanup(bound.close)
        viewer = DesktopClient(bound, {"threadId": host})
        view = viewer.call("get_runtime_view", {"project": created["project"], "team": created["team"]})["runtime_view"]
        self.assertEqual(len(view["roster"]), count + 1)
        self.assertEqual(len(view["team_status"]["members"]), count + 1)
        self.validate("runtime_view", view)
        # The text-size restriction produces its own error before any mailbox is created.
        oversized = copy.deepcopy(request)
        oversized["project"] = "oversized-review"
        oversized["setup"]["team_name"] = "Oversized Review"
        oversized["setup"]["members"] = [{"provider": "codex", "role": "developer",
                                         "display_name": "x" * 80} for _ in range(500)]
        rejected = manager.call("create_manager_project", oversized)
        self.assertEqual(rejected["code"], "review_too_large")
        self.assertGreater(rejected["actual_bytes"], rejected["max_bytes"])
        self.assertFalse((self.base / "Rallysmith/mailboxes/oversized-review").exists())

    def test_registration_retry_and_cli_paths_do_not_attach(self):
        host = str(uuid.uuid4())
        cancelled = self.bind(self.developer_id, host, confirmation="")
        self.assertNotEqual(cancelled.returncode, 0)
        unbound = DesktopClient(self.desktop("codex"), {"threadId": host})
        self.assertEqual(unbound.call("list_unread", {})["code"], "chat_not_bound")
        initial = self.bind(self.developer_id, host)
        self.assertEqual(initial.returncode, 0, initial.stderr)
        registered = json.loads(initial.stdout.splitlines()[-1])
        self.assertEqual(registered, json.loads(self.bind(self.developer_id, host).stdout.splitlines()[-1]))
        self.assertNotEqual(self.bind(self.manager_id, host).returncode, 0)
        self.assertNotEqual(self.bind(self.developer_id, str(uuid.uuid4())).returncode, 0)
        bypass = self.cli("serve-chat-local", self.project, self.team, self.developer_id,
                          registered["binding_id"], text="")
        self.assertIn("desktop binding requires host context", bypass.stderr)
        reconcile = self.cli("reconcile-team-chat-local", self.project, self.team, self.developer_id)
        self.assertIn("desktop chat must be opened in its host", reconcile.stderr)
        wake = self.cli("wake-codex-local", self.project, self.team, self.developer_id, text="")
        self.assertIn("desktop chat wake is unavailable", wake.stderr)

    def test_unbound_chats_cannot_send_or_change_tasks(self):
        manager_id, developer_id, other = (str(uuid.uuid4()) for _ in range(3))
        reviewer_id = "local_" + str(uuid.uuid4())
        for who, host in ((self.manager_id, manager_id), (self.developer_id, developer_id), (self.reviewer_id, reviewer_id)):
            registered = self.bind(who, host)
            self.assertEqual(registered.returncode, 0, registered.stderr)

        codex = self.desktop("codex")
        manager = DesktopClient(codex, {"threadId": manager_id})
        developer = DesktopClient(codex, {"threadId": developer_id,
                                            "x-codex-turn-metadata": json.dumps({"thread_id": developer_id})})
        reviewer = DesktopClient(self.desktop("claude", reviewer_id))
        for participant in (manager, developer, reviewer):
            self.adopt(participant)
        self.assertTrue(self.create(manager)["ok"])
        self.assertTrue(self.create(manager, '0d72190a-c69e-46a1-938f-a8fb22ca0784', owner=self.reviewer_id)["ok"])

        changes = {"project": self.project, "team": self.team, "request_id": '5d75a205-33b2-433e-ab52-734866f4b9e7',
                   "expected_revision": 1, "status": "in_progress", "evidence": []}
        send = {"project": self.project, "recipient": self.manager_id, "message_id": 'de0ed110-bdc5-45bb-849b-9c471ee91c5f',
                "dedupe_key": 'de0ed110-bdc5-45bb-849b-9c471ee91c5f', "body": "Synthetic Desktop binding test",
                "destination": "pilot-mailbox", "data_class": "synthetic"}
        for unbound, actor, task in (
            (DesktopClient(codex, {"threadId": other}), self.developer_id, '514c5c68-9c1a-4650-87b0-3d29f3cedb8f'),
            (DesktopClient(self.desktop("claude", reviewer_id.removeprefix("local_"))), self.reviewer_id, '0d72190a-c69e-46a1-938f-a8fb22ca0784'),
        ):
            self.assertEqual(unbound.call("send_message", {**send, "sender": actor})["code"], "chat_not_bound")
            self.assertEqual(unbound.call("update_team_task", {**changes, "task_id": task})["code"], "chat_not_bound")
        spoof = DesktopClient(codex)
        self.assertEqual(spoof.call("send_message", {**send, "sender": self.developer_id,
                                                    "threadId": developer_id})["code"], "missing_host_identity")
        conflicting = DesktopClient(codex, {"threadId": developer_id,
                                              "x-codex-turn-metadata": {"thread_id": other}})
        self.assertEqual(conflicting.call("send_message", {})["code"], "missing_host_identity")
        wrong_client = DesktopClient(self.desktop("codex", name='unknown'), {"threadId": developer_id})
        self.assertEqual(wrong_client.call("send_message", {})["code"], "unexpected_client")
        wrong_workspace = self.base / 'e433fa18-8768-45e5-88ce-6a5fac61fa45'
        wrong_workspace.mkdir()
        wrong_scope = DesktopClient(self.desktop("codex", workspace=wrong_workspace), {"threadId": developer_id})
        self.assertEqual(wrong_scope.call("send_message", {})["code"], "chat_not_bound")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM messages").fetchone()[0], 0)

        for participant, who, task in ((developer, self.developer_id, '514c5c68-9c1a-4650-87b0-3d29f3cedb8f'), (reviewer, self.reviewer_id, '0d72190a-c69e-46a1-938f-a8fb22ca0784')):
            sent = participant.call("send_message", {**send, "sender": who, "message_id": who, "dedupe_key": who})
            self.assertTrue(sent["ok"], sent)
            updated = participant.call("update_team_task", {**changes, "task_id": task})
            self.assertTrue(updated["ok"], updated)
            self.assertEqual(updated["task"]["revision"], 2)

        view = manager.call("get_runtime_view", {"project": self.project, "team": self.team})["runtime_view"]
        self.validate("runtime_view", view)
        self.assertEqual(view["team_status"]["binding_evidence"], "owner_registration_or_launcher_observation")
        self.assertTrue(any(event["source"] == "owner_desktop_registration" for event in view["activity"]))

        revoked = self.cli("revoke-local", self.project, self.developer_id)
        self.assertEqual(revoked.returncode, 0, revoked.stderr)
        self.assertEqual(developer.call("send_message", {**send, "sender": self.developer_id})["code"], "unauthorized")

    def test_only_bound_manager_can_issue_and_retry_one_time_invitation(self):
        manager_id, developer_id = str(uuid.uuid4()), str(uuid.uuid4())
        for who, host in ((self.manager_id, manager_id), (self.developer_id, developer_id)):
            registered = self.bind(who, host)
            self.assertEqual(registered.returncode, 0, registered.stderr)
        server = self.desktop("codex")
        manager = DesktopClient(server, {"threadId": manager_id})
        developer = DesktopClient(server, {"threadId": developer_id})
        outsider = DesktopClient(server, {"threadId": str(uuid.uuid4())})
        request = {"project": self.project, "team": self.team, "request_id": '5b72fa1a-e080-4ed8-a5ec-19c243ebfa64'}
        self.assertEqual(developer.call("issue_manager_invitation", request)["code"], "unauthorized")
        self.assertEqual(outsider.call("issue_manager_invitation", request)["code"], "chat_not_bound")
        first = manager.call("issue_manager_invitation", request)
        self.assertTrue(first["ok"], first)
        self.assertEqual(manager.call("issue_manager_invitation", request), first)
        another_manager_connection = DesktopClient(self.desktop("codex"), {"threadId": manager_id})
        concurrent_request = {**request, "request_id": '9c1c0f47-9649-4f1e-b382-d638c6a8aeae'}
        with ThreadPoolExecutor(max_workers=2) as pool:
            attempts = list(pool.map(lambda c: c.call("issue_manager_invitation", concurrent_request),
                                     (manager, another_manager_connection)))
        self.assertEqual(attempts[0], attempts[1])
        self.assertTrue(attempts[0]["ok"])
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM manager_invitation_codes").fetchone()[0], 2)
            self.assertNotIn(first["code"].split(".")[1], repr(db.execute(
                "SELECT * FROM manager_invitation_codes").fetchall()))
        join = {"code": first["code"], "setup": {"team_name": "other-team", "manager_name": "Invited Manager",
            "manager_provider": "codex", "rules": "Synthetic rules.",
            "members": [{"role": "reviewer", "provider": "codex", "display_name": "Invited Reviewer"}]}}
        joining_client = Client(desktop_join=("codex", self.base, self.base, None),
                                client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(joining_client.close)
        competing_client = Client(desktop_join=("codex", self.base, self.base, None),
                                  client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(competing_client.close)
        joiners = [DesktopClient(client, {"threadId": str(uuid.uuid4())})
                   for client in (joining_client, competing_client)]
        with ThreadPoolExecutor(max_workers=2) as pool:
            outcomes = list(pool.map(lambda joiner: joiner.call("join_manager_project", join), joiners))
        self.assertEqual(sum(bool(result.get("ok")) for result in outcomes), 1, outcomes)
        loser = joiners[next(index for index, result in enumerate(outcomes) if not result.get("ok"))]
        self.assertEqual(loser.call("join_manager_project", join)["code"], "join_unavailable")
        self.assertEqual(manager.call("issue_manager_invitation", request)["code"], "invitation_unavailable")
        second = manager.call("issue_manager_invitation", {**request, "request_id": '4418ebcc-848e-45d3-9647-92f20aca11a4'})
        self.assertTrue(second["ok"], second)
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE manager_invitation_codes SET expires_at=0 WHERE redeemed_team IS NULL")
            db.commit()
        self.assertEqual(manager.call("issue_manager_invitation", {**request, "request_id": '4418ebcc-848e-45d3-9647-92f20aca11a4'})["code"],
                         "invitation_unavailable")
        self.assertEqual(self.cli("rotate-local", self.project, self.manager_id).returncode, 0)
        resumed = DesktopClient(self.desktop("codex"), {"threadId": manager_id})
        self.assertEqual(resumed.call("issue_manager_invitation", {**request, "request_id": '4418ebcc-848e-45d3-9647-92f20aca11a4'})["code"],
                         "request_conflict")

    def test_claude_missing_card_keeps_join_pending_without_browser_or_form_fallback(self):
        issuer_host = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, issuer_host).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": issuer_host})
        invitation = issuer.call("issue_manager_invitation", {
            "project": self.project, "team": self.team, "request_id": str(uuid.uuid4())})["code"]
        request = {"code": invitation, "setup": {
            "team_name": "Pending Card Team", "manager_provider": "claude",
            "manager_name": "Card Manager", "members": [
                {"role": "reviewer", "provider": "claude", "display_name": "Card Reviewer"}],
            "rules": "Exact rules: </script><img src=x>"}}
        self.publish_fixture_project_rules(issuer, request["setup"]["rules"])
        with closing(Client(desktop_join=("claude", self.base, self.base, str(uuid.uuid4())),
                            client_name="claude-code", inline=True)) as claude:
            pending = claude.call("join_manager_project", request)
            self.assertEqual(pending["code"], "review_pending", pending)
            self.assertNotIn("owner_review_command", pending)
            self.assertIn("If the card is unavailable or the wait is cancelled, stop.", pending["next_step"])
            unavailable = claude.request("tools/call", {"name": "show_rallysmith_review",
                "arguments": {"review_id": pending["review_id"]}})
            self.assertTrue(unavailable["isError"])
            self.assertIn("Review card unavailable", unavailable["content"][0]["text"])
            self.assertEqual(claude.request("resources/list", {})["resources"], [])
            self.assertEqual(claude.call("join_manager_project", request)["review_id"], pending["review_id"])
            with closing(sqlite3.connect(self.db)) as db:
                self.assertIsNone(db.execute("SELECT redeemed_team FROM manager_invitation_codes").fetchone()[0])
                self.assertEqual(db.execute("SELECT COUNT(*) FROM teams WHERE name=?", ("Pending Card Team",)).fetchone()[0], 0)
            self.assertNotEqual(self.cli("serve-review-local", pending["review_id"]).returncode, 0)

    def test_claude_card_decision_is_bound_to_the_exact_join_and_origin(self):
        inviting_host = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, inviting_host).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": inviting_host})
        code = issuer.call("issue_manager_invitation", {
            "project": self.project, "team": self.team, "request_id": '6292823b-8362-419b-b6d5-7df5d01acd4d'
        })["code"]
        request = {"code": code, "setup": {"team_name": "card-team",
                       "manager_provider": "claude",
                       "manager_name": "Card Manager",
                       "members": [{"role": "reviewer", "provider": "claude",
                                    "display_name": "🛡️ Nova (Reviewer)"}],
                       "rules": "Review this exact proposal."
                   }}

        self.publish_fixture_project_rules(issuer, request["setup"]["rules"])
        manager_host = str(uuid.uuid4())
        manager_desktop = "local_" + str(uuid.uuid4())

        def manager(host):
            client = Client(desktop_join=("claude-code", self.base, self.base, host),
                            client_name="claude-code", inline=True)
            self.addCleanup(client.close)
            return client

        owner_chat, other_chat = manager(manager_host), manager("local_" + str(uuid.uuid4()))
        card = Client(review_card=(self.base, self.base), client_name="local-agent-mode-review-test")
        self.addCleanup(card.close)
        tools = {tool["name"]: tool for tool in card.request("tools/list", {})["tools"]}
        project_tools = {tool["name"] for tool in owner_chat.request("tools/list", {})["tools"]}
        self.assertEqual(set(tools), {"show_rallysmith_review", "record_rallysmith_decision",
                                      "probe_rallysmith_review"})
        self.assertTrue(set(tools).isdisjoint(project_tools))
        self.assertIn("onboard_team_member", project_tools)
        with self.assertRaises(AssertionError) as rejected:
            card.request("tools/call", {"name": "get_my_identity", "arguments": {}})
        self.assertEqual(rejected.exception.args[0]["code"], -32602)
        self.assertEqual(tools["record_rallysmith_decision"]["_meta"]["ui"]["visibility"], ["app"])
        uri = tools["show_rallysmith_review"]["_meta"]["ui"]["resourceUri"]
        self.assertEqual(uri, "ui://rallysmith-desktop-review/review.html")
        resource = card.request("resources/read", {"uri": uri})["contents"][0]
        self.assertEqual(resource["mimeType"], "text/html;profile=mcp-app")

        def stage(client, proposal):
            response = client.request("tools/call", {"name": "join_manager_project", "arguments": proposal})
            self.assertFalse(response.get("isError", False), response)
            result = json.loads(response["content"][0]["text"])
            self.assertEqual(result["code"], "review_pending")
            self.assertEqual(result["review_tool"], "mcp__rallysmith-review__show_rallysmith_review")
            self.assertIn("wait_for_setup_review", result["next_step"])
            self.assertNotIn("owner_review_command", result)
            return result["review_id"]

        def open_card(review_id, **route):
            result = card.request("tools/call", {"name": "show_rallysmith_review",
                                                "arguments": {"review_id": review_id, **route}})
            view = result["_meta"]["rallysmithReview"]
            self.assertEqual(view["title"], view["message"].splitlines()[0])
            self.assertNotIn(view["proof"], json.dumps(result["content"]))
            self.assertNotIn(code, json.dumps(result))
            return view

        def decide(view, decision, **extra):
            return card.request("tools/call", {
                "name": "record_rallysmith_decision",
                "arguments": {"review_id": view["review_id"], "proof": view["proof"],
                              "decision": decision, **extra}
            })

        first = stage(owner_chat, request)
        with closing(sqlite3.connect(self.base / "Rallysmith" / "rallysmith.sqlite")) as db:
            db.execute("ALTER TABLE reviews DROP COLUMN route")
        self.assertFalse(card.call("probe_rallysmith_review", {"review_id": first})["ok"])
        self.assertEqual(stage(owner_chat, request), first)
        with closing(sqlite3.connect(self.base / "Rallysmith" / "rallysmith.sqlite")) as db:
            before = db.execute("SELECT proof,decision FROM reviews WHERE id=?", (first,)).fetchone()
            probe = card.call("probe_rallysmith_review", {"review_id": first})
            self.assertTrue(probe["ok"], probe)
            self.assertEqual(db.execute("SELECT proof,decision FROM reviews WHERE id=?",
                                        (first,)).fetchone(), before)
        proof = probe["route_proof"]
        verification = {"review_id": first, "route_proof": proof}
        verified = owner_chat.call("verify_rallysmith_review", verification)
        self.assertEqual(verified["state"], "verified")
        opening = {"review_id": first, "open_proof": verified["open_proof"]}
        self.assertFalse(other_chat.call("verify_rallysmith_review", verification)["ok"])
        forged = {**verification, "route_proof": proof[:-1] + ("1" if proof[-1] == "0" else "0")}
        self.assertFalse(owner_chat.call("verify_rallysmith_review", forged)["ok"])
        self.assertTrue(card.request("tools/call", {"name": "show_rallysmith_review",
                                                    "arguments": {**opening, "open_proof": proof}})["isError"])
        with closing(Client(review_card=(self.base, self.base),
                            client_name="local-agent-mode-review-test")) as other_card:
            self.assertTrue(other_card.request("tools/call", {"name": "show_rallysmith_review",
                                                              "arguments": opening})["isError"])
        with tempfile.TemporaryDirectory(dir=self.base) as other_mailbox:
            with closing(Client(review_card=(self.base, Path(other_mailbox)),
                                client_name="local-agent-mode-review-test")) as other_card:
                self.assertFalse(other_card.call("probe_rallysmith_review", {"review_id": first})["ok"])
                self.assertFalse((Path(other_mailbox) / "Rallysmith").exists())
        view = open_card(first, open_proof=verified["open_proof"])
        self.assertTrue(decide({**view, "proof": verified["open_proof"]}, "approve")["isError"])
        second_view = open_card(first)
        self.assertEqual(view["proof"], second_view["proof"])
        self.assertIn(request["setup"]["rules"], view["message"])
        self.assertEqual(other_chat.call("wait_for_setup_review", {"review_id": first})["code"],
                         "review_unavailable")
        self.assertTrue(decide({**view, "proof": "0" * 64}, "approve")["isError"])
        self.assertEqual(stage(owner_chat, request), first)
        with ThreadPoolExecutor(max_workers=1) as worker:
            waiting = worker.submit(owner_chat.call, "wait_for_setup_review", {"review_id": first})
            with self.assertRaises(TimeoutError):
                waiting.result(timeout=0.5)
            self.assertFalse(decide(view, "request_changes", changes="Change the team name")["isError"])
            self.assertEqual(waiting.result(timeout=5)["state"], "decision_recorded")
        changed = owner_chat.call("join_manager_project", request)
        self.assertEqual(changed["code"], "changes_requested")
        self.assertEqual(changed["changes"], "Change the team name")
        self.assertTrue(decide(view, "approve")["isError"])

        revised = {**request, "setup": {**request["setup"], "team_name": "revised-card-team"}}
        current = stage(owner_chat, revised)
        self.assertNotEqual(current, first)
        self.assertNotEqual(stage(other_chat, revised), current)
        view = open_card(current)
        self.assertIn(revised["setup"]["team_name"], view["message"])
        self.assertIn("authorizes opening one new chat", view["message"])
        with ThreadPoolExecutor(max_workers=1) as worker:
            waiting = worker.submit(owner_chat.call, "wait_for_setup_review", {"review_id": current})
            with self.assertRaises(TimeoutError):
                waiting.result(timeout=0.5)
            self.assertFalse(decide(view, "approve")["isError"])
            self.assertEqual(waiting.result(timeout=5)["state"], "decision_recorded")
        self.assertFalse(decide(view, "approve")["isError"])
        self.assertTrue(decide(view, "request_changes", changes="different decision")["isError"])
        self.assertNotEqual(stage(other_chat, revised), current)
        joined = owner_chat.call("join_manager_project", revised)
        self.assertTrue(joined["ok"], joined)
        self.assertEqual(joined["manager_chat_title"], revised["setup"]["manager_name"])
        self.assertIn("Rename this manager chat", joined["next_step"])
        self.assertIn("member_chats", joined["next_step"])
        self.assertIn("onboard_team_member", joined["next_step"])
        bound_client = Client(desktop=(None, "claude", self.base, self.base, manager_host),
                              client_name="claude-code", inline=True)
        self.addCleanup(bound_client.close)
        team = {"project": self.project, "team": joined["team"]}
        reserved = joined["member_chats"]
        self.assertTrue(reserved["ok"], reserved)
        self.assertFalse(reserved["all_created"])
        native = reserved["claude_desktop_launch"]
        self.assertIn("mcp__ccd_session__start_session", native["next_step"])
        self.assertEqual(native["manager_thread_id"], manager_host)
        member, = native["requests"]
        self.assertIn(member["claim_id"], member["prompt"])
        self.assertIsNone(reserved["chat_relationships"][0]["member_chat_id"])

        appdata = self.base / "appdata"
        records = appdata / "Claude" / "claude-code-sessions" / "profile" / "workspace"
        records.mkdir(parents=True)
        config = self.base / "claude"
        transcripts = config / "projects" / "workspace"
        transcripts.mkdir(parents=True)
        child_id = str(uuid.uuid4())
        child_desktop = "local_" + str(uuid.uuid4())
        (records / f"{manager_desktop}.json").write_text(json.dumps({
            "sessionId": manager_desktop, "cliSessionId": manager_host, "cwd": str(self.base),
        }), encoding="utf-8")
        def save_claude_launch(parent, **overrides):
            (records / f"{child_desktop}.json").write_text(json.dumps({
                "sessionId": child_desktop, "cliSessionId": child_id, "cwd": str(self.base),
                "title": member["title"].replace("\ufe0f", ""), "spawnedFrom": {"sessionId": parent, "sideSession": True},
                **overrides,
            }), encoding="utf-8")
        (transcripts / f"{child_id}.jsonl").write_text(json.dumps({
            "type": "user", "sessionId": child_id, "cwd": str(self.base), "promptSource": "sdk",
            "message": {"content": "Host context\n" + member["prompt"]},
        }) + "\n", encoding="utf-8")
        child = Client(desktop=(None, "claude", self.base, self.base, child_id),
                       client_name="claude-code", host_env={"APPDATA": str(appdata), "CLAUDE_CONFIG_DIR": str(config)})
        self.addCleanup(child.close)
        onboarding = {**team, "claim_id": member["claim_id"]}
        save_claude_launch("local_" + str(uuid.uuid4()))
        report = {**onboarding, "child_id": child_desktop}
        self.assertEqual(child.call("onboard_team_member", onboarding)["code"], "launch_registration_pending")
        self.assertEqual(child.call("record_desktop_member_launch", report)["code"], "chat_not_bound")
        self.assertEqual(issuer.call("record_desktop_member_launch", report)["code"], "unauthorized")
        self.assertTrue(bound_client.call("record_desktop_member_launch", report)["ok"])
        self.assertIsNone(bound_client.call("get_team_status", team)["chat_relationships"][0]["member_desktop_id"])
        self.assertEqual(child.call("onboard_team_member", onboarding)["code"], "claude_startup_unverified")
        with closing(Client(desktop=(None, "claude", self.base, self.base, str(uuid.uuid4())),
                            client_name="claude-code", host_env={"APPDATA": str(appdata),
                                                                 "CLAUDE_CONFIG_DIR": str(config)})) as impostor:
            save_claude_launch(manager_desktop)
            self.assertEqual(impostor.call("onboard_team_member", onboarding)["code"], "claude_startup_unverified")
        for overrides in ({"title": "Other member"}, {"title": member["title"].replace("🛡", "🏛")},
                          {"isArchived": True}, {"cwd": str(self.base / '7d1aaaf8-2fb4-492b-9bb1-af73bf47eab9')}):
            save_claude_launch(manager_desktop, **overrides)
            self.assertEqual(child.call("onboard_team_member", onboarding)["code"], "claude_startup_unverified")
        transcript = transcripts / f"{child_id}.jsonl"
        welcome = transcript.read_text(encoding="utf-8")
        transcript.write_text(welcome.replace(member["claim_id"], str(uuid.uuid4())), encoding="utf-8")
        save_claude_launch(manager_desktop)
        self.assertEqual(child.call("onboard_team_member", onboarding)["code"], "claude_startup_unverified")
        transcript.write_text(welcome, encoding="utf-8")
        # An unrelated record with the same conversation ID must not be opened.
        other_desktop = "local_" + str(uuid.uuid4())
        duplicate = json.loads((records / f"{child_desktop}.json").read_text(encoding="utf-8"))
        duplicate["sessionId"] = other_desktop
        (records / f"{other_desktop}.json").write_text(json.dumps(duplicate), encoding="utf-8")
        linked = child.call("onboard_team_member", onboarding)["chat_relationship"]
        self.assertEqual(linked["creator_chat_id"], manager_host)
        self.assertEqual(linked["creator_desktop_id"], manager_desktop)
        self.assertEqual(linked["member_chat_id"], child_id)
        self.assertEqual(linked["member_desktop_id"], child_desktop)
        self.assertTrue(linked["native_parent_verified"])
        recovered_child = Client(desktop=(None, "claude", self.base, self.base, child_id),
                                 client_name="claude-code")
        self.addCleanup(recovered_child.close)
        child_identity = recovered_child.call("get_my_identity", {})["identity"]
        self.assertEqual(child_identity["participant_id"], member["participant"])
        self.assertEqual(child_identity["chat_session_id"], child_id)
        self.assertEqual(child_identity["chat_relationship"], linked)
        self.assertEqual(child.call("onboard_team_member", onboarding)["chat_relationship"], linked)
        self.assertEqual(bound_client.call("get_team_status", team)["chat_relationships"], [linked])
        retry = bound_client.call("create_team_chats", team)
        self.assertEqual(retry["code"], "review_pending")
        launch_review = {"review_id": retry["review_id"]}
        probe = card.call("probe_rallysmith_review", launch_review)
        verified = bound_client.call("verify_rallysmith_review",
                                     {**launch_review, "route_proof": probe["route_proof"]})
        self.assertEqual(verified.get("state"), "verified", verified)
        view = open_card(launch_review["review_id"], open_proof=verified["open_proof"])
        self.assertFalse(decide(view, "approve")["isError"])
        self.assertEqual(bound_client.call("create_team_chats", team)["claude_desktop_launch"]["requests"], [])

    def test_desktop_join_requires_owner_approval_and_binds_atomically(self):
        manager_id = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, manager_id).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": manager_id})
        code = issuer.call("issue_manager_invitation", {
            "project": self.project, "team": self.team, "request_id": '1cbccaa9-c329-434d-9b58-56151fa8bfe1'
        })["code"]
        host = "local_" + str(uuid.uuid4())
        request = {"code": code, "setup": {"team_name": "joined-team", "manager_name": "Invited Manager",
                       "manager_provider": "claude",
                       "members": [{"role": "reviewer", "provider": "claude", "display_name": "Invited Reviewer"}],
                       "rules": "Review the exact synthetic artifact."
                   }}
        self.publish_fixture_project_rules(issuer, request["setup"]["rules"])
        with closing(sqlite3.connect(self.db)) as db:
            teams_before_review = db.execute("SELECT COUNT(*) FROM teams WHERE project=?", (self.project,)).fetchone()[0]
        def join_client(session, decision):
            client = Client(desktop_join=("claude", self.base, self.base, session),
                            client_name="claude-code", elicitation=decision)
            self.addCleanup(client.close)
            return client

        denied = join_client(host, "decline")
        connection = denied.call("inspect_desktop_join_connection", {})["connection"]
        self.assertEqual(connection["reported_client"], "claude-code")
        self.assertTrue(connection["client_matches"])
        self.assertEqual(connection["host_identity"], "valid")
        self.assertTrue(connection["form_elicitation_advertised"])
        self.assertEqual(denied.elicitation_messages, [])
        wrong_client = Client(desktop_join=("claude", self.base, self.base, host),
                              client_name="unknown-host", elicitation="accept")
        self.addCleanup(wrong_client.close)
        rejected = wrong_client.call("join_manager_project", request)
        self.assertEqual(rejected["code"], "unexpected_client")
        self.assertEqual(rejected["connection"]["reported_client"], "unknown-host")
        self.assertEqual(wrong_client.elicitation_messages, [])
        # A stateless Desktop connection has no initialize peer. It must still
        # supply the expected name and complete the same owner review.
        for client_name in (None, "unknown-host", "claude-code"):
            inline = Client(desktop_join=("claude", self.base, self.base, host),
                            client_name=client_name, elicitation="decline", inline=True)
            self.addCleanup(inline.close)
            connection = inline.call("inspect_desktop_join_connection", {})["connection"]
            self.assertEqual(connection["client_metadata_source"], "request")
            self.assertEqual(connection["reported_client"], client_name)
            self.assertTrue(connection["form_elicitation_advertised"])
            reply = inline.request("tools/call", {"name": "join_manager_project", "arguments": request})
            if client_name == "claude-code":
                pending = json.loads(reply["content"][0]["text"])
                self.assertEqual(pending["code"], "review_pending")
                self.assertNotIn(code, json.dumps(reply))
                self.assertEqual(inline.elicitation_messages, [])
                approve = {"owner_review": {"action": "accept", "content": {"decision": "Yes"}}}
                forged = inline.request("tools/call", {"name": "join_manager_project", "arguments": request,
                    "requestState": "invented", "inputResponses": approve})
                self.assertEqual(json.loads(forged["content"][0]["text"])["review_id"], pending["review_id"])
                altered = inline.call("join_manager_project", {**request, "setup": {**request["setup"], "team_name": "changed-team"}})
                self.assertEqual(altered["code"], "review_pending")
                self.assertNotEqual(altered["review_id"], pending["review_id"])
                original = inline.call("join_manager_project", request)
                with closing(Client(review_card=(self.base, self.base))) as card:
                    view = card.request("tools/call", {"name": "show_rallysmith_review",
                        "arguments": {"review_id": original["review_id"]}})["_meta"]["rallysmithReview"]
                    result = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
                        "review_id": view["review_id"], "proof": view["proof"], "decision": "request_changes", "changes": "Use another name."}})
                    self.assertFalse(result.get("isError"), result)
                revised = inline.call("join_manager_project", request)
                self.assertEqual(revised["code"], "changes_requested")
            else:
                response = json.loads(reply["content"][0]["text"])
                self.assertEqual(response["code"], "unexpected_client")
                self.assertEqual(inline.elicitation_messages, [])
        spoofed = DesktopClient(wrong_client, {
            "io.modelcontextprotocol/clientInfo": {"name": "claude-code", "version": "1"}
        })
        self.assertEqual(spoofed.call("join_manager_project", request)["code"], "unexpected_client")
        guidance = denied.call("get_manager_setup_guidance", {"preset_id": "small-team"})
        self.assertTrue(guidance["ok"], guidance)
        self.assertEqual(guidance["preset"]["id"], "small-team")
        self.assertTrue(all(member["provider"] == "claude" for member in guidance["preset"]["members"]))
        self.assertIn("join_setup", guidance["guidance"])
        self.assertTrue(guidance["recommended_rules"].strip())
        self.assertEqual(denied.call("get_manager_setup_guidance", {"preset_id": 'missing'})["code"], "unknown_preset")
        self.assertEqual(denied.call("join_manager_project", request)["code"], "review_pending")
        self.assertIn("inviting manager", denied.review_text().lower())
        self.assertIn(request["setup"]["rules"], denied.review_text())
        self.assertNotIn(code, denied.review_text())
        absent = join_client(None, "accept")
        self.assertEqual(absent.call("join_manager_project", request)["code"], "missing_host_identity")
        no_approval = join_client(host, None)
        unavailable = no_approval.call("join_manager_project", request)
        self.assertEqual(unavailable["code"], "review_pending")
        self.assertIn("review_tool", unavailable)
        mismatch = join_client(host, "accept")
        wrong_provider = {**request, "setup": {**request["setup"], "manager_provider": "codex"}}
        self.assertEqual(mismatch.call("join_manager_project", wrong_provider)["code"], "invalid_roster_or_rules")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM teams WHERE project=?", (self.project,)).fetchone()[0], teams_before_review)
        accepted = join_client(host, "accept")
        joined = accepted.call("join_manager_project", request)
        self.assertTrue(joined["ok"], joined)
        self.assertIn("member_chats", joined["next_step"])
        self.assertIn("onboard_team_member", joined["next_step"])
        retried = accepted.call("join_manager_project", request)
        self.assertTrue(retried["ok"])
        self.assertEqual(retried["member_chats"]["claude_desktop_launch"]["requests"], [])
        continuation = {"name": "join_manager_project", "arguments": request}
        pending = inline.request("tools/call", continuation)
        approved = inline.request("tools/call", {**continuation, "requestState": "forged",
                                               "inputResponses": approve})
        still_pending = json.loads(approved["content"][0]["text"])
        self.assertEqual(still_pending["code"], "review_pending")
        with closing(Client(review_card=(self.base, self.base))) as card:
            view = card.request("tools/call", {"name": "show_rallysmith_review",
                "arguments": {"review_id": still_pending["review_id"]}})["_meta"]["rallysmithReview"]
            decision = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
                "review_id": view["review_id"], "proof": view["proof"], "decision": "approve"}})
            self.assertFalse(decision.get("isError"), decision)
        continued = inline.call("join_manager_project", request)
        self.assertTrue(continued["ok"], continued)
        self.assertEqual(continued["member_chats"]["claude_desktop_launch"]["requests"], [])
        inline_manager = Client(desktop=(None, "claude", self.base, self.base, host),
                                client_name="claude-code", elicitation="decline", inline=True)
        self.addCleanup(inline_manager.close)
        launch = {"name": "create_team_chats", "arguments": {"project": self.project, "team": continued["team"]}}
        launch_review = inline_manager.request("tools/call", launch)
        pending_launch = json.loads(launch_review["content"][0]["text"])
        self.assertEqual(pending_launch["code"], "review_pending")
        stopped = inline_manager.request("tools/call", {**launch, "requestState": "forged",
                                                        "inputResponses": {"owner_review": {"action": "accept"}}})
        self.assertEqual(json.loads(stopped["content"][0]["text"])["review_id"], pending_launch["review_id"])
        other = join_client("local_" + str(uuid.uuid4()), "accept")
        self.assertEqual(other.call("join_manager_project", request)["code"], "join_unavailable")
        changed = {**request, "setup": {**request["setup"], "team_name": "different-team"}}
        self.assertEqual(accepted.call("join_manager_project", changed)["code"], "join_unavailable")
        manager = DesktopClient(self.desktop("claude", host))
        rules = manager.call("get_team_rules", {"project": self.project, "team": continued["team"], "include_content": True})
        self.assertTrue(rules["ok"], rules)
        self.assertEqual(rules["rules"]["content"], request["setup"]["rules"])
        self.assertEqual(self.cli("join-manager-team-local", text=json.dumps(request)).returncode != 0, True)

    def test_expired_invitation_reports_expiry_and_can_be_replaced(self):
        manager_id = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, manager_id).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": manager_id})
        invite = {"project": self.project, "team": self.team, "request_id": 'b2e03d3f-34a9-470c-9049-8c44484a3363'}
        code = issuer.call("issue_manager_invitation", invite)["code"]
        with closing(sqlite3.connect(self.db)) as db:
            db.execute("UPDATE manager_invitation_codes SET expires_at=0 WHERE redeemed_team IS NULL")
            db.commit()
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(client.close)
        invitee = DesktopClient(client, {"threadId": str(uuid.uuid4())})
        request = {"code": code, "setup": {"team_name": "fresh-team", "manager_name": "Invited Manager",
                       "manager_provider": "codex", "rules": "Synthetic rules.",
                       "members": [{"role": "reviewer", "provider": "codex", "display_name": "Invited Reviewer"}]}}
        expired = invitee.call("join_manager_project", request)
        self.assertEqual(expired["code"], "invitation_expired")
        self.assertIn("new invitation", expired["message"])
        request["code"] = issuer.call("issue_manager_invitation", {**invite, "request_id": 'f0297d12-e350-47b4-8628-8c798ef89a55'})["code"]
        self.assertTrue(invitee.call("join_manager_project", request)["ok"])

    def test_failed_host_registration_does_not_consume_invitation(self):
        manager_id = str(uuid.uuid4())
        self.assertEqual(self.bind(self.manager_id, manager_id).returncode, 0)
        issuer = DesktopClient(self.desktop("codex"), {"threadId": manager_id})
        code = issuer.call("issue_manager_invitation", {
            "project": self.project, "team": self.team, "request_id": '0e5f4a68-47e4-4a25-9e76-72545740335a'
        })["code"]
        request = {"code": code, "setup": {"team_name": "joined-team", "manager_name": "Invited Manager",
                       "manager_provider": "codex",
                       "members": [{"role": "reviewer", "provider": "codex", "display_name": "Invited Reviewer"}],
                       "rules": "Synthetic rules."
                   }}
        client = Client(desktop_join=("codex", self.base, self.base, None),
                        client_name="codex-mcp-client", elicitation="accept")
        self.addCleanup(client.close)
        duplicate = DesktopClient(client, {"threadId": manager_id})
        self.assertEqual(duplicate.call("join_manager_project", request)["code"], "join_unavailable")
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(db.execute("SELECT COUNT(*) FROM teams WHERE team='joined-team'").fetchone()[0], 0)
            self.assertEqual(db.execute("SELECT COUNT(*) FROM manager_invitation_codes WHERE redeemed_team IS NOT NULL").fetchone()[0], 0)
        fresh = DesktopClient(client, {"threadId": str(uuid.uuid4())})
        self.assertTrue(fresh.call("join_manager_project", request)["ok"])
