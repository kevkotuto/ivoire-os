"""Sample the visible RAMFB while the guest composes real drag frames at 2400×1440."""
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tools import desktop
from tools.arm64 import ROOT
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import capture, physical_word, region
from tools.bench_raspi4 import command


class CursorDuringDrag(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = desktop.kernel(scale=3)

    def test_pointer_remains_on_scanout_while_dragging_and_coalescing(self):
        for graphics in ("ramfb","virtio-gpu"):
            with self.subTest(graphics=graphics):
                self.exercise(graphics)

    def exercise(self,graphics):
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as tmp:
            folder=Path(tmp)
            launcher=desktop.install(folder,self.image,graphics=graphics)
            def tablet(config):
                args=config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")]="virtio-tablet-device"
            with run_guest(launcher,tablet) as (q,log,guest):
                enroll(q)
                wait_for(log,OPEN,guest)
                press_shortcut(q,"ctrl","t")
                wait_for(log,b"DESKTOP_VIEW=terminal",guest)
                def move(x,y,down=None):
                    absolute_position(q,round(x*32767/1199),round(y*32767/719),down)
                symbol=ELF(folder/"kernel.elf").symbols["RAMFB_PHYSICAL_BASE"]-KERNEL_BASE
                base=physical_word(q,symbol,"g")
                x1,x2,y=600,710,204
                move(x1,y)
                ink = bytes.fromhex("666970")
                deadline = time.monotonic() + 5
                while True:
                    img = capture(q, folder / "screen.ppm")
                    self.assertEqual(img[1], 2400)
                    if ink in region(img, x1 + 5, y + 5, 1, 1):
                        break
                    self.assertLess(time.monotonic(), deadline, "Arrow not presented over title bar")
                    time.sleep(.04)
                # The new 20% larger arrow extends beyond the old 18 logical pixels.
                self.assertIn(ink,region(img,x1+5,y+17,4,2))
                self.assertIn(ink,region(img,x1+16,y+8,2,2))
                def sampled(color):
                    if graphics == "virtio-gpu":
                        # The VirtIO resource has separate backing and scanout.
                        # Read the presented image, rather than its guest memory.
                        pixels,width=capture(q,folder/"cursor.ppm")
                        return tuple(pixels[i:i+3] == color for i in
                                     (3*((2*y+10)*width+2*x+10) for x in (x1,x2)))
                    # Read both candidate locations in one QMP call. The VM may still
                    # be drawing, and the cursor can legitimately be at either endpoint.
                    start=2*x1+10
                    end=2*x2+11
                    pos=base+4*((2*y+10)*2400+start)
                    path=folder/"scan.bin"
                    command(q,"pmemsave",val=pos,size=(end-start)*4,filename=str(path))
                    row=path.read_bytes()
                    return tuple(int.from_bytes(row[i:i+4],"little")==int.from_bytes(color, "big") for i in (0,len(row)-4))
                # At offset (5,5), the arrow has graphite ink and the closed
                # hand has a white palm. The title bar underneath is blue.
                palm = b"\xff" * 3
                self.assertEqual(sampled(ink), (True, False))
                self.assertEqual(sampled(palm), (False, False))
                move(x1, y, True)
                deadline = time.monotonic() + 3
                while sampled(palm) != (True, False):
                    self.assertLess(time.monotonic(), deadline, "Missing grab cursor on press")
                samples=0
                for i in range(14):
                    x=x2 if i%2==0 else x1
                    move(x,y)
                    deadline=time.monotonic()+2
                    while True:
                        visible=sampled(palm)
                        self.assertTrue(any(visible), f"Cursor absent on scanout during drag {i}")
                        samples+=1
                        if visible[x==x2]: break
                        self.assertLess(time.monotonic(),deadline,"Drag frame never reached scanout")
                self.assertGreaterEqual(samples,14)
                # Burst reports without waiting for each individual frame.
                # Each report occupies three descriptors (X, Y and SYN).
                # Keep the burst within the 64-entry virtio input ring, then
                # verify the pressed and released states independently.
                for x in [x2, x1] * 9 + [x2]:
                    move(x, y)
                deadline = time.monotonic() + 3
                while sampled(palm) != (False, True):
                    self.assertLess(time.monotonic(), deadline, "Final drag frame lost after burst")
                move(x2, y, False)
                deadline = time.monotonic() + 3
                while sampled(ink) != (False, True):
                    self.assertLess(time.monotonic(), deadline, "Arrow not restored after release")
                end=capture(q,folder/"screen.ppm")
                # Moving the terminal exposes the wallpaper near its old left edge.
                self.assertNotEqual(region(img,400,270,10,24),region(end,400,270,10,24))
