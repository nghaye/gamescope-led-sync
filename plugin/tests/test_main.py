"""Tests of the Decky backend, in a temporary home and without systemd."""

import asyncio
import json
import sys
import tempfile
import threading
import types
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from unittest import mock

sys.modules["decky"] = types.SimpleNamespace(logger=mock.Mock(), emit=mock.AsyncMock())
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import main  # noqa: E402


class Base(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.systemctl = mock.Mock(return_value=(True, ""))
        patches = {"PAYLOAD": self.root / "payload", "_systemctl": self.systemctl}
        for name in ("CONFIG", "BINARY", "UNIT_FILE", "LICENSE", "OLD_DESKTOP"):
            patches[name] = self.root / "home" / name
        for name, value in patches.items():
            patch = mock.patch.object(main, name, value)
            patch.start()
            self.addCleanup(patch.stop)

    def ship(self, version):
        main.PAYLOAD.mkdir(exist_ok=True)
        for name in ("gamescope-led-sync", main.UNIT, "LICENSE"):
            (main.PAYLOAD / name).write_text(f"{name} {version}")

    def verbs(self):
        return [call.args[0] for call in self.systemctl.call_args_list]


class Install(Base):
    def test_first_load_installs_and_starts(self):
        self.ship(1)
        self.assertIsNone(main.install())
        self.assertEqual(main.BINARY.stat().st_mode & 0o777, 0o755)
        self.assertEqual(self.verbs(), ["daemon-reload", "enable", "restart"])

    def test_same_version_is_left_alone(self):
        self.ship(1)
        main.install()
        self.systemctl.reset_mock()
        self.assertIsNone(main.install())
        self.assertEqual(self.verbs(), [])

    def test_update_replaces_and_restarts(self):
        self.ship(1)
        main.install()
        main.OLD_DESKTOP.write_text("old")
        self.systemctl.reset_mock()
        self.ship(2)
        main.install()
        self.assertEqual(main.BINARY.read_text(), "gamescope-led-sync 2")
        self.assertFalse(main.OLD_DESKTOP.exists())
        self.assertIn("restart", self.verbs())

    def test_repair_restarts_an_unchanged_install(self):
        self.ship(1)
        main.install()
        self.systemctl.reset_mock()
        main.install(force=True)
        self.assertIn("restart", self.verbs())

    def test_failure_is_reported(self):
        self.ship(1)
        self.systemctl.return_value = (False, "boom")
        self.assertIn("boom", main.install())

    def test_development_install_has_no_payload(self):
        self.assertIsNone(main.install())
        self.assertIsNotNone(main.install(force=True))
        self.assertEqual(self.verbs(), [])

    def test_uninstall_keeps_the_config(self):
        self.ship(1)
        main.install()
        main.CONFIG.write_text("[wled]")
        main.uninstall()
        self.assertEqual([p.name for p in main.CONFIG.parent.iterdir()], ["CONFIG"])
        self.assertIn("disable", self.verbs())

    def test_uninstall_never_waits_for_the_event_loop(self):
        self.ship(1)
        main.install()
        with self.assertRaises(StopIteration):
            main.Plugin()._uninstall().send(None)
        self.assertFalse(main.BINARY.exists())


class Api(Base):
    def setUp(self):
        super().setUp()
        received = self.received = []

        class Handler(BaseHTTPRequestHandler):
            def answer(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                received.append((self.command, self.path, self.headers["Content-Type"], body))
                refused = self.path.endswith("refused")
                self.send_response(400 if refused else 200)
                self.end_headers()
                self.wfile.write(b'{"error": "too bright"}' if refused else b'{"screen": {"color": [1, 2, 3]}}')

            do_GET = do_POST = answer

            def log_message(self, *args):
                pass

        self.server = HTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        main.CONFIG.parent.mkdir()
        main.CONFIG.write_text(f"[web]\nport = {self.server.server_port}\n")

    def call(self, *args):
        return asyncio.run(main.Plugin().api(*args))

    def test_relays_to_the_port_of_the_config_file(self):
        self.assertEqual(self.call("live"), {"data": {"screen": {"color": [1, 2, 3]}}})
        self.call("capture", {"paused": True})
        self.assertEqual(
            self.received,
            [
                ("GET", "/api/live", "application/json", b""),
                ("POST", "/api/capture", "application/json", json.dumps({"paused": True}).encode()),
            ],
        )

    def test_refusals_and_silence_are_told_apart(self):
        self.assertEqual(self.call("refused"), {"error": "too bright"})
        main.CONFIG.write_text("[web]\nport = 1\n")
        self.assertTrue(self.call("live")["down"])

    def test_default_port(self):
        for text in ("", "not toml", "web = 3", '[web]\nport = "x"'):
            main.CONFIG.write_text(text)
            self.assertEqual(main._port(), 8787, text)

    def test_screen_is_announced_once(self):
        main.decky.emit.reset_mock()

        async def run():
            with self.assertRaises(TimeoutError):
                await asyncio.wait_for(main.Plugin()._main(), 0.9)

        asyncio.run(run())
        main.decky.emit.assert_awaited_once_with("screen", {"color": [1, 2, 3]})


if __name__ == "__main__":
    unittest.main()
