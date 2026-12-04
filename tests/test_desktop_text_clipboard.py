"""Exercise the authenticated text clipboard through native keyboard input and scanout."""
from pathlib import Path
from secrets import choice
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, run_guest, wait_for
from tests.test_desktop_performance import press_shortcut
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region


class TextClipboard(unittest.TestCase):
    def test_shared_text_history_and_password_field_isolation(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp:
            root = Path(temp)
            launcher = desktop.install(root, desktop.kernel())
            with run_guest(launcher, lambda _: None) as (q, serial, guest):
                secret = "".join(choice("cdfghjklprstuvx") for _ in range(19))
                wait_for(serial, b"IVOS_BOOT=normal", guest)

                def type_text(value):
                    for ch in value:
                        key(q, "spc" if ch == " " else ch)
                        time.sleep(.025)

                def control(code):
                    # On the default French layout the physical QWERTY Q carries the A label.
                    press_shortcut(q, "ctrl", "q" if code == "a" else code)
                    time.sleep(.05)

                def password_chords():
                    type_text(secret)
                    for ch in "acxv":
                        control(ch)
                    key(q, "ret")

                terminal_field = (232, 358, 300, 32)
                search_field = (206, 117, 300, 32)
                def pixels(box):
                    return region(capture(q, root / "field.ppm"), *box)

                def settled(box):
                    time.sleep(.15)
                    previous = None
                    for _ in range(30):
                        current = pixels(box)
                        if current == previous:
                            return current
                        previous = current
                        time.sleep(.05)
                    self.fail("The edited field did not settle")

                type_text("test")
                key(q, "ret")
                time.sleep(.10)
                password_chords()
                time.sleep(.10)
                type_text(secret)
                key(q, "ret")
                wait_for(serial, OPEN, guest)
                control("t")
                wait_for(serial, b"DESKTOP_VIEW=terminal", guest)
                empty_terminal = settled(terminal_field)
                control("v")
                self.assertEqual(settled(terminal_field), empty_terminal)

                first = "echo test"
                second = "echo second"
                type_text(first)
                first_terminal = settled(terminal_field)
                self.assertNotEqual(first_terminal, empty_terminal)
                control("a")
                self.assertNotEqual(settled(terminal_field), first_terminal)
                control("x")
                self.assertEqual(settled(terminal_field), empty_terminal)
                key(q, "f4")
                wait_for(serial, b"DESKTOP_VIEW=search", guest)
                control("4")
                empty_search = settled(search_field)
                control("v")
                pasted = settled(search_field)
                self.assertNotEqual(pasted, empty_search)
                control("a")
                type_text(first)
                self.assertEqual(settled(search_field), pasted)

                control("a")
                type_text(second)
                control("a")
                control("x")
                self.assertEqual(settled(search_field), empty_search)
                control("t")
                control("v")
                pasted = settled(terminal_field)
                self.assertNotIn(pasted, (empty_terminal, first_terminal))
                control("a")
                type_text(second)
                self.assertEqual(settled(terminal_field), pasted)
                control("a")
                type_text("echo third")
                third_terminal = settled(terminal_field)
                control("a")
                control("c")
                key(q, "backspace")
                self.assertEqual(settled(terminal_field), empty_terminal)
                control("v")
                self.assertEqual(settled(terminal_field), third_terminal)

                # Retain the first entry after exceeding the former eight-entry limit.
                for word in ("four", "five", "six", "seven", "eight", "nine", "ten"):
                    control("a")
                    type_text("echo " + word)
                    control("a")
                    control("c")

                # Filter the shared history down to its oldest entry and make it current.
                key(q, "f4")
                control("4")
                type_text("test")
                key(q, "ret")
                control("t")
                control("a")
                control("v")
                self.assertEqual(settled(terminal_field), first_terminal)
                control("l")
                time.sleep(.25)
                password_chords()
                deadline = time.monotonic() + 30
                while serial.read_bytes().count(OPEN) < 2 and time.monotonic() < deadline:
                    time.sleep(.05)
                self.assertEqual(serial.read_bytes().count(OPEN), 2)
                control("t")
                control("v")
                self.assertEqual(settled(terminal_field), empty_terminal)
                self.assertNotIn(secret.encode(), serial.read_bytes())
            self.assertNotIn(secret.encode(), (root / "data.img").read_bytes())
