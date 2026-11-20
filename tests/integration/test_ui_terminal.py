"""Native Windows console regressions; all child consoles are hidden and disposable."""
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

from test_shared_mailer import EXE


@unittest.skipUnless(os.name == "nt" and EXE.is_file(), "requires Windows pilot build")
class UiTerminalTests(unittest.TestCase):
    def probe(self, action):
        startup = subprocess.STARTUPINFO()
        startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        startup.wShowWindow = 0
        result = subprocess.run(
            [sys.executable, "-X", "utf8", str(Path(__file__).with_name("native_ui_console.py")), str(EXE), action],
            startupinfo=startup, creationflags=subprocess.CREATE_NEW_CONSOLE,
            capture_output=True, text=True, encoding="utf-8", timeout=25,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        evidence = json.loads(result.stdout)
        self.assertTrue(evidence["modes_restored"])
        self.assertFalse(evidence["batch_prompt"])
        return evidence

    def test_lowercase_q_restores_screen_cursor_modes_and_releases_port(self):
        evidence = self.probe("q")
        self.assertTrue(evidence["primary_preserved"])
        self.assertTrue(evidence["port_released"])
        self.assertEqual(evidence["exit_code"], 0)

    def test_uppercase_q_exits_cmd_without_batch_prompt_even_with_no_color(self):
        evidence = self.probe("Q")
        self.assertTrue(evidence["primary_preserved"])
        self.assertTrue(evidence["port_released"])
        self.assertEqual(evidence["exit_code"], 0)

    def test_q_quits_and_restores_terminal_during_an_incomplete_request(self):
        evidence = self.probe("slow-q")
        self.assertTrue(evidence["primary_preserved"])
        self.assertTrue(evidence["port_released"])
        self.assertEqual(evidence["exit_code"], 0)

    def test_browser_stop_restores_the_interactive_terminal(self):
        evidence = self.probe("browser")
        self.assertTrue(evidence["primary_preserved"])
        self.assertTrue(evidence["port_released"])
        self.assertEqual(evidence["exit_code"], 0)

    def test_console_interrupt_uses_the_same_screen_restoration(self):
        evidence = self.probe("break")
        self.assertTrue(evidence["primary_preserved"])
        self.assertTrue(evidence["port_released"])
        self.assertEqual(evidence["exit_code"], 0)

    def test_occupied_port_does_not_clear_the_terminal_or_change_console_modes(self):
        evidence = self.probe("occupied")
        self.assertTrue(evidence["sentinel_preserved"])
        self.assertNotEqual(evidence["exit_code"], 0)

    def test_installation_commands_print_readable_reports_in_the_terminal(self):
        self.probe("reports")

    def test_explicit_json_uses_the_machine_format_in_the_terminal(self):
        self.probe("presets-json")
