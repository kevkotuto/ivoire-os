"""Find and launch a versioned native SDK app through the desktop index."""
import os
from pathlib import Path
import tempfile
import time
import unittest

from tests.server_harness import Guest
from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_lecture import fixture_disk
from tests.test_server_persist import session
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command
from tools.sdk import SDK, build


class DesktopPalette(unittest.TestCase):
    def test_search_installed_app_by_keyboard(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
            folder = Path(temp)
            launcher = desktop.install(folder, desktop.kernel())
            app = folder / "bonjour.ivo"
            build("app", [SDK / "examples/bonjour.c"], app)
            disk = folder / "data.img"
            fixture_disk(disk, {"bonjour.ivo": app.read_bytes()})
            with Guest(fs_disk=disk) as guest:
                shell = session(guest)
                try:
                    for path in ["1.0.0", "1.2.0"]:
                        target = f"/apps/outil/{path}"
                        self.assertEqual(shell.command(f"mkdir -p {target}"), "/")
                        source = "/bonjour.ivo" if path == "1.2.0" else "/bin/hello_exit"
                        self.assertEqual(shell.command(f"cp {source} {target}/app.ivo"), "/")
                    self.assertIn("synced generation", shell.command("sync"))
                finally:
                    shell.close()
            with run_guest(launcher, lambda _: None) as (q, serial, proc):
                enroll(q)
                wait_for(serial, OPEN, proc)
                frame_path = folder / "search.ppm"
                # Open a second application beneath the palette. Wait for its scanout
                # as the session serial marker is emitted before presentation finishes.
                command(q, "input-send-event", events=[
                    {"type":"key","data":{"down":down,"key":{"type":"qcode","data":code}}}
                    for code,down in [("ctrl",True),("t",True),("t",False),("ctrl",False)]])
                wait_for(serial,b"DESKTOP_VIEW=terminal",proc)
                time.sleep(.8)
                before = capture(q, frame_path)
                key(q, "f4")
                wait_for(serial, b"DESKTOP_VIEW=search", proc)
                time.sleep(.4)
                palette = capture(q, frame_path)
                # Outside the capsule and result list the original scene must be pixel-identical.
                for box in [(580, 78, 65, 22), (130, 365, 530, 37), (320, 152, 212, 3)]:
                    self.assertEqual(region(before,*box),region(palette,*box))
                # The empty right side of the capsule samples the real background.
                for x in [550, 570, 590]:
                    bg = region(before,x,130,1,1)[:3]
                    expected = bytes((v*37+t*218+127)//255 for v,t in zip(bg,(24,23,40)))
                    self.assertEqual(region(palette,x,130,1,1)[:3],expected)
                for char in "outil":
                    key(q, char)
                time.sleep(.5)
                captures = Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES", temp))
                captures.mkdir(parents=True, exist_ok=True)
                command(q, "screendump", filename=str(captures / "recherche-versions.png"), format="png")
                key(q, "down")
                key(q, "ret")
                wait_for(serial, b"DESKTOP_APP_LAUNCHED", proc)
                wait_for(serial, b"Bonjour depuis le SDK ivOS !", proc)
                # Run a separate EL0 utility in the local terminal; its output goes back to the window.
                command(q, "input-send-event", events=[
                    {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}
                    for code, down in [("ctrl", True), ("t", True), ("t", False), ("ctrl", False)]
                ])
                wait_for(serial, b"DESKTOP_VIEW=terminal", proc)
                for code in ["p", "s", "ret", "s", "t", "q", "t", "spc", "dot", "ret"]:
                    key(q, code)
                wait_for(serial, b"DESKTOP_COMMAND_FINISHED", proc)
                command(q, "screendump", filename=str(captures / "terminal-session.png"), format="png")
