"""Verify IPv6 addresses and routing by exchanging checksummed Ethernet frames on loopback."""
import ipaddress
from pathlib import Path
import socket
import struct
import tempfile
import time
import unittest

from tests.test_desktop_auth import run_guest, wait_for
from tests.test_desktop_network import Peer, ROUTER_MAC
from tests.test_lecture import fixture_disk
from tools import desktop
from tools.arm64 import ROOT


def ip(value):
    return ipaddress.IPv6Address(value).packed


ALL = ip("ff02::1")
ROUTER6 = ip("fe80::1")
REMOTE = ip("2001:db8:42::1")
PREFIX = ip("2001:db8:7::")
STATIC6 = ip("fd02:1::72")
DUP = ip("2001:db8:33::")


def checksum(data):
    if len(data) % 2:
        data += b"\0"
    total = sum(struct.unpack(f"!{len(data)//2}H", data))
    while total >> 16:
        total = (total >> 16) + (total & 65535)
    return 65535 - total


def packet(mac, src, dst, payload, hop=255):
    pseudo = src + dst + struct.pack("!I3xB", len(payload), 58)
    message = payload[:2] + struct.pack("!H", checksum(pseudo + payload)) + payload[4:]
    return mac + ROUTER_MAC + b"\x86\xdd" + struct.pack("!IHBB", 6 << 28, len(message), 58, hop) + src + dst + message


def advert(prefix=PREFIX, preferred=120):
    option = struct.pack("!BBBBIII16s", 3, 4, 64, 192, 180, preferred, 0, prefix)
    return struct.pack("!BBHBBHII", 134, 0, 0, 64, 0, 240, 0, 0) + b"\1\1" + ROUTER_MAC + option


class DesktopIPv6(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = desktop.kernel(scale=1)

    def exercise(self, manual):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            folder = Path(temp)
            launcher = desktop.install(folder, self.image)
            if manual:
                fixture_disk(folder/"data.img", {"etc": {"ipv6.conf": b"IV61\1\x40"+STATIC6+ROUTER6}})
            sock.bind(("127.0.0.1", 0))
            sock.settimeout(.12)

            def isolated(config):
                args = config["options"]
                args[args.index("-netdev") + 1] = f"socket,id=net0,udp=127.0.0.1:{sock.getsockname()[1]},localaddr=127.0.0.1:0"
            with run_guest(launcher, isolated) as (_, serial, guest):
                wait_for(serial, b"IVOS_BOOT=normal", guest)
                peer = Peer(sock)
                addr = mac = sender = link = None
                dad, replies = set(), set()
                solicitations = 0
                defended = conflict = False
                conflict_at = None
                probes = 0
                ready = time.monotonic()
                timeout = ready + 18
                while time.monotonic() < timeout:
                    if {link, addr}.issubset(replies) and defended and (manual or (conflict and time.monotonic()-conflict_at>2.0)):
                        break
                    now = time.monotonic()
                    if addr and addr in dad and now >= ready and sender:
                        ready = now + .25
                        for source, destination in ((ROUTER6, link), (REMOTE, addr)):
                            msg = struct.pack("!BBHHH", 128, 0, 0, 17, 29) + b"ivOS dual-stack test"
                            sock.sendto(packet(mac, source, destination, msg), sender)
                        # Another machine proposes our already assigned link-local address.
                        group = bytes.fromhex("ff0200000000000000000001ff") + link[-3:]
                        solicit = bytes.fromhex("8700000000000000") + link
                        sock.sendto(packet(b"\x33\x33"+group[-4:], bytes(16), group, solicit), sender)
                        if not manual and addr in replies:
                            sock.sendto(packet(b"\x33\x33\0\0\0\1", ROUTER6, ALL, advert(DUP)), sender)
                        if conflict:
                            duplicate = DUP[:8]+iid
                            msg = struct.pack("!BBHHH",128,0,0,17,29)+b"ivOS dual-stack test"
                            sock.sendto(packet(mac,REMOTE,duplicate,msg),sender)
                        probes += 1
                    try:
                        frame, sender = sock.recvfrom(4096)
                    except TimeoutError:
                        continue
                    if frame[12:14] != b"\x86\xdd":
                        result = peer.reply(frame)
                        if result:
                            sock.sendto(result, sender)
                        continue
                    mac = frame[6:12]
                    iid = bytes([mac[0]^2]) + mac[1:3] + b"\xff\xfe" + mac[3:]
                    link, addr = ip("fe80::")[:8] + iid, STATIC6 if manual else PREFIX[:8] + iid
                    length = struct.unpack_from("!H",frame,18)[0]
                    src, dest, message = frame[22:38], frame[38:54], frame[54:54+length]
                    self.assertEqual(checksum(src+dest+struct.pack("!I3xB",length,58)+message), 0)
                    if message[0] == 133:
                        solicitations += 1
                        self.assertEqual((src, dest, frame[21]), (link, ip("ff02::2"), 255))
                        if not manual:
                            # An off-link hop limit must not install this unrelated prefix.
                            sock.sendto(packet(b"\x33\x33\0\0\0\1", ROUTER6, ALL, advert(ip("2001:db8:dead::")),64),sender)
                            sock.sendto(packet(b"\x33\x33\0\0\0\1", ROUTER6, ALL, advert()),sender)
                    elif message[0] == 135:
                        target = message[8:24]
                        if src == bytes(16):
                            dad.add(target)
                            if target == DUP[:8] + iid:
                                msg = b"\x88\0\0\0\x20\0\0\0"+target+b"\2\1"+ROUTER_MAC
                                sock.sendto(packet(b"\x33\x33\0\0\0\1", target, ALL, msg),sender)
                                if not conflict:
                                    conflict_at=time.monotonic()
                                conflict = True
                        elif target == ROUTER6:
                            msg = b"\x88\0\0\0\xe0\0\0\0"+ROUTER6+b"\2\1"+ROUTER_MAC
                            sock.sendto(packet(mac, ROUTER6, src, msg),sender)
                    elif message[0] == 136 and dest == ALL and message[8:24] == link:
                        defended = True
                    elif message[0] == 129:
                        self.assertEqual(frame[:6], ROUTER_MAC)
                        self.assertEqual(message[4:],struct.pack("!HH",17,29)+b"ivOS dual-stack test")
                        self.assertEqual(dest,ROUTER6 if src==link else REMOTE)
                        replies.add(src)
                self.assertIn(1, peer.dhcp)
                self.assertIn(3, peer.dhcp)
                self.assertEqual(solicitations>0, not manual)
                self.assertTrue({link,addr}.issubset(dad), (dad,serial.read_bytes()[-500:]))
                self.assertEqual(replies,{link,addr},(dad, probes, serial.read_bytes()[-600:]))
                self.assertTrue(defended)
                self.assertNotIn(ip("2001:db8:dead::")[:8]+iid,dad)
                if not manual:
                    self.assertTrue(conflict)

    def test_auto_and_manual(self):
        for manual in (False,True):
            with self.subTest(manual=manual):
                self.exercise(manual)
