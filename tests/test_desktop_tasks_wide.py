"""Check real sleeping user processes, sampling and native charts at 1200×720."""
from pathlib import Path
import os
import struct
import tempfile
import time
import unittest

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tests.test_desktop_performance import press_shortcut
from tests.test_lecture import fixture_disk
from tools import desktop
from tools.arm64 import ROOT
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import capture, key
from tools.bench_raspi4 import command


class WideTasks(unittest.TestCase):
    def test_processes_and_measured_history(self):
        with tempfile.TemporaryDirectory(dir=ROOT/"build") as tmp:
            folder=Path(tmp)
            launcher=desktop.install(folder,desktop.kernel(scale=3))
            sleeper=(ROOT/"build/user/sleep_long.elf").read_bytes()
            fixture_disk(folder/"data.img",{"apps":{"repos":{"1.0.0":{"app.ivo":sleeper}}}})
            def tablet(config):
                args=config["options"]
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")]="virtio-tablet-device"
            address,size,_,_=ELF(folder/"kernel.elf").symbol_records["IVOS_TASKS_V1"]
            self.assertEqual(size,96)
            with run_guest(launcher,tablet) as (q,serial,guest):
                def telemetry():
                    path=folder/"task_snapshot.bin"
                    command(q,"pmemsave",val=address-KERNEL_BASE,size=size,filename=str(path))
                    magic,version,slots,begin,ms,states,end=struct.unpack("<4sHHQQ64sQ",path.read_bytes())
                    self.assertEqual((magic,version,slots),(b"IVTP",1,64))
                    if begin != end or not begin or begin & 1:
                        return None
                    self.assertLessEqual(max(states),4)
                    return begin,ms,states

                def click(x,y):
                    for down in (True,False):
                        absolute_position(q,round(x*32767/1199),round(y*32767/719),down)
                def shot():
                    return capture(q,folder/"view.ppm")
                def area(frame,x,y,w,h):
                    data,width=frame
                    self.assertEqual(width,2400)
                    return b"".join(data[(row*width+x*2)*3:(row*width+(x+w)*2)*3]
                                    for row in range(y*2,(y+h)*2))
                def wait_until(check, msg, interval=.15):
                    limit=time.monotonic()+18
                    while time.monotonic()<limit:
                        if check():
                            return
                        time.sleep(interval)
                    self.fail(msg)
                wait_for(serial,b"IVOS_BOOT=normal",guest)
                enroll(q)
                wait_for(serial,OPEN,guest)
                initial=telemetry()
                self.assertIsNotNone(initial)
                key(q,"f4")
                for code in "repos":
                    key(q,code)
                for i in range(9):
                    key(q,"ret")
                    wait_until(lambda: serial.read_bytes().count(b"DESKTOP_APP_LAUNCHED")>i,"sleeper did not start")
                # The desktop monitor has not been opened. The passive telemetry nevertheless
                # publishes the real user sleepers without starting a polling task of its own.
                def sleepers_published():
                    sample=telemetry()
                    return sample and sample[0]>initial[0] and sample[1]>initial[1] and sample[2].count(4)>=9
                wait_until(sleepers_published,"the read-only ABI did not publish real sleeping tasks")
                press_shortcut(q,"ctrl","shift","esc")
                wait_for(serial,b"DESKTOP_VIEW=tasks",guest)
                press_shortcut(q,"ctrl","ret")
                # Boot services plus the 9 EL0 sleepers are real scheduler entries.
                ink=bytes.fromhex("153254")
                wait_until(lambda: area(shot(),394,126+27*8,90,23).count(ink)>12,"ninth live process is missing")
                # The ninth row must also survive the transition from the maximized
                # native surface to the borderless fullscreen layout.
                key(q,"f11")
                wait_until(lambda: area(shot(),394,126+27*8,90,23).count(ink)>12,"fullscreen lost the ninth process")
                if directory:=os.environ.get("IVOS_MONITOR_CAPTURES"):
                    Path(directory).mkdir(parents=True,exist_ok=True)
                    command(q,"screendump",filename=str(Path(directory)/"processus-large.png"),format="png")
                click(222,61)
                wait_for(serial,b"DESKTOP_TASK_PERFORMANCE",guest)
                click(432,118)
                green=bytes.fromhex("0e7164")
                def graph_width():
                    data=area(shot(),25,204,1150,436)
                    # Count pixels on a flat RAM trace; memory is sampled, never prefilled.
                    return data.count(green)
                wait_until(lambda: graph_width()>40,"no RAM samples in the fullscreen graph")
                before=graph_width()
                press_shortcut(q,"ctrl","t")
                wait_for(serial,b"DESKTOP_VIEW=terminal",guest)
                time.sleep(4)
                press_shortcut(q,"ctrl","shift","esc")
                wait_until(lambda: graph_width()>before+80,"timeline did not include seconds spent behind Terminal")
                if directory:
                    command(q,"screendump",filename=str(Path(directory)/"performances-large.png"),format="png")
                click(1050,118)
                wait_until(lambda: bytes.fromhex("136e9c") in area(shot(),1000,204,174,436),
                           "the network card did not select a measured chart")
