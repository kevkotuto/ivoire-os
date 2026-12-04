"""Inspect all network pages and apply actual preferences from the graphical desktop."""

import ipaddress
import os
import tempfile
import time
import unittest
from pathlib import Path

from tests.test_desktop_auth import OPEN, enroll, run_guest, wait_for
from tests.test_desktop_install import absolute_position
from tools import desktop
from tools.arm64 import ROOT
from tools.bench_desktop import capture, key, region
from tools.bench_raspi4 import command


class NetworkSettings(unittest.TestCase):
    def test_network_pages_and_persistent_http_proxy(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temporary:
            folder = Path(temporary)
            launcher = desktop.install(folder, desktop.kernel(scale=2))

            def tablet(config):
                args = config["options"]
                args.extend(
                    [
                        "-netdev",
                        "user,id=net1,restrict=on",
                        "-device",
                        "virtio-net-device,netdev=net1,mac=52:54:00:13:57:98",
                    ]
                )
                if "virtio-mouse-device" in args:
                    args[args.index("virtio-mouse-device")] = "virtio-tablet-device"

            def click(q, x, y):
                for down in (True, False):
                    absolute_position(
                        q, round(x * 32767 / 799), round(y * 32767 / 479), down
                    )
                time.sleep(0.09)

            def snap(q, name):
                time.sleep(0.15)
                if dest := os.environ.get("IVOIRE_DESKTOP_CAPTURES"):
                    path = Path(dest)
                    path.mkdir(parents=True, exist_ok=True)
                    command(
                        q,
                        "screendump",
                        filename=str(path / (name + ".png")),
                        format="png",
                    )
                return capture(q, folder / "view.ppm")

            with run_guest(launcher, tablet) as (q, serial, guest):
                enroll(q)
                wait_for(serial, OPEN, guest)
                click(q, 709, 449)
                click(q, 663, 341)
                wait_for(serial, b"DESKTOP_VIEW=settings", guest)
                click(q, 149, 350)
                snap(q, "reseau")
                groups = (
                    ("wan", "ethernet", "wlan24", "wlan5"),
                    ("ipv4", "ipv6", "dns", "proxy", "vpn"),
                    ("priorite", "agregation", "pont", "partage"),
                )
                details = []
                for group, topics in enumerate(groups):
                    click(q, 356 + group * 135, 196)
                    for i, topic in enumerate(topics):
                        click(q, 406, 236 + i * 38)
                        details.append(region(snap(q, topic), 301, 126, 299, 48))
                        click(q, 647, 143)
                self.assertEqual(len(set(details)), sum(map(len, groups)))
                click(q, 486, 196)
                click(q, 406, 350)
                click(q, 384, 358)
                snap(q, "proxy-edition")
                key(q, "f2")  # EN QWERTY for numeric punctuation.

                def type_value(value):
                    for char in value:
                        if char == ":":
                            command(
                                q,
                                "input-send-event",
                                events=[
                                    {
                                        "type": "key",
                                        "data": {
                                            "down": down,
                                            "key": {"type": "qcode", "data": code},
                                        },
                                    }
                                    for code, down in (
                                        ("shift", True),
                                        ("semicolon", True),
                                        ("semicolon", False),
                                        ("shift", False),
                                    )
                                ],
                            )
                        else:
                            key(q, {".": "dot", "/": "slash"}.get(char, char))
                        time.sleep(0.06)

                type_value("10.0.2.2:8080")
                snap(q, "proxy-saisie")
                click(q, 380, 359)
                snap(q, "proxy-enregistre")
                click(q, 625, 196)
                click(q, 406, 236)
                click(q, 384, 358)
                click(q, 586, 358)
                snap(q, "priorite-eth1")
                click(q, 486, 196)
                click(q, 406, 312)
                click(q, 384, 358)
                type_value("10.0.2.3")
                click(q, 384, 358)
                snap(q, "dns-manuel-dhcp")
                click(q, 486, 196)
                click(q, 406, 236)
                click(q, 589, 358)
                for i, value in enumerate(["10.0.2.25/24", "10.0.2.2", "10.0.2.3"]):
                    click(q, 500, 236 + i * 39)
                    type_value(value)
                click(q, 384, 358)
                snap(q, "ipv4-statique")
                click(q, 486, 196)
                click(q, 406, 274)
                before6 = snap(q, "ipv6-automatique")
                click(q, 588, 357)
                address6 = "2001:db8:face:beef::29"
                gateway6 = "fe80::13"
                for i, value in enumerate((address6 + "/64", gateway6)):
                    click(q, 500, 236 + i * 39)
                    type_value(value)
                click(q, 384, 358)
                time.sleep(1.4)  # Allow the stack to finish duplicate-address detection.
                after6 = snap(q, "ipv6-statique")
                self.assertNotEqual(
                    region(before6, 307, 223, 375, 106),
                    region(after6, 307, 223, 375, 106),
                )
                persisted = (folder / "data.img").read_bytes()
                self.assertTrue(ipaddress.IPv6Address(address6).packed in persisted)
                self.assertTrue(ipaddress.IPv6Address(gateway6).packed in persisted)
                click(q, 384, 358)
                automatic = snap(q, "ipv6-retour-auto")
                # First-line method text, independent of the asynchronously acquired prefix.
                self.assertEqual(
                    region(before6, 305, 222, 182, 13),
                    region(automatic, 305, 222, 182, 13),
                )
            disk = (folder / "data.img").read_bytes()
            for record in [
                b"10.0.2.2:8080",
                bytes.fromhex("525400135798"),
                b"IVN1" + bytes([1, 24, 10, 0, 2, 25, 10, 0, 2, 2, 10, 0, 2, 3]),
            ]:
                self.assertTrue(record in disk, record.hex())
