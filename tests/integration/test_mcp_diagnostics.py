"""MCP diagnostic logging is opt-in and excludes request and response data."""
from contextlib import closing
from base64 import b64decode
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

from test_shared_mailer import Client, EXE


@unittest.skipUnless(os.name == 'nt' and EXE.is_file(), 'requires Windows pilot build')
class McpDiagnosticsTests(unittest.TestCase):
    def test_review_mailbox_argument_controls_the_diagnostic_root(self):
        initialize = {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {
            'protocolVersion': '2025-11-25', 'capabilities': {},
            'clientInfo': {'name': 'claude-desktop', 'version': '1'}}}
        initialized = {'jsonrpc': '2.0', 'method': 'notifications/initialized'}
        requests = ''.join(json.dumps(message) + '\n' for message in (initialize, initialized))
        for setting in (None, '', '${user_config.mailbox_folder}', 'explicit'):
            with self.subTest(setting=setting), tempfile.TemporaryDirectory() as temp:
                base = Path(temp)
                default = base / 'profile' / 'Rallysmith'
                default.parent.mkdir()
                mailbox = base / 'test mailbox ñ=$&'
                args = [str(EXE), 'claude-review']
                if setting is not None:
                    args.extend(('--mailbox-dir', str(mailbox) if setting == 'explicit' else setting))
                env = dict(os.environ, LOCALAPPDATA=str(default.parent), RALLYSMITH_MCP_LOG='1')
                env.pop('RALLYSMITH_DATA_DIR', None)
                if setting == 'explicit':
                    env['RALLYSMITH_DATA_DIR'] = str(default)
                process = subprocess.run(args, env=env, cwd=base, input=requests, text=True,
                                         capture_output=True, timeout=15)
                self.assertEqual(process.returncode, 0, process.stderr)
                self.assertEqual(json.loads(process.stdout.splitlines()[0])['id'], 1)
                selected = mailbox if setting == 'explicit' else default
                entries = (selected / 'mcp-diagnostics.jsonl').read_text(encoding='utf-8').splitlines()
                self.assertEqual(json.loads(entries[0])['event'], 'startup')
                if setting == 'explicit':
                    self.assertFalse(default.exists())

    def test_relative_review_mailbox_fails_without_using_default(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            env = dict(os.environ, LOCALAPPDATA=str(base), RALLYSMITH_MCP_LOG='1',
                       RALLYSMITH_DATA_DIR=str(base / 'environment-mailbox'))
            process = subprocess.run([str(EXE), 'claude-review', '--mailbox-dir', 'relative'],
                                     cwd=base, env=env, input='', text=True,
                                     capture_output=True, timeout=15)
            self.assertNotEqual(process.returncode, 0)
            self.assertIn('data directory must be absolute', process.stderr)
            self.assertFalse((base / 'environment-mailbox').exists())

    def test_desktop_discovery_includes_bundled_icon_without_network(self):
        for provider in ('codex', 'claude'):
            with self.subTest(provider=provider), tempfile.TemporaryDirectory() as temp:
                base = Path(temp)
                with closing(Client(desktop_join=(provider, base, base, 'local_test'),
                                    client_name='codex-mcp-client' if provider == 'codex' else 'claude-code',
                                    inline=True)) as client:
                    result = client.request('initialize', {
                        'protocolVersion': '2025-11-25', 'capabilities': {},
                        'clientInfo': {'name': 'icon-fixture', 'version': '1'}})
                    info = result['serverInfo']
                    self.assertEqual(info['title'], 'Rallysmith')
                    icon = info['icons'][0]
                    self.assertEqual(icon['mimeType'], 'image/png')
                    self.assertEqual(icon['sizes'], ['512x512'])
                    self.assertTrue(icon['src'].startswith('data:image/png;base64,'))
                    expected = Path('assets/brand/rallysmith-icon.png').read_bytes()
                    self.assertEqual(b64decode(icon['src'].split(',', 1)[1], validate=True), expected)

    def test_opt_in_records_mcp_traffic_without_payloads(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            with closing(Client(desktop_join=('claude', base, base, 'local_test'),
                                client_name='claude-code',
                                host_env={'RALLYSMITH_MCP_LOG': '1'})) as client:
                client.request('tools/list', {})
                client.request('tools/call', {'name': 'get_manager_setup_guidance',
                                             'arguments': {'private_marker': 'secret-example'}})
            logfile = base / 'Rallysmith' / 'mcp-diagnostics.jsonl'
            entries = [json.loads(line) for line in logfile.read_text().splitlines()]
            self.assertTrue(any(e.get('method') == 'initialize' for e in entries))
            self.assertTrue(any(e.get('method') == 'tools/list' for e in entries))
            self.assertTrue(any(e.get('method') == 'tools/call' and
                                e.get('tool') == 'get_manager_setup_guidance' for e in entries))
            self.assertTrue(any(e.get('direction') == 'out' and e.get('kind') == 'response' for e in entries))
            startup = next(e for e in entries if e.get('event') == 'startup')
            self.assertRegex(startup['executable_sha256'], r'^[0-9a-f]{64}$')
            self.assertTrue(all(e.get('connection_id') == startup['connection_id'] for e in entries))
            self.assertTrue(any(e.get('event') == 'stdin_eof' for e in entries))
            self.assertNotIn('secret-example', logfile.read_text())
            self.assertNotIn('private_marker', logfile.read_text())

    def test_logging_is_disabled_by_default(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp)
            with closing(Client(desktop_join=('claude', base, base, 'local_test'),
                                client_name='claude-code', host_env={'RALLYSMITH_MCP_LOG': '0'})) as client:
                client.request('tools/list', {})
            self.assertFalse((base / 'Rallysmith' / 'mcp-diagnostics.jsonl').exists())
