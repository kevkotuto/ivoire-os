"""Capture the guest's VirtIO TX stream, never the host's microphone or speakers."""
from array import array
import io
import math
import struct
from pathlib import Path
import shutil
import sys
import tempfile
import time
import unittest
import wave

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_display import tablet
from tests.test_desktop_install import absolute_position
from tools import desktop, media_preview
from tools.arm64 import ROOT
from tools.bench_desktop import key


def sound_device(config):
    tablet(config)
    args = config["options"]
    # Replace even an installed CoreAudio default for this headless boot.
    for i in range(len(args) - 2, -1, -1):
        if args[i] == "-audiodev" or (args[i] == "-device" and
                                     args[i+1].startswith("virtio-sound-device")):
            del args[i:i+2]
    args += ["-audiodev", "wav,id=snd,path=output.wav",
             "-device", "virtio-sound-device,audiodev=snd,streams=1"]


@unittest.skipUnless(shutil.which("ffmpeg") and shutil.which("ffprobe"), "FFmpeg needed for import")
class DesktopAudio(unittest.TestCase):
    def test_wav_preview_reaches_both_virtio_output_channels(self):
        image = desktop.kernel(scale=3)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp)
            sound = folder / "a.wav"
            rate = 44100
            tones = (440, 660)
            samples = array("h", (round(8000 * math.sin(math.tau * f * i / rate))
                                  for i in range(rate) for f in tones))
            if sys.byteorder != "little":
                samples.byteswap()
            with wave.open(str(sound), "wb") as wav:
                wav.setparams((2, 2, rate, 0, "NONE", ""))
                wav.writeframes(samples.tobytes())
            media_preview.create_disk(folder / "data.img", [sound])
            launcher = desktop.install(folder, image, graphics="virtio-gpu")
            with run_guest(launcher, sound_device) as (q, serial, guest):
                enroll(q)
                wait_for(serial, OPEN, guest)
                time.sleep(.8)
                for down in (True, False):
                    absolute_position(q, round(444*32767/1199), round(690*32767/719), down)
                wait_for(serial, b"DESKTOP_VIEW=files", guest)
                # The two home directories sort before a.wav.
                for code in ("right", "right", "spc"):
                    key(q, code)
                    time.sleep(.25)
                wait_for(serial, b"IVOS_AUDIO_PLAY", guest)
                wait_for(serial, b"IVOS_AUDIO_DONE", guest)
                self.assertNotIn(b"IVOS_AUDIO_ERROR", serial.read_bytes())

            # QEMU can leave both RIFF lengths at zero when the VM exits.
            # Accept only that placeholder on a complete PCM frame boundary.
            capture = bytearray((folder / "output.wav").read_bytes())
            if capture[4:8] == capture[40:44] == bytes(4):
                self.assertEqual(capture[36:40], b"data")
                self.assertEqual((len(capture) - 44) % 4, 0)
                struct.pack_into("<I", capture, 4, len(capture) - 8)
                struct.pack_into("<I", capture, 40, len(capture) - 44)
            with wave.open(io.BytesIO(capture), "rb") as wav:
                self.assertEqual(wav.getframerate(), rate)
                self.assertEqual((wav.getnchannels(), wav.getsampwidth()), (2, 2))
                recorded = array("h", wav.readframes(wav.getnframes()))
                if sys.byteorder != "little":
                    recorded.byteswap()
            for channel, frequency in enumerate(tones):
                armed = False
                cycles = 0
                for sample in recorded[channel::2]:
                    if sample < -500:
                        armed = True
                    elif sample > 500 and armed:
                        cycles += 1
                        armed = False
                self.assertAlmostEqual(cycles, frequency, delta=frequency * .08)
