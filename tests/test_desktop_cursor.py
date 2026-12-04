"""Inspect the rendered cursor in disposable ARM64 desktops under QEMU."""
from contextlib import contextmanager
import json
from math import cos, sin, tau
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

from tests.test_lecture import fixture_disk
from tests.test_persist_cut import verified_copy
from tools import desktop, vm_guard
from tools.arm64 import DISK1, ROOT
from tools.bench_desktop import capture, click, key, region
from tools.bench_raspi4 import command, connect


INITIAL_POSITION = (400, 240)
ARROW_POSITION = (700, 240)  # Blank part of the panel in both languages.
TEXT_POSITION = (650, 286)
PARK_POSITION = (330, 240)
CURSOR_MARGIN = 23
PREVIEW_BOX = 2 * CURSOR_MARGIN + 1
ORANGE, WHITE, GREEN = (bytes.fromhex(rgb) for rgb in ("f57e20", "ffffff", "07805b"))
GRAPHITE = bytes.fromhex("666970")
TRICOLOR = {ORANGE, WHITE, GREEN}
CORNERS = ((0, 0), (799, 0), (799, 479), (0, 479))


def cursor_box(position):
    x, y = position
    left, right = max(0, x - CURSOR_MARGIN), min(800, x + CURSOR_MARGIN + 1)
    top, bottom = max(0, y - CURSOR_MARGIN), min(480, y + CURSOR_MARGIN + 1)
    return left, top, right - left, bottom - top


def cursor_region(frame, position):
    return region(frame, *cursor_box(position))


