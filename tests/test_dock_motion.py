"""Sample one opaque settings-icon texel through QMP across all four native animation frames."""
from pathlib import Path
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import physical_word


def settings_probe():
    # Pick an opaque texel with four distinct RGB values directly from the dock artwork.
    data = (ROOT / "kernel/assets/dock/gallery.rle").read_bytes()
    frames = []
    for i in range(8,12):
        start = 80 + int.from_bytes(data[4*i:4*i+4], "little")
        end = 80 + int.from_bytes(data[4*i+4:4*i+8], "little")
        frame = data[start:end]
        frames.append(b"".join(frame[index*4:index*4+4] * n
                               for n,index in zip(frame[256::2],frame[257::2])))
    for px in range(52*52):
        colors = [frame[px*4:px*4+4] for frame in frames]
        if len(set(colors)) == 4 and all(c[3] == 255 for c in colors):
            return px % 52, px // 52, [int.from_bytes(c[:3],"big") for c in colors]
    raise ValueError("settings icon lacks a distinct four-phase texel")


class DockMotion(unittest.TestCase):
    def test_hover_and_return_to_rest(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as tmp:
            launcher = desktop.install(Path(tmp),image,graphics="virtio-gpu")
            def tablet(cfg):
                args = cfg["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"
            with run_guest(launcher,tablet) as (q,serial,guest):
                def move(x,y,down=None):
                    absolute_position(q,round(x*32767/1199),round(y*32767/719),down)
                enroll(q)
                wait_for(serial,OPEN,guest)
                dx,dy,colors = settings_probe()
                base = physical_word(q, ELF(image).symbols["RAMFB_PHYSICAL_BASE"]-KERNEL_BASE,"g")
                # 1200×720 logical workspace, 2 px per logical unit, 52 px sprite.
                target = base + 4*((666*2+dy)*2400 + 639*2+dx)
                def pixel():
                    return physical_word(q,target,"w") & 0xffffff

                def cycle():
                    deadline=time.monotonic()+2
                    while pixel()!=colors[0] and time.monotonic()<deadline:
                        time.sleep(.005)
                    self.assertEqual(pixel(),colors[0])
                    # Aim at the caption: cursor and sampled icon do not overlap.
                    samples=[0]
                    move(657,701)
                    deadline=time.monotonic()+1.5
                    while time.monotonic()<deadline:
                        color=pixel()
                        if color in colors:
                            p=colors.index(color)
                            if not samples or samples[-1]!=p:
                                samples.append(p)
                    self.assertEqual(samples,[0,1,2,3,2,1,0])
                    self.assertEqual(pixel(),colors[0])

                move(205,170)
                cycle()
                move(455,688,True)
                move(455,688,False)
                wait_for(serial,b"DESKTOP_VIEW=files",guest)
                move(650,719)
                # Complete the separate window-focus and shelf-reveal presentations.
                time.sleep(.35)
                cycle()
