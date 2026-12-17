"""Decky backend (SPEC §8): keeps the daemon installed and relays its API.

Runs as the session user. Settings, validation and the layout all belong to
the daemon, reached on 127.0.0.1.
"""

import asyncio
import filecmp
import json
import os
import shutil
import subprocess
import tomllib
import urllib.error
import urllib.request
from pathlib import Path

import decky

UNIT = "gamescope-led-sync.service"
DEFAULT_PORT = 8787

HOME = Path.home()
CONFIG = HOME / ".config/gamescope-led-sync/config.toml"
BINARY = HOME / ".local/bin/gamescope-led-sync"
UNIT_FILE = HOME / ".config/systemd/user" / UNIT
LICENSE = HOME / ".local/share/gamescope-led-sync/LICENSE"
# Installed by versions before 1.0.
OLD_DESKTOP = HOME / ".local/share/applications/gamescope-led-sync-calibrate.desktop"

PAYLOAD = Path(__file__).resolve().parent / "payload"


def _targets():
    """(shipped file, installed file, mode)"""
    return [
        (PAYLOAD / "gamescope-led-sync", BINARY, 0o755),
        (PAYLOAD / UNIT, UNIT_FILE, 0o644),
        (PAYLOAD / "LICENSE", LICENSE, 0o644),
    ]


def _session_env():
    """Decky runs as root and gives its plugins no user session, which
    `systemctl --user` needs."""
    env = dict(os.environ)
    runtime = env.setdefault("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    env.setdefault("DBUS_SESSION_BUS_ADDRESS", f"unix:path={runtime}/bus")
    return env


def _systemctl(*args):
    result = subprocess.run(
        ["systemctl", "--user", *args],
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
        env=_session_env(),
    )
    return result.returncode == 0, (result.stderr or result.stdout).strip()


def _copy(source, target, mode):
    """A rename replaces a running binary; writing into it would fail."""
    target.parent.mkdir(parents=True, exist_ok=True)
    temporary = target.with_name(f".{target.name}.new")
    shutil.copyfile(source, temporary)
    temporary.chmod(mode)
    temporary.replace(target)


def install(force=False):
    """Bring the installed daemon to the shipped version. Returns an error or
    None. A development install ships no payload: nothing to do then."""
    if not PAYLOAD.is_dir():
        return "This build of the plugin does not contain the service." if force else None
    try:
        changed = [
            t for t in _targets() if not (t[1].is_file() and filecmp.cmp(t[0], t[1], shallow=False))
        ]
        if not changed and not force:
            return None
        for source, target, mode in changed:
            _copy(source, target, mode)
        OLD_DESKTOP.unlink(missing_ok=True)
        for command in (["daemon-reload"], ["enable", UNIT], ["restart", UNIT]):
            done, message = _systemctl(*command)
            if not done:
                return f"systemctl {command[0]}: {message}"
    except (OSError, subprocess.TimeoutExpired) as e:
        return str(e)
    return None


def uninstall():
    """Remove everything but the configuration."""
    _systemctl("disable", "--now", UNIT)
    for path in (BINARY, UNIT_FILE, LICENSE, OLD_DESKTOP):
        path.unlink(missing_ok=True)
    _systemctl("daemon-reload")


def _port():
    try:
        return int(tomllib.loads(CONFIG.read_text(encoding="utf-8"))["web"]["port"])
    except (OSError, ValueError, KeyError, TypeError):
        return DEFAULT_PORT


def request(path, body=None):
    """Call the daemon. Raises ValueError with its message when it refuses,
    OSError when it does not answer."""
    call = urllib.request.Request(
        f"http://127.0.0.1:{_port()}/api/{path}",
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json"},
    )
    # A proxy set for the session must not receive these requests.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(call, timeout=5) as response:
            return response.read().decode()
    except urllib.error.HTTPError as e:
        with e:
            raise ValueError(json.loads(e.read()).get("error", str(e))) from e


class Plugin:
    install_error = None

    async def api(self, path, body=None):
        try:
            return {"data": json.loads(await asyncio.to_thread(request, path, body))}
        except ValueError as e:
            return {"error": str(e)}
        except OSError:
            return {"error": self.install_error or "The service is not running.", "down": True}

    async def qr(self):
        try:
            return await asyncio.to_thread(request, "qr")
        except (OSError, ValueError):
            return None

    async def repair(self):
        self.install_error = await asyncio.to_thread(install, True)
        return self.install_error

    async def _main(self):
        self.install_error = await asyncio.to_thread(install)
        if self.install_error:
            decky.logger.error("installation: %s", self.install_error)
        shown = None
        while True:
            try:
                color = json.loads(await asyncio.to_thread(request, "calibration/color"))["color"]
            except (OSError, ValueError):
                color = None
            if color != shown:
                shown = color
                await decky.emit("calibration_color", color)
            await asyncio.sleep(0.25 if color else 1)

    async def _uninstall(self):
        # Not in a thread: Decky has closed its socket to this process, and its
        # reader then spins without giving an awaiting task its turn back. The
        # process would hang until it is killed, five seconds later.
        uninstall()
