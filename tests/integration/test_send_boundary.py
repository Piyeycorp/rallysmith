"""Synthetic host-gate simulation; does not exercise or override Codex review."""
from contextlib import ExitStack, closing
import json
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
import uuid

from test_shared_mailer import EXE, LocalMailbox


class HostGate:
    """A fixture transport gate, never a production approval mechanism."""
    def __init__(self, client):
        self.client = client

    def send(self, request, decision):
        if decision == 'deny':
            return {'origin': 'host', 'outcome': 'denied', 'dispatched': False}
        result = self.client.call('send_message', request)
        if decision == 'lose_result':
            return {'origin': 'host', 'outcome': 'unknown'}
        return result


@unittest.skipUnless(os.name == 'nt' and EXE.is_file(), 'requires Windows mailer build')
class SendBoundaryTests(unittest.TestCase):
    def test_denied_unknown_authorized_and_revoked_sends_remain_distinct(self):
        with ExitStack() as cleanup:
            base = Path(cleanup.enter_context(tempfile.TemporaryDirectory(prefix='rallysmith-boundary-')))
            config = {'project_name': 'Synthetic boundary fixture',
                      'participant_names': ['sender', 'recipient'],
                      'grants': [{'principal': 'sender', 'peer': 'recipient', 'action': 'send'},
                                 {'principal': 'recipient', 'peer': 'sender', 'action': 'read'}]}
            mailbox = LocalMailbox(base, config)
            sender = mailbox.client(mailbox.ids['sender'], host_env={'RALLYSMITH_MCP_LOG': '1'})
            cleanup.callback(sender.close)
            gate = HostGate(sender)

            def request():
                return {'project': mailbox.project, 'sender': mailbox.ids['sender'],
                        'recipient': mailbox.ids['recipient'], 'message_id': str(uuid.uuid4()),
                        'dedupe_key': str(uuid.uuid4()), 'data_class': 'synthetic',
                        'body': 'private-marker-for-disposable-fixture-only'}

            denied = request()
            before = sender.counter
            self.assertEqual(gate.send(denied, 'deny')['outcome'], 'denied')
            self.assertEqual(sender.counter, before, 'A host denial must not dispatch an MCP call')
            with closing(sqlite3.connect(mailbox.db)) as db:
                self.assertEqual(db.execute('SELECT COUNT(*) FROM messages').fetchone()[0], 0)

            stored = request()
            self.assertEqual(gate.send(stored, 'allow')['state'], 'stored')
            # Same text, different operation; deliberately discard the successful reply.
            unknown = request()
            self.assertEqual(gate.send(unknown, 'lose_result')['outcome'], 'unknown')
            ref = {k: unknown[k] for k in ('project', 'message_id', 'dedupe_key')}
            self.assertEqual(sender.call('get_send_status', ref)['state'], 'stored')
            self.assertEqual(sender.call('check_send_payload', unknown)['state'], 'matches_stored')
            missing = request()
            self.assertEqual(sender.call('get_send_status', {
                k: missing[k] for k in ('project', 'message_id', 'dedupe_key')
            })['code'], 'not_found_or_unauthorized')

            with closing(mailbox.client(mailbox.ids['recipient'])) as recipient:
                received = recipient.call('read_message', {'project': mailbox.project,
                                                          'message_id': stored['message_id']})
                self.assertFalse(received['receipt_recorded'])
                self.assertFalse(received['acknowledged'])

            other = LocalMailbox(base / 'other-account-fixture', config)
            cross = {**request(), 'project': other.project, 'recipient': other.ids['recipient']}
            self.assertEqual(sender.call('send_message', cross)['code'], 'unauthorized')
            with closing(sqlite3.connect(mailbox.db)) as db:
                db.execute("UPDATE grants SET revoked=1 WHERE action='send'")
                db.commit()
            self.assertEqual(sender.call('send_message', request())['code'], 'unauthorized')
            with closing(sqlite3.connect(mailbox.db)) as db:
                self.assertEqual(db.execute('SELECT COUNT(*) FROM messages').fetchone()[0], 2)
            with closing(sqlite3.connect(other.db)) as db:
                self.assertEqual(db.execute('SELECT COUNT(*) FROM messages').fetchone()[0], 0)
            with closing(mailbox.client(mailbox.ids['sender'], host_env={
                    'RALLYSMITH_MCP_LOG': '1'})) as reconnected:
                # A second connection reuses numeric RPC IDs but refers to the
                # same operation. It must not be confused with the first one.
                self.assertEqual(reconnected.call('get_send_status', ref)['code'],
                                 'not_found_or_unauthorized')

            log = (base / 'Rallysmith/mcp-diagnostics.jsonl').read_text()
            entries = [json.loads(line) for line in log.splitlines()]
            starts = [e for e in entries if e.get('event') == 'startup']
            self.assertEqual(len({e['connection_id'] for e in starts}), 2)
            sends = [e for e in entries if e.get('direction') == 'in' and
                     e.get('tool') == 'send_message']
            self.assertEqual(len(sends), 4, 'The denied fixture operation was never dispatched')
            self.assertNotEqual(sends[0]['operation_hash'], sends[1]['operation_hash'])
            status = [e for e in entries if e.get('direction') == 'in' and
                      e.get('tool') == 'get_send_status']
            self.assertEqual(status[0]['operation_hash'], sends[1]['operation_hash'])
            replies = [e for e in entries if e.get('direction') == 'out' and
                       e.get('tool') == 'send_message']
            self.assertEqual([e.get('result_state') for e in replies[:2]], ['stored', 'stored'])
            self.assertEqual([e.get('result_code') for e in replies[2:]],
                             ['unauthorized', 'unauthorized'])
            for private in (stored['body'], mailbox.project, mailbox.ids['sender'],
                            stored['message_id'], stored['dedupe_key'], denied['message_id']):
                self.assertNotIn(private, log)
