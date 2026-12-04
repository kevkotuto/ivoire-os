"""Exercise and capture adaptive file and preference surfaces at 2400 × 1440."""

import os
import tempfile
import time
import unittest
from pathlib import Path

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


class WideApps(unittest.TestCase):
    def test_use_wide_file_and_settings_panes(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            launcher = desktop.install(
                folder, desktop.kernel(scale=3), graphics="virtio-gpu"
            )

            def tablet(config):
                options = config["options"]
                if "virtio-mouse-device" in options:
                    options[options.index("virtio-mouse-device")] = (
                        "virtio-tablet-device"
                    )

            with run_guest(launcher, tablet) as (q, serial, guest):

                def move(x, y, down=None):
                    absolute_position(
                        q, round(x * 32767 / 1199), round(y * 32767 / 719), down
                    )

                def click(x, y):
                    move(x, y, True)
                    move(x, y, False)
                    time.sleep(0.18)

                def snap(name):
                    move(1060, 505)
                    previous = None
                    for _ in range(25):
                        time.sleep(0.12)
                        frame = capture(q, folder / "screen.ppm")
                        if frame == previous:
                            break
                        previous = frame
                    if dest := os.environ.get("IVOIRE_DESKTOP_CAPTURES"):
                        path = Path(dest) / f"{name}.png"
                        path.parent.mkdir(parents=True, exist_ok=True)
                        command(q, "screendump", filename=str(path), format="png")
                    return frame

                def dock(x):
                    move(x, 719)
                    time.sleep(0.25)
                    click(x, 688)

                enroll(q)
                wait_for(serial, OPEN, guest)
                dock(453)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                snap("classeur-fenetre")
                press_shortcut(q, "ctrl", "ret")
                home = snap("classeur-maximise")
                click(83, 140)  # Documents in the expanded sidebar
                documents = snap("classeur-documents")
                self.assertNotEqual(
                    region(home, 202, 45, 250, 220),
                    region(documents, 202, 45, 250, 220),
                )
                click(75, 106)
                again = snap("classeur-accueil")
                self.assertEqual(
                    region(home, 202, 45, 250, 220), region(again, 202, 45, 250, 220)
                )
                dock(649)
                wait_for(serial, b"DESKTOP_VIEW=settings", guest)
                press_shortcut(q, "ctrl", "ret")
                general = snap("reglages-maximises")
                click(80, 172)
                lang = snap("reglages-saisie-large")
                self.assertNotEqual(
                    region(general, 310, 128, 810, 120),
                    region(lang, 310, 128, 810, 120),
                )
                click(1060, 211)
                updated = snap("reglages-clavier-large")
                self.assertNotEqual(
                    region(lang, 970, 185, 165, 53), region(updated, 970, 185, 165, 53)
                )
                click(89, 220)
                display = snap("reglages-affichage-large")
                self.assertNotEqual(
                    region(display, 965, 282, 175, 56),
                    region(updated, 965, 282, 175, 56),
                )
                click(100, 303)
                network = snap("reglages-reseau-large")
                self.assertNotEqual(
                    region(network, 310, 128, 530, 180),
                    region(updated, 310, 128, 530, 180),
                )
                click(735, 151)
                click(820, 225)
                detail = snap("reglages-ipv6-large")
                self.assertNotEqual(
                    region(network, 310, 128, 810, 220),
                    region(detail, 310, 128, 810, 220),
                )
                key(q, "f11")
                snap("reglages-plein-ecran")
