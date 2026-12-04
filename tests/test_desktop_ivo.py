"""Activate SDK applications as ordinary files from Classeur and desktop search."""

import tempfile
import time
import unittest
from pathlib import Path

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_performance import press_shortcut
from tests.test_lecture import fixture_disk
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import key
from tools.sdk import SDK, build


class FileAssociation(unittest.TestCase):
    def test_launch_and_reject_from_personal_directory(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(folder, desktop.kernel())
            app = folder / "bonjour.ivo"
            build("app", [SDK / "examples/bonjour.c"], app)
            fixture_disk(
                folder / "data.img",
                {"home": {"bonjour.IVO": app.read_bytes(), "vide.ivo": b"texte"}},
            )
            with run_guest(launcher, lambda _: None) as (q, serial, guest):

                def search(query):
                    key(q, "f4")
                    press_shortcut(q, "ctrl", "q")  # Select all on the default AZERTY layout.
                    for char in query:
                        key(q, char)
                    key(q, "ret")

                def launched_twice():
                    deadline = time.monotonic() + 8
                    while (
                        serial.read_bytes().count(b"Bonjour depuis le SDK ivOS !") < 2
                    ):
                        if time.monotonic() > deadline:
                            self.fail(serial.read_bytes()[-800:])
                        time.sleep(0.04)

                enroll(q)
                wait_for(serial, OPEN, guest)
                search("files")
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                key(q, "ret")
                wait_for(serial, b"Bonjour depuis le SDK ivOS !", guest)
                search("bonjour")
                launched_twice()
                key(q, "esc")
                search("vide")
                wait_for(serial, b"DESKTOP_APP_REJECTED", guest)
                log = serial.read_bytes()
                self.assertEqual(log.count(b"DESKTOP_APP_LAUNCHED"), 2)
                self.assertNotIn(b"DESKTOP_VIEW=preview", log)