def changed_pixels(before, after):
    return [(offset // 3, after[offset:offset + 3]) for offset in range(0, len(before), 3)
            if before[offset:offset + 3] != after[offset:offset + 3]]


def six_blades(frame, bounds):
    data, width = frame
    left, top, right, bottom = bounds
    center_x, center_y = (left + right) / 2, (top + bottom) / 2
    radius = min(right - left, bottom - top) / 2
    expected = [ORANGE, WHITE, GREEN] * 2
    for fraction in (0.55, 0.65, 0.75, 0.85):
        colors = []
        for index in range(96):
            angle = tau * index / 96
            x = round(center_x + radius * fraction * cos(angle))
            y = round(center_y + radius * fraction * sin(angle))
            offset = (y * width + x) * 3
            color = data[offset:offset + 3]
            if color in TRICOLOR and (not colors or colors[-1] != color):
                colors.append(color)
        if len(colors) > 1 and colors[0] == colors[-1]:
            colors.pop()
        if len(colors) == 6 and any(colors == order[phase:] + order[:phase]
                                    for order in (expected, expected[::-1]) for phase in range(3)):
            return True
    return False


def move(qmp, source, target):
    command(qmp, "input-send-event", events=[
        {"type": "rel", "data": {"axis": axis, "value": end - start}}
        for axis, start, end in zip(("x", "y"), source, target) if start != end
    ])


class DesktopCursor(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.qemu = shutil.which("qemu-system-aarch64")
        if cls.qemu is None:
            raise RuntimeError("qemu-system-aarch64 est requis")
        cls.image = desktop.kernel(diagnostic=True)

    @contextmanager
    def desktop(self, disk_bytes=None):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="cursor-") as temporary, \
             tempfile.TemporaryDirectory(dir="/tmp", prefix="ivcursor-") as socket_directory:
            stage = Path(temporary)
            disk, serial = stage / "data.img", stage / "serial.log"
            control = Path(socket_directory) / "qmp"
            if disk_bytes is None:
                # Seed ordinary files so the language commit spans several actual block requests.
                fixture_disk(disk, {f"fixture-{index}": bytes([index]) * 32768 for index in range(4)})
            else:
                with disk.open("wb") as data:
                    data.truncate(disk_bytes)
            options = desktop.options()
            options = [f"file={disk},if=none,id=hd1,format=raw,cache=writeback" if value.startswith(f"file={DISK1},")
                       else value for value in options]
            options[options.index("-chardev") + 1] = f"file,id=uart0,path={serial}"
            options += ["-qmp", f"unix:{control},server=on,wait=off", "-kernel", str(self.image)]
            with subprocess.Popen(vm_guard.command(self.qemu, options), stdout=subprocess.DEVNULL) as guest:
                try:
                    with connect(control, guest) as connection, connection.makefile("rwb") as qmp:
                        self.assertIn("QMP", json.loads(qmp.readline()))
                        command(qmp, "qmp_capabilities")
                        self.wait_serial(serial, "CONSOLE_ENTREE_PRETE")
                        yield qmp, stage / "frame.ppm", serial, disk
                finally:
                    if guest.poll() is None:
                        guest.kill()
                    guest.wait(timeout=5)

    def wait_serial(self, serial, marker, after=0):
        deadline = time.monotonic() + 20
        output = ""
        while time.monotonic() < deadline:
            if serial.exists():
                output = serial.read_bytes()[after:].decode(errors="replace")
                if marker in output:
                    return
                self.assertNotIn("PANIC", output)
            time.sleep(0.02)
        self.fail(f"Missing serial marker {marker!r}: {output[-2500:]}")

    def wait_frame(self, qmp, ppm, match, label):
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            frame = capture(qmp, ppm)
            if match(frame):
                return frame
            time.sleep(0.01)
        self.fail(f"Cursor frame did not show {label}")

    def cursor_delta(self, before, after, position):
        scale = after[1] // 800
        left, top, width, _ = cursor_box(position)
        stride = width * scale
        changes = changed_pixels(cursor_region(before, position), cursor_region(after, position))
        return [(left * scale + offset % stride, top * scale + offset // stride, color)
                for offset, color in changes]

    def matches_cursor(self, clean, frame, position, shape):
        delta = self.cursor_delta(clean, frame, position)
        colors = {color for _, _, color in delta}
        if not delta:
            return False
        scale = frame[1] // 800
        coordinates = [(x // scale - position[0], y // scale - position[1], color) for x, y, color in delta]
        left, right = min(x for x, _, _ in coordinates), max(x for x, _, _ in coordinates)
        top, bottom = min(y for _, y, _ in coordinates), max(y for _, y, _ in coordinates)
        if shape == "arrow":
            # The white outline can antialias into the background at fractional edges.
            return (GRAPHITE in colors and any(min(color) >= 245 for color in colors)
                    and not {ORANGE, GREEN} & colors and 18 <= right - left <= 21 and 18 <= bottom - top <= 21)
        if shape == "text":
            ink = bytes.fromhex("242428")
            # Curved branches above and below the stem, with a light central opening.
            return (ink in colors and -5 <= left <= -3 and 2 <= right <= 4
                    and -10 <= top <= -7 and 6 <= bottom <= 9
                    and any(x < -1 and y <= -6 and color == ink for x,y,color in coordinates)
                    and any(x > 1 and y >= 6 and color == ink for x,y,color in coordinates))
        if not TRICOLOR.issubset(colors) or not (13 <= right - left <= 19 and 13 <= bottom - top <= 19):
            return False
        bounds = (min(x for x, _, _ in delta), min(y for _, y, _ in delta),
                  max(x for x, _, _ in delta), max(y for _, y, _ in delta))
        center = ((bounds[0] + bounds[2]) // 2, (bounds[1] + bounds[3]) // 2)
        painted = {(x, y) for x, y, _ in delta}
        core = {(center[0] + x, center[1] + y) for x in (-1, 0, 1) for y in (-1, 0, 1)}
        return core.issubset(painted) and six_blades(frame, bounds)

    def save_frame(self, frame, position, name):
        # The capture remains a direct crop of QMP pixels for optional previews.
        directory = os.environ.get("IVOIRE_CURSOR_PREVIEWS")
        if directory:
            destination = Path(directory)
            destination.mkdir(parents=True, exist_ok=True)
            size = PREVIEW_BOX * (frame[1] // 800)
            (destination / f"{name}.ppm").write_bytes(
                f"P6\n{size} {size}\n255\n".encode() + cursor_region(frame, position)
            )

    def test_rounded_window_corners_reveal_the_wallpaper(self):
        with self.desktop() as (qmp, ppm, _, _):
            frame = capture(qmp, ppm)
            for x, y, inward_x, inward_y, fill in (
                (70, 62, 1, 1, "edf6ff"), (729, 62, -1, 1, "edf6ff"),
                (70, 417, 1, -1, "e6f1fd"), (729, 417, -1, -1, "f4f9ff"),
            ):
                with self.subTest(corner=(x, y)):
                    outside = region(frame, x, y - inward_y, 1, 1)
                    corner = region(frame, x, y, 1, 1)
                    # The wallpaper gradient may cross a one-level RGB boundary
                    # between these adjacent rows.
                    self.assertLessEqual(max(abs(a-b) for a,b in zip(corner,outside)),1)
                    interior = region(frame, x + 13 * inward_x, y + 13 * inward_y, 1, 1)
                    self.assertEqual(interior, bytes.fromhex(fill) * ((frame[1] // 800) ** 2))
                    self.assertNotEqual(interior, outside)
            directory = os.environ.get("IVOIRE_CURSOR_PREVIEWS")
            if directory:
                destination = Path(directory)
                destination.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ppm, destination / "bureau-initial.ppm")

    def test_input_controls_keep_rounded_corners_while_typing(self):
        with self.desktop() as (qmp, ppm, _, _):
            frame = capture(qmp, ppm)
            scale = frame[1] // 800
            for x, y, w, h in ((289, 285, 387, 48), (496, 135, 180, 38), (496, 195, 180, 38)):
                for cx, cy in ((x, y), (x + w - 1, y), (x, y + h - 1), (x + w - 1, y + h - 1)):
                    self.assertEqual(region(frame, cx, cy, 1, 1), bytes.fromhex("f4f9ff") * scale**2)
                self.assertNotEqual(region(frame, x + w // 2, y, 1, 1), region(frame, x, y, 1, 1))

            box = (289, 285, 387, 48)
            empty = region(frame, *box)
            key(qmp, "q")
            typed = self.wait_frame(qmp, ppm, lambda f: region(f, 303, 299, 90, 23)
                                    != region(frame, 303, 299, 90, 23), "typed input")
            for x in (289, 664):
                self.assertEqual(region(typed, x, 285, 12, 48), region(frame, x, 285, 12, 48))
            key(qmp, "backspace")
            self.wait_frame(qmp, ppm, lambda f: region(f, *box) == empty, "restored empty input")

    def test_cursor_shape_and_background_restoration(self):
        with self.desktop() as (qmp, ppm, _, _):
            start = capture(qmp, ppm)
            move(qmp, INITIAL_POSITION, PARK_POSITION)
            clean = self.wait_frame(qmp, ppm,
                lambda frame: cursor_region(start, INITIAL_POSITION) != cursor_region(frame, INITIAL_POSITION),
                "the pointer move away from its initial position")
            move(qmp, PARK_POSITION, ARROW_POSITION)
            arrow = self.wait_frame(qmp, ppm,
                lambda frame: self.matches_cursor(clean, frame, ARROW_POSITION, "arrow"), "the rounded graphite arrow")
            # The lower-right area below the head is open, where the old pointer had its shaft.
            self.assertEqual(region(arrow, ARROW_POSITION[0] + 10, ARROW_POSITION[1] + 17, 3, 3),
                             region(clean, ARROW_POSITION[0] + 10, ARROW_POSITION[1] + 17, 3, 3))
            self.save_frame(arrow, ARROW_POSITION, "curseur-fleche")

            move(qmp, ARROW_POSITION, TEXT_POSITION)
            text = self.wait_frame(qmp, ppm,
                lambda frame: self.matches_cursor(clean, frame, TEXT_POSITION, "text"), "the curved text insertion cursor")
            self.assertEqual(cursor_region(text, ARROW_POSITION), cursor_region(clean, ARROW_POSITION))
            self.save_frame(text, TEXT_POSITION, "curseur-texte")

            move(qmp, TEXT_POSITION, PARK_POSITION)
            self.wait_frame(qmp, ppm, lambda frame: frame == clean, "exact restoration after leaving the text field")

    def test_arrow_remains_visible_in_all_four_corners_after_clicks(self):
        with self.desktop() as (qmp, ppm, serial, _):
            clean = capture(qmp, ppm)
            move(qmp, INITIAL_POSITION, ARROW_POSITION)
            reference = self.wait_frame(qmp, ppm,
                lambda frame: self.matches_cursor(clean, frame, ARROW_POSITION, "arrow"), "the detached arrow")
            graphite_pixels = sum(color == GRAPHITE for _, _, color in self.cursor_delta(clean, reference, ARROW_POSITION))
            position = ARROW_POSITION
            for corner in CORNERS:
                with self.subTest(corner=corner):
                    move(qmp, position, corner)
                    corner_frame = self.wait_frame(qmp, ppm,
                        lambda frame: self.matches_cursor(clean, frame, corner, "arrow"), f"arrow at {corner}")
                    visible = sum(color == GRAPHITE for _, _, color in self.cursor_delta(clean, corner_frame, corner))
                    self.assertGreaterEqual(visible, graphite_pixels * 0.9)
                    after = serial.stat().st_size
                    click(qmp)
                    self.wait_serial(serial, "Clic gauche", after=after)
                    self.wait_frame(qmp, ppm, lambda frame: frame == corner_frame, f"the arrow after a click at {corner}")
                position = corner
            move(qmp, position, INITIAL_POSITION)
            self.wait_frame(qmp, ppm, lambda frame: frame == clean, "exact restoration after leaving the corners")

    def saved_language(self, qmp, ppm, serial, disk, position, clean, marker, record, previews=False):
        idle = self.wait_frame(qmp, ppm,
            lambda frame: self.matches_cursor(clean, frame, position, "arrow"), "the idle arrow")
        idle_pixels = cursor_region(idle, position)
        after = serial.stat().st_size
        key(qmp, "f1")
        seen = []
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and marker not in serial.read_bytes()[after:].decode(errors="replace"):
            frame = capture(qmp, ppm)
            crop = cursor_region(frame, position)
            if crop not in seen and self.matches_cursor(clean, frame, position, "busy"):
                seen.append(crop)
                if previews:
                    self.save_frame(frame, position, f"curseur-attente-{len(seen):02}")
            if len(seen) == 8:
                break
        self.assertGreaterEqual(len(seen), 2, f"fewer than two opaque six-blade frames at {position}")
        self.wait_serial(serial, marker, after=after)
        self.wait_frame(qmp, ppm, lambda frame: cursor_region(frame, position) == idle_pixels,
                        "the arrow restored once the language has been committed")
        saved = max(copy for slot in (0, 1) if (copy := verified_copy(disk, slot)) is not None)
        self.assertIn(b"\x02\x00\x01\x06langue\x03\x00\x00\x00" + record, saved[1])

    def test_wait_cursor_animates_while_the_real_language_is_saved(self):
        with self.desktop() as (qmp, ppm, serial, disk):
            clean = capture(qmp, ppm)
            move(qmp, INITIAL_POSITION, ARROW_POSITION)
            # Only the writable data disk is throttled, after boot. 300 IOPS allow each request
            # about 3.3 ms while making a whole native filesystem commit visible to QMP.
            command(qmp, "block_set_io_throttle", device="hd1", bps=0, bps_rd=0, bps_wr=0,
                    iops=300, iops_rd=0, iops_wr=0)
            self.saved_language(qmp, ppm, serial, disk, ARROW_POSITION, clean, "Language: English", b"en\n", previews=True)

            edge = (799, 479)
            clean_at_edge = capture(qmp, ppm)
            move(qmp, ARROW_POSITION, edge)
            self.wait_frame(qmp, ppm,
                lambda frame: self.matches_cursor(clean_at_edge, frame, edge, "arrow"), "the arrow in the bottom-right corner")
            after = serial.stat().st_size
            click(qmp)
            self.wait_serial(serial, "Left click", after=after)
            self.saved_language(qmp, ppm, serial, disk, edge, clean_at_edge, "Langue : français", b"fr\n")

    def test_failed_language_commit_restores_pointer_and_existing_scene(self):
        # The valid blank disk cannot hold the native image after installing /bin.
        with self.desktop(disk_bytes=64 * 1024) as (qmp, ppm, serial, disk):
            scene = capture(qmp, ppm)
            key(qmp, "f1")
            self.wait_serial(serial, "Impossible d’enregistrer la langue du système.")
            self.wait_frame(qmp, ppm, lambda frame: frame == scene,
                            "the original pointer and unchanged scene after a failed commit")
            self.assertNotIn("Language: English", serial.read_text(errors="replace"))
            self.assertTrue(all(verified_copy(disk, slot) is None for slot in (0, 1)))


if __name__ == "__main__":
    unittest.main()
