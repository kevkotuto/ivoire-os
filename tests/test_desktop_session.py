"""Exercise the installed ARM64 desktop and durable trash using disposable disks."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time
import unittest

from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command, connect, stats
from tests.test_desktop_install import absolute_position, reveal_dock


class DesktopSession(unittest.TestCase):
    def test_login_dock_search_and_restore(self):
        image = desktop.kernel()
        # These physical letter positions agree under AZERTY and US QWERTY.
        password = "".join(secrets.choice("cdfghjklprstuvx") for _ in range(18))
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as data, tempfile.TemporaryDirectory() as tmp:
            root, tmp = Path(data), Path(tmp)
            launcher = desktop.install(root, image)
            captures = Path(os.environ.get("IVOIRE_DESKTOP_CAPTURES", tmp))
            captures.mkdir(exist_ok=True, parents=True)

            @contextmanager
            def boot(number):
                config = json.loads((root / "machine.json").read_text())
                args = config["options"]
                args[args.index("-display")+1] = "none"
                # Exercise the installed absolute-pointer desktop on all host platforms.
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"
                log, control = tmp / f"uart{number}", tmp / f"qmp{number}"
                args[args.index("-chardev")+1] = f"file,id=uart0,path={log}"
                args += ["-qmp", f"unix:{control},server=on,wait=off"]
                cfg = root / "machine.json"
                original = cfg.read_bytes()
                cfg.write_text(json.dumps(config))
                with subprocess.Popen([sys.executable, "-B", str(launcher)]) as guest:
                    try:
                        with connect(control, guest) as link, link.makefile("rwb") as qmp:
                            json.loads(qmp.readline())
                            command(qmp, "qmp_capabilities")
                            def marker(message, previous=0):
                                timeout = time.monotonic()+50
                                while time.monotonic()<timeout and guest.poll() is None:
                                    if log.exists() and log.read_text(errors="replace").count(message)>previous:
                                        return
                                    time.sleep(.02)
                                self.fail(f"Absent: {message}; UART {log.read_text(errors='replace')[-1700:]}")
                            marker("IVOS_BOOT=normal")
                            time.sleep(.25)
                            yield qmp, marker, log
                            self.assertNotIn(password, log.read_text(errors="replace"))
                            command(qmp,"quit")
                            self.assertEqual(guest.wait(5),0)
                    finally:
                        if guest.poll() is None:
                            guest.kill()
                            guest.wait()
                        cfg.write_bytes(original)

            def snap(qmp, name):
                command(qmp,"screendump",filename=str(captures / (name+".png")),format="png")

            def visible(qmp, box):
                return region(capture(qmp,tmp / "view.ppm"),*box)

            def glyph_mask(qmp, box, color):
                # Frosted search results blend with the window underneath. Pure foreground
                # pixels identify the actual text independently of the background surface.
                pixels=visible(qmp,box)
                return bytes(pixels[i:i+3]==color for i in range(0,len(pixels),3))

            def settled(qmp):
                # The page transition serial marker precedes drawing. Wait for a stable rendered window.
                time.sleep(.20)
                last = None
                until = time.monotonic()+8
                while time.monotonic()<until:
                    frame = visible(qmp,(114,70,572,332))
                    if last == frame:
                        return
                    last = frame
                    time.sleep(.06)
                self.fail("Rendu instable")

            def click(qmp,x,y):
                if 432 <= y < 470:
                    reveal_dock(qmp, x)
                x,y = round(x*32767/799),round(y*32767/479)
                absolute_position(qmp,x,y,True)
                absolute_position(qmp,x,y,False)

            def right_click(qmp, x, y):
                absolute_position(qmp,round(x*32767/799),round(y*32767/479))
                command(qmp,"input-send-event", events=[
                    {"type":"btn","data":{"button":"right","down":down}} for down in (True, False)
                ])

            def shortcut(qmp, *codes):
                command(qmp, "input-send-event", events=[
                    {"type":"key","data":{"down":down, "key":{"type":"qcode","data":code}}}
                    for down, group in [(True, codes), (False, reversed(codes))] for code in group
                ])

            def type_word(qmp, word):
                for ch in word:
                    key(qmp,ch)
                    time.sleep(.03)

            def search(qmp, word):
                click(qmp,355,448)
                type_word(qmp,word)
                settled(qmp)

            with boot(1) as (q, marker, log):
                snap(q,"creation-compte")
                type_word(q,"test"); key(q,"ret")
                type_word(q,password); key(q,"ret")
                type_word(q,password); key(q,"ret")
                marker("DESKTOP_SESSION_OPEN")
                settled(q); snap(q,"bureau")
                # The dock and the upper wallpaper occupy visibly distinct regions.
                self.assertNotEqual(visible(q,(256,427,85,34)),visible(q,(256,360,85,34)))
                click(q,265,448); marker("DESKTOP_VIEW=files")
                settled(q); snap(q,"classeur")
                search(q,"bien"); marker("DESKTOP_VIEW=search")
                name_box=(170,163,330,29)
                document_name=glyph_mask(q,name_box,b"\xff"*3)
                self.assertTrue(any(document_name))
                key(q,"ret"); marker("DESKTOP_VIEW=preview")
                settled(q); snap(q,"apercu")
                click(q,265,448); marker("DESKTOP_VIEW=files",1)
                # Documents, Téléchargements and Bienvenue.txt are actual native tree entries.
                click(q,600,212)
                key(q,"delete")
                marker("DESKTOP_TRASHED")
                click(q,535,448); marker("DESKTOP_VIEW=bin")
                settled(q); snap(q,"bac")
                full_row = glyph_mask(q,name_box,bytes.fromhex("153254"))
                self.assertTrue(any(full_row))
                click(q,395,380); settled(q)
                key(q,"esc"); settled(q)
                self.assertEqual(full_row,glyph_mask(q,name_box,bytes.fromhex("153254")))
                search(q,"bien"); settled(q)
                self.assertNotEqual(document_name,glyph_mask(q,name_box,b"\xff"*3))

            with boot(2) as (q, marker, log):
                snap(q,"connexion")
                # The dock is unavailable until the local password is accepted.
                click(q,265,448)
                type_word(q,"incorrect"); key(q,"ret"); settled(q)
                self.assertNotIn("DESKTOP_SESSION_OPEN", log.read_text(errors="replace"))
                type_word(q,password); key(q,"ret")
                marker("DESKTOP_SESSION_OPEN")
                click(q,535,448); marker("DESKTOP_VIEW=bin"); settled(q)
                self.assertEqual(full_row,glyph_mask(q,name_box,bytes.fromhex("153254")))
                click(q,580,380); marker("DESKTOP_RESTORED"); settled(q)
                self.assertNotEqual(full_row,glyph_mask(q,name_box,bytes.fromhex("153254")))
                search(q,"bien")
                self.assertEqual(document_name,glyph_mask(q,name_box,b"\xff"*3))
                key(q,"ret"); marker("DESKTOP_VIEW=preview")
                click(q,355,448); settled(q)
                for _ in range(4): key(q,"backspace")
                settled(q)
                empty = glyph_mask(q,name_box,b"\xff"*3)
                type_word(q,"bi"); settled(q)
                first_b = glyph_mask(q,name_box,b"\xff"*3)
                # The English alias 'bin' also matches 'bi'. 'bie' uniquely matches the restored file.
                self.assertNotEqual(first_b,document_name)
                recordings = []
                for i in range(12):
                    start=time.perf_counter_ns()
                    key(q,"e" if i%2 == 0 else "backspace")
                    expected=document_name if i%2 == 0 else first_b
                    deadline=time.monotonic()+4
                    while glyph_mask(q,name_box,b"\xff"*3) != expected:
                        if time.monotonic()>deadline:
                            self.fail("La liste de recherche n’a pas rejoint le résultat de référence")
                    recordings.append(time.perf_counter_ns()-start)
                key(q,"e"); settled(q); snap(q,"recherche")
                (captures / "latence-recherche.json").write_text(json.dumps({
                    "input_to_verified_qmp_capture":stats(recordings),"samples_ns":recordings,
                    "display":"QEMU ramfb, capture QMP sur hôte","query":"bi / bie",
                    "personal_entries":3,"desktop_actions":3,"image":image.name
                },indent=2))
                self.assertNotEqual(empty,document_name)
                click(q,265,448); marker("DESKTOP_VIEW=files"); settled(q)
                click(q,600,212); shortcut(q,"ctrl","c"); marker("DESKTOP_COPY_READY")
                key(q,"delete"); marker("DESKTOP_TRASHED")
                click(q,535,448); marker("DESKTOP_VIEW=bin",1); settled(q)
                click(q,395,380); key(q,"ret"); marker("DESKTOP_PURGED")
                # Select Documents by right-click and duplicate the complete directory.
                click(q,265,448); settled(q)
                # The copied file survives permanent deletion of the original.
                shortcut(q,"ctrl","v"); marker("DESKTOP_PASTED")
                settled(q)
                right_click(q,329,212); settled(q); snap(q,"menu-contextuel")
                click(q,365,212+6+4*26+12); marker("DESKTOP_DUPLICATED")
                # Select the duplicate and copy it inside Documents from the keyboard.
                click(q,465,212); shortcut(q,"ctrl","c"); marker("DESKTOP_COPY_READY",1)
                click(q,329,212); key(q,"ret"); settled(q)
                shortcut(q,"ctrl","v"); marker("DESKTOP_PASTED",1)
                # Cut and paste inside Téléchargements, then inspect the session clipboard.
                click(q,329,212); shortcut(q,"ctrl","x"); marker("DESKTOP_CUT_READY")
                key(q,"esc"); click(q,600,212); key(q,"ret"); settled(q)
                shortcut(q,"ctrl","v"); marker("DESKTOP_PASTED",2)
                shortcut(q,"meta_l","v"); marker("DESKTOP_VIEW=clipboard")
                settled(q); snap(q,"presse-papiers"); key(q,"esc")
                # Escape closes an open menu without navigating away from the folder.
                right_click(q,329,212); settled(q); key(q,"esc"); settled(q)
                right_click(q,329,212); click(q,365,212+6+2*26+12)
                marker("DESKTOP_VIEW=preview",1)
                click(q,445,448); marker("DESKTOP_VIEW=settings")
            self.assertNotIn(password.encode(),(root / "data.img").read_bytes())
