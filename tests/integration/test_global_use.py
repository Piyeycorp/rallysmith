"""Account-wide startup and project-content checks in disposable local storage."""
from contextlib import ExitStack, closing
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
import uuid

from test_shared_mailer import Client, EXE, LocalMailbox


@unittest.skipUnless(os.name == 'nt' and EXE.is_file(), 'requires Windows build')
class GlobalUseTests(unittest.TestCase):
    def test_project_content_defaults_preserve_bytes_retries_and_peer_boundaries(self):
        with ExitStack() as cleanup:
            root = Path(cleanup.enter_context(tempfile.TemporaryDirectory(prefix='rallysmith-project-content-')))
            mailbox = LocalMailbox(root, {'project_name': 'Product content',
                'participant_names': ['Author', 'Reviewer', 'Unrelated'], 'grants': [
                    {'principal': 'Author', 'peer': 'Reviewer', 'action': action}
                    for action in ('send', 'artifact_write')
                ] + [{'principal': 'Reviewer', 'peer': 'Author', 'action': action}
                     for action in ('read', 'receipt', 'ack', 'artifact_read')]})
            author = mailbox.client(mailbox.ids['Author'], host_env={'RALLYSMITH_MCP_LOG': '1'}); cleanup.callback(author.close)
            reviewer = mailbox.client(mailbox.ids['Reviewer']); cleanup.callback(reviewer.close)
            outsider = mailbox.client(mailbox.ids['Unrelated']); cleanup.callback(outsider.close)
            body = 'Project requirement: café → preserve UTF-8, quotes and line breaks.\nSecond line.\n'
            message = {'project': mailbox.project, 'sender': mailbox.ids['Author'],
                'recipient': mailbox.ids['Reviewer'], 'message_id': str(uuid.uuid4()),
                'dedupe_key': str(uuid.uuid4()), 'body': body}
            self.assertEqual(author.call('send_message', message)['state'], 'stored')
            self.assertEqual(author.call('send_message', message)['state'], 'existing')
            self.assertEqual(author.call('send_message', {**message, 'body': body + 'changed'})['code'], 'dedupe_conflict')
            for classification in ('project', 'synthetic'):
                sent = {**message, 'message_id': str(uuid.uuid4()), 'dedupe_key': str(uuid.uuid4()), 'data_class': classification}
                self.assertEqual(author.call('send_message', sent)['state'], 'stored')
            denied = author.call('send_message', {**message, 'recipient': mailbox.ids['Unrelated'],
                'message_id': str(uuid.uuid4()), 'dedupe_key': str(uuid.uuid4())})
            self.assertEqual(denied['code'], 'unauthorized')
            self.assertEqual(outsider.call('read_message', {'project': mailbox.project,
                'message_id': message['message_id']})['code'], 'not_found_or_unauthorized')
            payload = body.encode('utf8') + b'\x00'
            artifact = {'project': mailbox.project, 'artifact_id': str(uuid.uuid4()),
                'recipient': mailbox.ids['Reviewer'], 'candidate': 'project-content-v1',
                'artifact_type': 'requirements', 'content_hex': payload.hex()}
            self.assertEqual(author.call('put_artifact', artifact)['state'], 'stored')
            ref = {'project': mailbox.project, 'artifact_id': artifact['artifact_id']}
            self.assertEqual(bytes.fromhex(reviewer.call('get_artifact', ref)['content_hex']), payload)
            self.assertEqual(outsider.call('get_artifact', ref)['code'], 'not_found_or_unauthorized')
            self.assertEqual(author.call('send_message', {**message, 'data_class': 'public',
                'message_id': str(uuid.uuid4()), 'dedupe_key': str(uuid.uuid4())})['code'], 'invalid_request')
            with closing(sqlite3.connect(mailbox.db)) as db:
                self.assertEqual(db.execute('SELECT data_class,body FROM messages WHERE message_id=?',
                    [message['message_id']]).fetchone(), ('project', body))
                self.assertEqual(db.execute('SELECT COUNT(*) FROM messages').fetchone()[0], 3)
            diagnostics = (root / 'Rallysmith/mcp-diagnostics.jsonl').read_text(encoding='utf8')
            self.assertNotIn(body, diagnostics)
            self.assertNotIn('Project requirement:', diagnostics)
            self.assertNotIn(payload.hex(), diagnostics)

    def test_normal_claude_command_reviews_multiple_workspaces_without_rebinding_origin(self):
        with ExitStack() as cleanup:
            base = Path(cleanup.enter_context(tempfile.TemporaryDirectory(prefix='rallysmith-global-review-')))
            ui_folder = base / 'unrelated-ui-folder'; ui_folder.mkdir()
            card = Client(review_card=(ui_folder, base), client_name='claude-desktop')
            cleanup.callback(card.close)
            tools = card.request('tools/list', {})['tools']
            names = {tool['name'] for tool in tools}
            self.assertEqual(names, {'show_rallysmith_review', 'record_rallysmith_decision',
                                     'probe_rallysmith_review'})
            uri = next(t for t in tools if t['name'] == 'show_rallysmith_review')['_meta']['ui']['resourceUri']
            self.assertIn('text/html', card.request('resources/read', {'uri': uri})['contents'][0]['mimeType'])
            staged = []
            for index in range(2):
                workspace = base / f'project-{index}'; workspace.mkdir()
                session = str(uuid.uuid4())
                owner = Client(desktop_join=('claude-code', workspace, base, session),
                    client_name='claude-code', manual_review=True, mcp_apps=True)
                cleanup.callback(owner.close)
                project_tools = {tool['name'] for tool in owner.request('tools/list', {})['tools']}
                self.assertTrue({'create_manager_project', 'join_manager_project', 'onboard_team_member'} <= project_tools)
                self.assertTrue(project_tools.isdisjoint(names))
                proposal = {'project': f'Project {index}', 'setup': {'team_name': f'Team {index}',
                    'manager_name': f'Manager {index}', 'manager_provider': 'claude',
                    'rules': 'Share approved project content only with authorized peers.',
                    'members': [{'display_name': f'Analyst {index}', 'role': 'Business Analyst', 'provider': 'claude'}]}}
                pending = owner.call('create_manager_project', proposal)
                self.assertEqual(pending['code'], 'review_pending')
                view = card.request('tools/call', {'name': 'show_rallysmith_review',
                    'arguments': {'review_id': pending['review_id']}})['_meta']['rallysmithReview']
                self.assertIn(f'Project {index}', view['message'])
                self.assertNotIn('synthetic messages', view['message'])
                staged.append((owner, proposal, view, workspace, session))
            first, second = staged
            wrong_proof = card.request('tools/call', {'name': 'record_rallysmith_decision', 'arguments': {
                'review_id': second[2]['review_id'], 'proof': first[2]['proof'], 'decision': 'approve'}})
            self.assertTrue(wrong_proof['isError'])
            self.assertEqual(second[0].call('create_manager_project', second[1])['code'], 'review_pending')
            for index, (owner, proposal, view, workspace, session) in enumerate(staged):
                decision = card.request('tools/call', {'name': 'record_rallysmith_decision', 'arguments': {
                    'review_id': view['review_id'], 'proof': view['proof'], 'decision': 'approve'}})
                self.assertFalse(decision.get('isError', False))
                if index == 1:
                    changed = {**proposal, 'setup': {**proposal['setup'], 'team_name': proposal['setup']['team_name'] + ' changed'}}
                    self.assertEqual(owner.call('create_manager_project', changed)['code'], 'review_pending')
                    # A changed proposal invalidates the previous approval rather than consuming it.
                    pending = owner.call('create_manager_project', proposal)
                    self.assertEqual(pending['code'], 'review_pending')
                    fresh = card.request('tools/call', {'name': 'show_rallysmith_review',
                        'arguments': {'review_id': pending['review_id']}})['_meta']['rallysmithReview']
                    card.request('tools/call', {'name': 'record_rallysmith_decision', 'arguments': {
                        'review_id': fresh['review_id'], 'proof': fresh['proof'], 'decision': 'approve'}})
                else:
                    unrelated = Client(desktop_join=('claude', base / 'project-0', base, str(uuid.uuid4())),
                        client_name='claude-code', manual_review=True)
                    cleanup.callback(unrelated.close)
                    self.assertEqual(unrelated.call('create_manager_project', proposal)['code'], 'review_pending')
                    wait = {'review_id': view['review_id']}
                    self.assertEqual(second[0].call('wait_for_setup_review', wait)['code'], 'review_unavailable')
                    self.assertEqual(owner.call('wait_for_setup_review', wait)['state'], 'decision_recorded')
                created = owner.call('create_manager_project', proposal)
                self.assertTrue(created['ok'], created)
                owner.close()
                with closing(Client(desktop_join=('claude-code', workspace, base, session),
                                    client_name='claude-code')) as resumed:
                    self.assertEqual(resumed.call('get_my_identity', {})['identity']['project'], created['project'])
            with closing(sqlite3.connect(base / 'Rallysmith/rallysmith.sqlite')) as db:
                self.assertEqual(db.execute('SELECT COUNT(DISTINCT project) FROM participants').fetchone()[0], 2)

