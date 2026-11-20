"""MCP discovery and validation for optional message envelopes."""
from contextlib import ExitStack, closing
import os
from pathlib import Path
import sqlite3
import tempfile
import unittest
import uuid

from jsonschema import Draft202012Validator
from test_shared_mailer import EXE, LocalMailbox


@unittest.skipUnless(os.name == 'nt' and EXE.is_file(), 'requires Windows mailer build')
class MessageMetadataTests(unittest.TestCase):
    def test_metadata_schema_and_field_errors_preserve_unchanged_retry_ids(self):
        with ExitStack() as cleanup:
            temp = cleanup.enter_context(tempfile.TemporaryDirectory(prefix='rallysmith-metadata-'))
            mailbox = LocalMailbox(Path(temp), {
                'project_name': 'Metadata fixture', 'participant_names': ['sender', 'recipient'],
                'grants': [{'principal': 'sender', 'peer': 'recipient', 'action': 'send'}],
            })
            client = mailbox.client(mailbox.ids['sender'])
            cleanup.callback(client.close)
            request = {
                'project': mailbox.project, 'sender': mailbox.ids['sender'],
                'recipient': mailbox.ids['recipient'], 'message_id': str(uuid.uuid4()),
                'dedupe_key': str(uuid.uuid4()), 'data_class': 'synthetic', 'body': 'Metadata test',
            }
            tool = next(t for t in client.request('tools/list', {})['tools'] if t['name'] == 'send_message')
            self.assertNotIn('allOf', tool['inputSchema'])
            self.assertEqual(tool['inputSchema']['type'], 'object')
            self.assertEqual(tool['annotations']['readOnlyHint'], False)
            self.assertEqual(tool['annotations']['openWorldHint'], False)
            self.assertIn('local', tool['description'].lower())
            self.assertIn('Auto-review', tool['description'])
            validator = Draft202012Validator(tool['inputSchema'])
            correlation = str(uuid.uuid4())
            complete = {**request, 'kind': 'coordination', 'preview': 'Summary', 'correlation_id': correlation}
            invalid = [
                ({'kind': 'coordination'}, 'preview'),
                ({'preview': 'Summary'}, 'kind'),
                ({'kind': 'coordination', 'preview': 'Summary'}, 'correlation_id'),
                ({'kind': 'other', 'preview': 'Summary', 'correlation_id': correlation}, 'kind'),
                ({'kind': 'coordination', 'preview': 'é' * 257, 'correlation_id': correlation}, 'preview'),
                ({'kind': 'coordination', 'preview': 'Summary', 'correlation_id': correlation, 'body': ''}, 'body'),
            ]
            self.assertEqual(list(validator.iter_errors(request)), [])
            self.assertEqual(list(validator.iter_errors({**request, 'kind': None, 'preview': None})), [])
            for fields, field in invalid:
                with self.subTest(field=field, fields=tuple(fields)):
                    bad = {**request, **fields}
                    # Hosts need a flat argument object. Cross-field dependencies
                    # remain authoritative runtime checks, described on each field.
                    if fields.get('kind') == 'other' or len(fields.get('preview', '')) > 256:
                        self.assertTrue(list(validator.iter_errors(bad)))
                    result = client.call('send_message', bad)
                    self.assertEqual(result['code'], 'invalid_request')
                    self.assertEqual(result.get('field'), field)
                    self.assertTrue(result.get('message'))
            with closing(sqlite3.connect(mailbox.db)) as db:
                self.assertEqual(db.execute('SELECT COUNT(*) FROM messages').fetchone()[0], 0)
            self.assertEqual(list(validator.iter_errors(complete)), [])
            self.assertEqual(client.call('send_message', complete)['state'], 'stored')
            self.assertEqual(client.call('send_message', complete)['state'], 'existing')
            for kind in ('delegation', 'handoff', 'review'):
                valid = {**complete, 'message_id': str(uuid.uuid4()), 'dedupe_key': str(uuid.uuid4()),
                         'kind': kind, 'preview': 'é' * 256}
                self.assertEqual(list(validator.iter_errors(valid)), [])
                self.assertEqual(client.call('send_message', valid)['state'], 'stored')
