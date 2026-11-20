"""Project-wide rules through the real MCP server and simulated Desktop hosts."""
from contextlib import closing
import json
import os
import sqlite3
import unittest
import uuid

import test_desktop_binding as desktop
import test_runtime_view as runtime
from test_shared_mailer import Client, EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows build")
class ProjectRulesTests(unittest.TestCase):
    setUp = runtime.RuntimeViewTests.setUp
    cli = runtime.RuntimeViewTests.cli

    def connection(self, provider, host=None, manual_review=False):
        host = host or str(uuid.uuid4())
        raw = Client(desktop_join=(provider, self.base, self.base, host if provider == "claude" else None),
                     client_name="claude-code" if provider == "claude" else "codex-mcp-client",
                     elicitation="accept", manual_review=manual_review)
        self.addCleanup(raw.close)
        return raw, desktop.DesktopClient(raw, {"threadId": host} if provider == "codex" else None), host

    def project_pair(self, provider):
        raw, owner, host = self.connection(provider)
        created = owner.call("create_manager_project", {"project": "Rules project", "setup": {
            "team_name": "Founding team", "manager_name": "Founding manager", "manager_provider": provider,
            "rules": "Initial project policy.", "members": [
                {"provider": provider, "role": "reviewer", "display_name": "Founding reviewer"}]}})
        self.assertTrue(created["ok"], created)
        code = owner.call("issue_manager_invitation", {"project": created["project"],
            "team": created["team"], "request_id": 'a129b5d7-1e9a-4fe7-afc2-32e5f02bc21f'})["code"]
        other_raw, other, _ = self.connection(provider)
        joined = other.call("join_manager_project", {"code": code, "setup": {
            "team_name": "Invited team", "manager_name": "Invited manager", "manager_provider": provider,
            "rules": "A joining manager cannot replace project policy.", "members": [
                {"provider": provider, "role": "reviewer", "display_name": "Invited reviewer"}]}})
        self.assertTrue(joined["ok"], joined)
        return raw, owner, host, created, other_raw, other, joined

    def fetched(self, client, created):
        result = client.call("get_team_rules", {"project": created["project"], "team": created["team"], "include_content": True})
        self.assertTrue(result["ok"], result)
        return result

    def test_only_project_creator_can_update_shared_rules(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                raw, owner, _, created, other_raw, other, joined = self.project_pair(provider)
                own = self.fetched(owner, created)
                invited = self.fetched(other, joined)
                self.assertEqual(invited["rules"]["content"], "Initial project policy.")
                self.assertEqual(invited["rules"]["content_sha256"], own["rules"]["content_sha256"])
                self.assertTrue(owner.call("get_my_identity", {})["identity"]["is_project_owner"])
                identity = other.call("get_my_identity", {})["identity"]
                self.assertFalse(identity["is_project_owner"])
                self.assertEqual(identity["project_owner_participant_id"], created["manager"])
                ref = {"project": created["project"], "request_id": '3ad6ba3b-c253-4c03-8cbc-adb62eb2a29e',
                       "expected_revision": 1, "content": "Owner requests go to managers. Members coordinate through their manager."}
                before = len(other_raw.elicitation_requests)
                self.assertEqual(other.call("update_project_rules", ref)["code"], "project_owner_required")
                self.assertEqual(len(other_raw.elicitation_requests), before)
                # An added team grant cannot grant project ownership.
                with closing(sqlite3.connect(self.db)) as db, db:
                    db.execute("INSERT INTO team_grants VALUES(?,?,?,'publish')", (joined["project"], joined["team"], joined["manager"]))
                denied = other.call("publish_team_rules", {"project": joined["project"], "team": joined["team"],
                    "request_id": '0bc51250-0b1f-4b86-b7f6-baa2408227e7', "approval_id": '7158282b-da77-43f3-b0a8-f53d04f3c2e8', "expected_revision": 1, "content": 'bypass'})
                self.assertEqual(denied["code"], "project_owner_required")
                adopted = other.call("ack_team_rules", {"project": joined["project"], "team": joined["team"],
                    "revision": 1, "content_sha256": invited["rules"]["content_sha256"], "fetch_id": invited["fetch"]["fetch_id"]})
                self.assertTrue(adopted["ok"], adopted)
                published = owner.call("update_project_rules", ref)
                self.assertTrue(published["ok"], published)
                self.assertEqual(published["rules"]["revision"], 2)
                self.assertEqual(published["affected_teams"], 2)
                self.assertIn("Applies to all 2 teams", raw.review_text())
                self.assertIn(ref["content"], raw.review_text())
                self.assertEqual(self.fetched(other, joined)["rules"]["content"], ref["content"])
                readiness = other.call("get_team_readiness", {"project": joined["project"], "team": joined["team"]})["readiness"]
                self.assertEqual(readiness["active_revision"], 2)
                self.assertFalse(readiness["rules_ready"])
                self.assertTrue(all(m["state"] == "awaiting_rules" for m in readiness["members"]))
                prompts = len(raw.elicitation_requests)
                replay = owner.call("update_project_rules", ref)
                self.assertEqual(replay["state"], "existing")
                self.assertEqual(len(raw.elicitation_requests), prompts)
                self.assertEqual(owner.call("update_project_rules", {**ref, "content": "Conflicting payload"})["code"], "rules_request_conflict")
                self.assertEqual(owner.call("update_project_rules", {**ref, "request_id": '51559acf-77c7-450f-bc78-9fb7a914020b'})["code"], "revision_conflict")
                code = owner.call("issue_manager_invitation", {"project": created["project"],
                    "team": created["team"], "request_id": '24e1262a-7415-4ed6-8b45-7dd893c64e0d'})["code"]
                _, late, _ = self.connection(provider)
                late_team = late.call("join_manager_project", {"code": code, "setup": {
                    "team_name": "Later team", "manager_provider": provider, "manager_name": "Later manager",
                    "rules": "Obsolete invitation defaults", "members": [
                        {"provider": provider, "role": "reviewer", "display_name": "Later reviewer"}]}})
                self.assertTrue(late_team["ok"], late_team)
                late_rules = self.fetched(late, late_team)["rules"]
                self.assertEqual(late_rules["revision"], 2)
                self.assertEqual(late_rules["content"], ref["content"])
                self.assertIn(f"{provider}_desktop_launch", late_team["member_chats"])

    def test_decline_and_requested_changes_leave_current_rules_intact(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                raw, owner, _, created, _, _, _ = self.project_pair(provider)
                request = {"project": created["project"], "request_id": '9d1f4709-aab7-47b8-bec5-8455d7db7ca0', "expected_revision": 1, "content": "Proposed policy."}
                raw.elicitation = "cancel"
                cancelled = owner.call("update_project_rules", request)
                self.assertEqual(cancelled["code"], "owner_approval_required" if provider == "codex" else "review_pending")
                if provider == "codex":
                    raw.elicitation = [{"action": "decline"},
                                       {"action": "accept", "content": {"changes": "Keep communication through managers."}}]
                else:
                    raw.elicitation = "decline"
                    declined = owner.call("update_project_rules", request)
                    self.assertEqual(declined["code"], "review_pending")
                    self.assertEqual(declined["review_id"], cancelled["review_id"])
                    card = Client(review_card=(self.base, self.base))
                    self.addCleanup(card.close)
                    view = card.request("tools/call", {"name": "show_rallysmith_review",
                        "arguments": {"review_id": declined["review_id"]}})["_meta"]["rallysmithReview"]
                    decision = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
                        "review_id": view["review_id"], "proof": view["proof"], "decision": "request_changes",
                        "changes": "Keep communication through managers."}})
                    self.assertFalse(decision.get("isError"), decision)
                changes = owner.call("update_project_rules", request)
                self.assertEqual(changes["code"], "changes_requested")
                self.assertEqual(changes["changes"], "Keep communication through managers.")
                self.assertEqual(self.fetched(owner, created)["rules"]["revision"], 1)
                prompts = len(raw.elicitation_requests)
                for content in ("", '5b877886-1d69-47c4-a2d0-430d23b1f6b8' * 16385):
                    invalid = owner.call("update_project_rules", {**request, "content": content})
                    self.assertEqual(invalid["code"], "invalid_request")
                self.assertEqual(len(raw.elicitation_requests), prompts)

    def test_claude_card_cannot_approve_a_changed_proposal_or_roster(self):
        _, _, host, created, _, _, _ = self.project_pair("claude")
        _, owner, _ = self.connection("claude", host=host, manual_review=True)
        card = Client(review_card=(self.base, self.base))
        self.addCleanup(card.close)
        request = {"project": created["project"], "request_id": '3b6c60f2-842e-4ee8-a71c-69ef484a7401', "expected_revision": 1, "content": "Policy A."}
        def approve(review_id):
            rendered = card.request("tools/call", {"name": "show_rallysmith_review", "arguments": {"review_id": review_id}})
            view = rendered["_meta"]["rallysmithReview"]
            result = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
                "review_id": review_id, "proof": view["proof"], "decision": "approve"}})
            self.assertFalse(result.get("isError"), result)
        first = owner.call("update_project_rules", request)
        self.assertEqual(first["code"], "review_pending")
        changed = {**request, "content": "Policy B."}
        approve(first["review_id"])
        second = owner.call("update_project_rules", changed)
        self.assertEqual(second["code"], "review_pending")
        self.assertNotEqual(first["review_id"], second["review_id"])
        self.assertEqual(self.fetched(owner, created)["rules"]["revision"], 1)
        approve(second["review_id"])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE teams SET roster_revision=roster_revision+1 WHERE project=?", (created["project"],))
        refreshed = owner.call("update_project_rules", changed)
        self.assertEqual(refreshed["code"], "review_pending")
        approve(refreshed["review_id"])
        completed = owner.call("update_project_rules", changed)
        self.assertTrue(completed["ok"], completed)
        self.assertEqual(self.fetched(owner, created)["rules"]["content"], "Policy B.")
        revoked_request = {**request, "request_id": '441e3ef1-f3bc-40f6-81cd-1731659afa75', "expected_revision": 2, "content": "Policy C."}
        pending = owner.call("update_project_rules", revoked_request)
        approve(pending["review_id"])
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("DELETE FROM team_grants WHERE project=? AND participant=? AND action='publish'", (created["project"], created["manager"]))
        self.assertEqual(owner.call("update_project_rules", revoked_request)["code"], "project_owner_required")
        self.assertEqual(self.fetched(owner, created)["rules"]["revision"], 2)

    def test_project_authority_and_rules_survive_scoped_restore(self):
        _, owner, _, created, _, _, joined = self.project_pair("codex")
        changed = owner.call("update_project_rules", {"project": created["project"], "request_id": 'b5bf3a57-faff-4753-86fe-ea13c2357dae', "expected_revision": 1, "content": "Shared recovered project policy."})
        self.assertTrue(changed["ok"], changed)
        saved = self.cli("backup-local", created["project"], "project-policy")
        self.assertEqual(saved.returncode, 0, saved.stderr)
        target = self.base / "recovered"
        target.mkdir()
        restored = self.cli("restore-local", created["project"], "project-policy", str(target), created["manager"], joined["manager"])
        self.assertEqual(restored.returncode, 0, restored.stderr)
        with closing(Client(local_account=(created["project"], joined["manager"], target))) as invited:
            rules = self.fetched(invited, joined)["rules"]
            self.assertEqual(rules["content"], "Shared recovered project policy.")
            self.assertEqual(rules["project_owner_participant_id"], created["manager"])
            self.assertEqual(rules["revision"], 2)

    def test_restarted_desktop_connection_preserves_the_founding_manager(self):
        _, _, host, created, _, _, joined = self.project_pair("codex")
        _, owner, _ = self.connection("codex", host=host)
        identity = owner.call("get_my_identity", {})["identity"]
        self.assertTrue(identity["is_project_owner"])
        self.assertEqual(identity["project_owner_participant_id"], created["manager"])
        self.assertNotEqual(identity["project_owner_participant_id"], joined["manager"])

    def test_claude_review_allows_six_minutes_and_rejects_expired_decision(self):
        _, _, host, created, _, _, _ = self.project_pair("claude")
        _, owner, _ = self.connection("claude", host=host, manual_review=True)
        card = Client(review_card=(self.base, self.base))
        self.addCleanup(card.close)
        request = {"project": created["project"], "request_id": str(uuid.uuid4()),
                   "expected_revision": 1, "content": "Policy read without a short deadline."}
        pending = owner.call("update_project_rules", request)
        view = card.request("tools/call", {"name": "show_rallysmith_review",
            "arguments": {"review_id": pending["review_id"]}})["_meta"]["rallysmithReview"]
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE reviews SET expires=expires-360 WHERE id=?", (view["review_id"],))
        decision = {"name": "record_rallysmith_decision", "arguments": {
            "review_id": view["review_id"], "proof": view["proof"], "decision": "approve"}}
        approved = card.request("tools/call", decision)
        self.assertFalse(approved.get("isError"), approved)
        self.assertTrue(owner.call("update_project_rules", request)["ok"])
        pending = owner.call("update_project_rules", {**request, "request_id": str(uuid.uuid4()),
            "expected_revision": 2, "content": "Expired decision must not publish."})
        view = card.request("tools/call", {"name": "show_rallysmith_review",
            "arguments": {"review_id": pending["review_id"]}})["_meta"]["rallysmithReview"]
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute("UPDATE reviews SET expires=unixepoch() WHERE id=?", (view["review_id"],))
        denied = card.request("tools/call", {**decision, "arguments": {
            **decision["arguments"], "review_id": view["review_id"], "proof": view["proof"]}})
        self.assertTrue(denied["isError"])
        self.assertEqual(self.fetched(owner, created)["rules"]["revision"], 2)

    def test_host_review_failure_is_explicit_and_does_not_publish(self):
        for provider in ("codex", "claude"):
            with self.subTest(provider=provider):
                raw, owner, _, created, _, _, _ = self.project_pair(provider)
                raw.elicitation = None
                result = owner.call("update_project_rules", {"project": created["project"],
                    "request_id": str(uuid.uuid4()), "expected_revision": 1, "content": "Must not publish."})
                if provider == "codex":
                    self.assertEqual(result["code"], "review_unavailable")
                    self.assertEqual(result["reason"], "host_request_failed")
                else:
                    self.assertEqual(result["code"], "review_pending")
                    self.assertEqual(result["review_tool"], "mcp__rallysmith-review__show_rallysmith_review")
                    self.assertEqual(result["review_route"], {
                        "connector": "Rallysmith Review", "tool": "show_rallysmith_review",
                        "mcpb_manifest_name": "rallysmith-review",
                        "direct_registration_key": "rallysmith-review",
                        "probe_tool": "probe_rallysmith_review",
                        "verify_tool": "verify_rallysmith_review",
                    })
                    self.assertIn("exactly one connected local Rallysmith Review source", result["next_step"])
                    self.assertIn("Require state verified before calling the opener", result["next_step"])
                    self.assertIn("leave the review pending and stop", result["next_step"])
                    self.assertNotIn("inputRequests", result)
                self.assertEqual(self.fetched(owner, created)["rules"]["revision"], 1)

    def test_inline_rules_approval_is_bound_to_exact_content(self):
        _, _, host, created, _, _, _ = self.project_pair("codex")
        raw = Client(desktop_join=("codex", self.base, self.base, None),
                     client_name="codex-mcp-client", elicitation="decline", inline=True)
        self.addCleanup(raw.close)
        arguments = {"project": created["project"], "request_id": '1f24019c-b9ce-49ea-97db-5e5661778843', "expected_revision": 1,
                     "content": "Project policy approved through the inline owner review.\n" + "\n".join(f"Rule {i}: preserve the approved scope and report exact evidence." for i in range(180))}
        call = {"name": "update_project_rules", "arguments": arguments, "_meta": {"threadId": host}}
        pending = raw.request("tools/call", call)
        self.assertEqual(pending["resultType"], "input_required")
        form = pending["inputRequests"]["owner_review"]["params"]
        self.assertEqual(set(form["requestedSchema"]["properties"]), {"1_rules"})
        self.assertLess(len(form["message"]), 500)
        proposal = form["requestedSchema"]["properties"]["1_rules"]["default"]
        self.assertTrue(form["message"].startswith("Update the project rules?\n\nProject: Rules project"))
        for detail in ("Applies to all 2 teams", "Current revision: 1", "Proposed revision: 2"):
            self.assertIn(detail, form["message"])
            self.assertNotIn(detail, proposal)
        self.assertEqual(form["message"].count("Update the project rules?"), 1)
        self.assertNotIn("Update the project rules?", proposal)
        self.assertNotIn("Proposed project rules:", proposal)
        self.assertIn(arguments["content"], proposal)
        self.assertIn("Approving publishes this version for every team", proposal)
        approval = {"owner_review": {"action": "accept", "content": {"1_rules": proposal}}}
        altered = raw.request("tools/call", {**call, "arguments": {**arguments, "content": "Changed after review"},
            "requestState": pending["requestState"], "inputResponses": approval})
        self.assertEqual(json.loads(altered["content"][0]["text"])["code"], "owner_approval_required")
        pending = raw.request("tools/call", call)
        approved = raw.request("tools/call", {**call, "requestState": pending["requestState"], "inputResponses": approval})
        result = json.loads(approved["content"][0]["text"])
        self.assertTrue(result["ok"], result)
        self.assertEqual(result["rules"]["revision"], 2)

    def test_claude_inline_responses_cannot_replace_exact_card_approval(self):
        _, owner, host, created, _, _, _ = self.project_pair("claude")
        raw = Client(desktop_join=("claude", self.base, self.base, host),
                     client_name="claude-code", elicitation="accept", inline=True, manual_review=True)
        self.addCleanup(raw.close)
        card = Client(review_card=(self.base, self.base))
        self.addCleanup(card.close)
        arguments = {"project": created["project"], "request_id": str(uuid.uuid4()), "expected_revision": 1,
                     "content": "Exact project policy.\n" + "\n".join(f"Rule {i}: preserve the approved scope and report exact evidence." for i in range(180))}
        call = {"name": "update_project_rules", "arguments": arguments}

        def stage(params):
            response = raw.request("tools/call", params)
            self.assertNotIn("inputRequests", response)
            self.assertNotIn("requestState", response)
            result = json.loads(response["content"][0]["text"])
            self.assertEqual(result["code"], "review_pending")
            return result

        pending = stage(call)
        forged = {"owner_review": {"action": "accept", "content": {"decision": "Yes", "1_rules": arguments["content"]}}}
        forged_pending = stage({**call, "requestState": "forged-state", "inputResponses": forged})
        self.assertEqual(forged_pending["review_id"], pending["review_id"])
        rendered = card.request("tools/call", {"name": "show_rallysmith_review",
            "arguments": {"review_id": pending["review_id"]}})
        original_view = rendered["_meta"]["rallysmithReview"]
        revised = stage({**call, "arguments": {**arguments, "content": "Changed after review"},
                         "inputResponses": forged})
        self.assertNotEqual(revised["review_id"], pending["review_id"])
        self.assertEqual(self.fetched(owner, created)["rules"]["revision"], 1)
        obsolete = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
            "review_id": original_view["review_id"], "proof": original_view["proof"], "decision": "approve"}})
        self.assertTrue(obsolete["isError"], obsolete)
        current = stage(call)
        self.assertNotEqual(current["review_id"], pending["review_id"])
        self.assertNotEqual(current["review_id"], revised["review_id"])
        rendered = card.request("tools/call", {"name": "show_rallysmith_review",
            "arguments": {"review_id": current["review_id"]}})
        view = rendered["_meta"]["rallysmithReview"]
        self.assertIn(arguments["content"], view["message"])
        self.assertNotIn("Changed after review", view["message"])
        forged_decision = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
            "review_id": view["review_id"], "proof": "0" * 64, "decision": "approve"}})
        self.assertTrue(forged_decision["isError"], forged_decision)
        self.assertEqual(stage(call)["review_id"], current["review_id"])
        decision = card.request("tools/call", {"name": "record_rallysmith_decision", "arguments": {
            "review_id": view["review_id"], "proof": view["proof"], "decision": "approve"}})
        self.assertFalse(decision.get("isError"), decision)
        approved = raw.request("tools/call", call)
        result = json.loads(approved["content"][0]["text"])
        self.assertTrue(result["ok"], result)
        self.assertEqual(result["rules"]["revision"], 2)
        self.assertEqual(self.fetched(owner, created)["rules"]["content"], arguments["content"])
        self.assertEqual(raw.elicitation_requests, [])
