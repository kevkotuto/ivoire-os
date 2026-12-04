"""Time input to VirtIO-GPU FLUSH completion and verify each result with an independent screendump."""
import argparse
import json
from pathlib import Path
import tempfile
import time

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, region
from tools.bench_raspi4 import stats, command


def run(image, samples):
    with tempfile.TemporaryDirectory(dir=ROOT/"build") as tmp:
        folder=Path(tmp)
        launcher=desktop.install(folder,image,graphics="virtio-gpu")
        def tablet(cfg):
            args=cfg["options"]
            if "virtio-mouse-device" in args:
                args[args.index("virtio-mouse-device")]="virtio-tablet-device"
        with run_guest(launcher,tablet) as (q,serial,guest):
            def move(x,y,down=None):
                absolute_position(q,round(x*32767/1199),round(y*32767/719),down)
            def shot():
                return capture(q,folder/"drag.ppm")
            enroll(q)
            wait_for(serial,OPEN,guest)
            move(455,688,True); move(455,688,False)
            wait_for(serial,b"DESKTOP_VIEW=files",guest)
            move(832,201)
            time.sleep(.3)
            # This patch is under the body on the left, and exposed wallpaper on the right.
            # Also cover the rail and both rounded footprints. Keeping the clock out
            # of the reference avoids a minute turnover invalidating the comparison.
            box=(241,175,795,405)
            origin=region(shot(),*box)
            move(832,201,True)
            move(932,217)
            time.sleep(.35)
            displaced=region(shot(),*box)
            if origin==displaced:
                raise ValueError("title drag did not move the window")
            # The used-ring index advances after the actual VirtIO TRANSFER and FLUSH.
            # QMP screendump still checks both positions, outside the timed interval.
            devices=command(q,"x-query-virtio")
            path=next(d["path"] for d in devices if "gpu" in d["name"])
            def index():
                return command(q,"x-query-virtio-queue-status",path=path,queue=0)["used-idx"]
            times=[]
            for i in range(samples+2):
                right=i%2 != 0
                before=index()
                start=time.perf_counter_ns()
                move(932 if right else 832,217 if right else 201)
                while ((index()-before)&65535) < 2:
                    if time.perf_counter_ns()-start > 4_000_000_000:
                        raise TimeoutError("scanout never displayed the destination")
                elapsed=time.perf_counter_ns()-start
                if region(shot(),*box)!=(displaced if right else origin):
                    raise AssertionError("GPU fence completed without matching window pixels")
                if i>=2: times.append(elapsed)
            move(832,201,False)
            return stats(times)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("kernel",type=Path)
    p.add_argument("--samples",type=int,default=12)
    args=p.parse_args()
    print(json.dumps(run(args.kernel.resolve(),args.samples)))
