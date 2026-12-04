"""Offline Ethernet peer checks ivOS DHCP, routed DNS and persistent manual IPv4."""
from pathlib import Path
import socket
import struct
import tempfile
import threading
import unittest

from tests.test_desktop_auth import run_guest, wait_for
from tools import desktop
from tools.arm64 import ROOT, build, rust_tools

ROUTER_MAC = bytes.fromhex("020000000001")
ROUTER = bytes([192, 0, 2, 1])
LEASE = bytes([192, 0, 2, 19])
STATIC = bytes([192, 0, 2, 41])
DNS = bytes([203, 0, 113, 53])
ALTERNATE_DNS = bytes([198, 51, 100, 53])
ANSWER = bytes([192, 0, 2, 90])


def udp(src, dest, sport, dport, data):
    packet = struct.pack("!HHHH", sport, dport, len(data) + 8, 0) + data
    header = struct.pack("!BBHHHBBH4s4s", 0x45, 0, len(packet) + 20, 1, 0, 64, 17, 0, src, dest)
    checksum = sum(struct.unpack("!10H", header))
    while checksum >> 16:
        checksum = (checksum >> 16) + (checksum & 65535)
    return header[:10] + struct.pack("!H", ~checksum & 65535) + header[12:] + packet


class Peer:
    def __init__(self, connection):
        self.socket = connection
        self.stopped = threading.Event()
        self.dhcp = []
        self.dns_clients = []

    def serve(self):
        self.socket.settimeout(.1)
        while not self.stopped.is_set():
            try:
                frame, sender = self.socket.recvfrom(4096)
            except TimeoutError:
                continue
            response = self.reply(frame)
            if response:
                self.socket.sendto(response, sender)

    def reply(self, frame):
        client = frame[6:12]
        ether = client + ROUTER_MAC
        if frame[12:14] == b"\x08\x06":
            if frame[20:22] == b"\0\1" and frame[38:42] == ROUTER:
                return ether + frame[12:20] + b"\0\2" + ROUTER_MAC + ROUTER + client + frame[28:32]
            return
        if frame[12:14] != b"\x08\0" or frame[23] != 17:
            return
        start = 14 + (frame[14] & 15) * 4
        sport, dport = struct.unpack_from("!HH", frame, start)
        data = frame[start + 8:]
        if (sport, dport) == (68, 67):
            options = {}
            cursor = 240
            while cursor < len(data) and data[cursor] != 255:
                if data[cursor] == 0:
                    cursor += 1
                    continue
                code, length = data[cursor:cursor+2]
                options[code] = data[cursor+2:cursor+2+length]
                cursor += 2 + length
            message = options.get(53)
            if message not in (b"\1", b"\3"):
                return
            self.dhcp.append(message[0])
            reply = bytearray(240)
            reply[:4] = b"\2\1\6\0"
            reply[4:8] = data[4:8]
            reply[16:20] = LEASE
            reply[20:24] = ROUTER
            reply[28:34] = client
            reply[236:240] = data[236:240]
            reply.extend(b"\x35\1" + (b"\2" if message == b"\1" else b"\5"))
            reply.extend(b"\x36\4" + ROUTER + b"\1\4\xff\xff\xff\0\3\4" + ROUTER +
                         b"\6\4" + DNS + b"\x33\4" + struct.pack("!I", 300) + b"\xff")
            return b"\xff" * 6 + ROUTER_MAC + b"\x08\0" + udp(ROUTER, b"\xff"*4, 67, 68, reply)
        if dport == 53 and frame[:6] == ROUTER_MAC and frame[30:34] in (DNS, ALTERNATE_DNS):
            question = b"\4peer\4ivos\4test\0\0\1\0\1"
            ipv6_question = question[:-4] + bytes.fromhex("001c0001")
            if data[12:] == ipv6_question:
                answer6 = bytes.fromhex("20010db800000000000000000000005a")
                response = (data[:2] + bytes.fromhex("81800001000100000000") + ipv6_question +
                            bytes.fromhex("c00c001c00010000003c0010") + answer6)
                return ether + b"\x08\0" + udp(frame[30:34], frame[26:30], 53, sport, response)
            if data[12:] != question:
                return
            ip = frame[26:30]
            self.dns_clients.append((ip, frame[30:34]))
            response = (data[:2] + bytes.fromhex("81800001000100000000") + question +
                        bytes.fromhex("c00c000100010000003c0004") + ANSWER)
            return ether + b"\x08\0" + udp(frame[30:34], ip, 53, sport, response)


class DesktopNetwork(unittest.TestCase):
    def test_lease_and_manual_routed_dns_after_reboot(self):
        image = build("release", "server", rust_tools(), extra=("desktop-session", "test-desktop-network"))[0]
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as temp, socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.bind(("127.0.0.1", 0))
            peer = Peer(sock)
            server = threading.Thread(target=peer.serve)
            server.start()
            try:
                launcher = desktop.install(Path(temp), image)
                original = (Path(temp) / "machine.json").read_text()
                def isolated(config):
                    options = config["options"]
                    options[options.index("-netdev") + 1] = f"socket,id=net0,udp=127.0.0.1:{sock.getsockname()[1]},localaddr=127.0.0.1:0"
                for boot in (1, 2):
                    (Path(temp) / "machine.json").write_text(original)
                    with run_guest(launcher, isolated) as (_, serial, guest):
                        try:
                            wait_for(serial, b"TEST_IPV4_STATIC_DNS", guest)
                        except AssertionError as error:
                            raise AssertionError(f"boot {boot}, DHCP {peer.dhcp}, DNS {peer.dns_clients}: {error}") from error
                        self.assertIn(b"TEST_IPV4_DHCP_DNS", serial.read_bytes())
                        self.assertIn(b"TEST_DNS_AAAA_OK", serial.read_bytes())
                        self.assertEqual(b"TEST_IPV4_RESTORED_STATIC" in serial.read_bytes(), boot == 2)
                self.assertEqual(peer.dhcp, [1, 3, 1, 3])
                self.assertEqual(peer.dns_clients, [
                    (LEASE, DNS), (LEASE, ALTERNATE_DNS), (LEASE, DNS), (STATIC, DNS),
                    (STATIC, DNS), (LEASE, ALTERNATE_DNS), (LEASE, ALTERNATE_DNS),
                    (LEASE, DNS), (STATIC, DNS),
                ])
            finally:
                peer.stopped.set()
                server.join()
