"""Helper for test_ui_terminal.py; runs inside its own hidden native console."""
import ctypes as ct
from ctypes import wintypes as w
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile
import time
from urllib.parse import urlsplit


class Coord(ct.Structure):
    _fields_ = [("X", w.SHORT), ("Y", w.SHORT)]


class Rect(ct.Structure):
    _fields_ = [("left", w.SHORT), ("top", w.SHORT), ("right", w.SHORT), ("bottom", w.SHORT)]


class Info(ct.Structure):
    _fields_ = [("size", Coord), ("cursor", Coord), ("attributes", w.WORD), ("window", Rect), ("maximum", Coord)]


class Key(ct.Structure):
    _fields_ = [("down", w.BOOL), ("repeat", w.WORD), ("virtual", w.WORD), ("scan", w.WORD), ("char", w.WCHAR), ("modifiers", w.DWORD)]


class Event(ct.Union):
    _fields_ = [("key", Key), ("padding", w.DWORD * 4)]


class Record(ct.Structure):
    _fields_ = [("kind", w.WORD), ("event", Event)]


def run(executable, action):
    kernel = ct.WinDLL("kernel32", use_last_error=True)
    declarations = {
        "CreateFileW": ([w.LPCWSTR, w.DWORD, w.DWORD, w.LPVOID, w.DWORD, w.DWORD, w.HANDLE], w.HANDLE),
        "CloseHandle": ([w.HANDLE], w.BOOL),
        "SetStdHandle": ([w.DWORD, w.HANDLE], w.BOOL),
        "SetHandleInformation": ([w.HANDLE, w.DWORD, w.DWORD], w.BOOL),
        "GetConsoleMode": ([w.HANDLE, ct.POINTER(w.DWORD)], w.BOOL),
        "GetConsoleScreenBufferInfo": ([w.HANDLE, ct.POINTER(Info)], w.BOOL),
        "WriteConsoleW": ([w.HANDLE, w.LPCWSTR, w.DWORD, ct.POINTER(w.DWORD), w.LPVOID], w.BOOL),
        "ReadConsoleOutputCharacterW": ([w.HANDLE, w.LPWSTR, w.DWORD, Coord, ct.POINTER(w.DWORD)], w.BOOL),
        "ReadConsoleOutputAttribute": ([w.HANDLE, ct.POINTER(w.WORD), w.DWORD, Coord, ct.POINTER(w.DWORD)], w.BOOL),
        "WriteConsoleInputW": ([w.HANDLE, ct.POINTER(Record), w.DWORD, ct.POINTER(w.DWORD)], w.BOOL),
        "GenerateConsoleCtrlEvent": ([w.DWORD, w.DWORD], w.BOOL),
    }
    for name, (args, result) in declarations.items():
        function = getattr(kernel, name)
        function.argtypes, function.restype = args, result

    handles = []

    def console(name):
        handle = kernel.CreateFileW(name, 0xC0000000, 3, None, 3, 0, None)
        assert handle and handle != ct.c_void_p(-1).value, ct.get_last_error()
        handles.append(handle)
        return handle

    primary, keyboard = console("CONOUT$"), console("CONIN$")
    assert kernel.SetStdHandle(0xFFFFFFF5, primary)
    assert kernel.SetStdHandle(0xFFFFFFF4, primary)
    assert kernel.SetStdHandle(0xFFFFFFF6, keyboard)

    def mode(handle):
        value = w.DWORD()
        assert kernel.GetConsoleMode(handle, ct.byref(value))
        return value.value

    def screen(handle):
        info = Info()
        assert kernel.GetConsoleScreenBufferInfo(handle, ct.byref(info))
        size = info.size.X * min(info.size.Y, 25)
        text = ct.create_unicode_buffer(size + 1)
        attributes = (w.WORD * size)()
        count = w.DWORD()
        assert kernel.ReadConsoleOutputCharacterW(handle, text, size, Coord(0, 0), ct.byref(count))
        assert kernel.ReadConsoleOutputAttribute(handle, attributes, size, Coord(0, 0), ct.byref(count))
        return text.value, list(attributes), (info.cursor.X, info.cursor.Y)

    def wait(check):
        for _ in range(100):
            result = check()
            if result:
                return result
            time.sleep(0.05)
        raise AssertionError("Native console check timed out")

    def request(url, path, method="GET", headers=None, body=None):
        parsed = urlsplit(url)
        connection = HTTPConnection(parsed.hostname, parsed.port, timeout=5)
        try:
            connection.request(method, path, headers=headers or {}, body=body)
            response = connection.getresponse()
            return response.status, dict((k.lower(), v) for k, v in response.getheaders()), response.read()
        finally:
            connection.close()

    marker = "PREVIOUS TERMINAL CONTENT: cafe and existing command history\r\n"
    count = w.DWORD()
    assert kernel.WriteConsoleW(primary, marker, len(marker), ct.byref(count), None)
    original = screen(primary)
    original_modes = (mode(primary), mode(keyboard))
    process = None
    occupied = None
    slow = None
    try:
        with tempfile.TemporaryDirectory(prefix="rallysmith-ui-terminal-") as temp:
            env = dict(os.environ, LOCALAPPDATA=temp, TERM="xterm-256color")
            env.pop("NO_COLOR", None)
            with socket.socket() as available:
                available.bind(("127.0.0.1", 0))
                port = available.getsockname()[1]
            command = [executable, "--web", "--no-open", "--port", str(port)]
            if action == "occupied":
                occupied = socket.socket()
                occupied.bind(("127.0.0.1", 0))
                occupied.listen()
                command[-1] = str(occupied.getsockname()[1])
            if action == "Q":
                env["NO_COLOR"] = "1"
                batch = Path(temp) / "ui launch.cmd"
                batch.write_text('@echo off\n"' + executable + f'" --web --no-open --port {port}\n', encoding="utf-8")
                command = f'"{os.environ["COMSPEC"]}" /d /s /c ""{batch}""'
            startup = subprocess.STARTUPINFO()
            startup.dwFlags |= subprocess.STARTF_USESTDHANDLES
            startup.hStdInput, startup.hStdOutput, startup.hStdError = keyboard, primary, primary
            startup.lpAttributeList = {"handle_list": [keyboard, primary]}
            assert kernel.SetHandleInformation(keyboard, 1, 1)
            assert kernel.SetHandleInformation(primary, 1, 1)
            if action == "reports":
                home = ["--home", temp]
                for arguments, expected in [
                    (["setup", *home, "--hosts", "codex"], ("Setup complete", "Apps     Codex")),
                    (["setup-status", *home], ("Setup is active", "Mailbox")),
                    (["uninstall", *home], ("Integration removed", "Mailbox kept")),
                ]:
                    subprocess.run([executable, *arguments], env=env, startupinfo=startup, check=True, timeout=5)
                    text, _, _ = screen(primary)
                    for fragment in expected:
                        assert fragment in text, f"Missing {fragment!r} from the terminal report"
                    assert original_modes == (mode(primary), mode(keyboard))
                assert '"dataPreserved"' not in text, "Uninstall printed JSON in the terminal"
                return {"modes_restored": True, "batch_prompt": False}
            if action == "presets-json":
                subprocess.run([executable, "team-presets", "--json"], env=env, startupinfo=startup, check=True, timeout=5)
                text, _, _ = screen(primary)
                assert '{"ok":true,"presets":[' in text
                assert "Rallysmith" not in text
                return {"modes_restored": original_modes == (mode(primary), mode(keyboard)), "batch_prompt": False}
            if action == "Q":
                # cmd itself enables VT and changes mouse-input mode on startup. Establish
                # its normal entry modes, so the assertion measures Rallysmith restoration.
                subprocess.run([os.environ["COMSPEC"], "/d", "/c", "exit", "0"],
                               env=env, startupinfo=startup, check=True, timeout=5)
                assert screen(primary) == original
                original_modes = (mode(primary), mode(keyboard))
            flags = subprocess.CREATE_NEW_PROCESS_GROUP if action == "break" else 0
            process = subprocess.Popen(command, env=env, startupinfo=startup, creationflags=flags)
            if action == "occupied":
                process.wait(timeout=5)
                after = screen(primary)
                assert "PREVIOUS TERMINAL CONTENT" in after[0]
                assert "Rallysmith UI is running" not in after[0]
                assert original_modes == (mode(primary), mode(keyboard))
                return {"sentinel_preserved": True, "modes_restored": True, "batch_prompt": False, "exit_code": process.returncode}

            # Win32 reads expose the active VT buffer even through the original handle.
            # Check that old history is hidden now, then compare its exact restoration below.
            try:
                wait(lambda: screen(console("CONOUT$"))[0].find("Rallysmith UI is running") >= 0)
            except AssertionError:
                diagnostic = re.sub(r"\?k=[0-9a-f]+", "?k=<redacted>", screen(console("CONOUT$"))[0])
                raise AssertionError(f"UI startup failed (exit={process.poll()}): {diagnostic.strip()[:1000]}") from None
            alternate = console("CONOUT$")
            assert "PREVIOUS TERMINAL CONTENT" not in screen(alternate)[0], "UI did not enter a separate screen"
            text = wait(lambda: re.search(r"http://127\.0\.0\.1:\d+/\?k=[0-9a-f]{64}", screen(alternate)[0]))
            url = text.group()
            assert "Q  Quit" in screen(alternate)[0]
            assert mode(keyboard) & 6 == 0, "Q should not require Enter or echo into the shell"
            if action == "slow-q":
                parsed = urlsplit(url)
                slow = socket.create_connection((parsed.hostname, parsed.port), timeout=1)
                slow.sendall(b"GET / HTTP/1.1\r\nX-Incomplete: ")
                time.sleep(0.2)
            if action in ("q", "Q", "slow-q"):
                # Other keys, key-up and Ctrl/Alt modifiers must not quit the UI.
                for char, down, modifiers in [("x", 1, 0), ("q", 0, 0), ("q", 1, 8), ("Q", 1, 2)]:
                    record = Record(1, Event(key=Key(down, 1, ord(char.upper()), 0, char, modifiers)))
                    assert kernel.WriteConsoleInputW(keyboard, ct.byref(record), 1, ct.byref(count))
                time.sleep(0.15)
                assert process.poll() is None, "An unrelated/modified key stopped the UI"
                record = Record(1, Event(key=Key(1, 1, ord("Q"), 0, "Q" if action == "Q" else "q", 0)))
                assert kernel.WriteConsoleInputW(keyboard, ct.byref(record), 1, ct.byref(count))
            elif action == "break":
                assert kernel.GenerateConsoleCtrlEvent(1, process.pid)
            else:
                status, headers, _ = request(url, "/?" + urlsplit(url).query)
                assert status == 303
                cookie = {"Cookie": headers["set-cookie"].split(";")[0]}
                status, _, page = request(url, "/", headers=cookie)
                assert status == 200
                csrf = json.loads(page.decode().split('id="session">', 1)[1].split("</script>", 1)[0])["csrf"]
                status, _, _ = request(url, "/api/stop", "POST", {**cookie, "Content-Type": "application/json", "X-Rallysmith-CSRF": csrf}, "{}")
                assert status == 200
            process.wait(timeout=1.5 if action == "slow-q" else 5)
            assert process.returncode == 0
            after = screen(console("CONOUT$"))
            assert after == original, "Previous characters, colors or cursor were not restored"
            assert original_modes == (mode(primary), mode(keyboard)), f"Console modes were not restored: {original_modes} -> {(mode(primary), mode(keyboard))}"
            assert "Terminate batch job" not in after[0]
            probe = socket.socket()
            try:
                probe.bind(("127.0.0.1", urlsplit(url).port))
            finally:
                probe.close()
            return {"primary_preserved": True, "modes_restored": True, "batch_prompt": False, "port_released": True, "exit_code": process.returncode}
    finally:
        if slow:
            slow.close()
        if process is not None and process.poll() is None:
            subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True, timeout=5)
            process.wait(timeout=5)
        if occupied:
            occupied.close()
        for handle in handles:
            kernel.CloseHandle(handle)


if __name__ == "__main__":
    print(json.dumps(run(sys.argv[1], sys.argv[2])))
