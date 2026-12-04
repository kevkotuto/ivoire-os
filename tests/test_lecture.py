"""Exercise actual userspace readers, native execution and inventory via the guest shell."""
import gzip
import io
from pathlib import Path
import struct
import tarfile
import tempfile
import unittest
import zipfile
import zlib

from tests.server_harness import Guest
from tests.test_server_shell import Shell
from tools.arm64 import ROOT

RAR = bytes.fromhex(
    "526172211a0701003392b5e50a010506000501018080003a76e8e8260202"
    "8900068900a48302dbdf0e6b91c26d2980000110636f6e74656e752f7061"
    "79732e74787449766f6972654f530a1d77565103050400"
)


def fixture_disk(disk, files):
    records = bytearray()
    def append_entries(entries, depth=1):
        count = 0
        for name, data in entries.items():
            raw_name = name.encode()
            directory = isinstance(data, dict)
            records.extend(struct.pack("<HBB", depth, 2 if directory else 1, len(raw_name)) + raw_name)
            count += 1
            if directory:
                count += append_entries(data, depth + 1)
            else:
                records.extend(struct.pack("<I", len(data)) + data)
        return count

    count = append_entries(files)
    tree = struct.pack("<4I", 0x4d495649, 1, count, 0) + records
    header = bytearray(512)
    struct.pack_into("<IIQQI", header, 0, 0x42535649, 1, 1, len(tree), zlib.crc32(tree))
    struct.pack_into("<I", header, 508, zlib.crc32(header[:508]))
    sectors = 16384
    with disk.open("wb") as stream:
        stream.truncate(sectors * 512)
        stream.seek(512)
        stream.write(header)
        stream.seek((2 + (sectors - 2) // 2) * 512)
        stream.write(tree)


class Lecture(unittest.TestCase):
    def test_archives_native_app_and_inventory(self):
        payload = b"IvoireOS\n"
        zipbuf, tarbuf = io.BytesIO(), io.BytesIO()
        with zipfile.ZipFile(zipbuf, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            archive.writestr("contenu/pays.txt", payload)
        with tarfile.open(fileobj=tarbuf, mode="w", format=tarfile.USTAR_FORMAT) as archive:
            item = tarfile.TarInfo("contenu/pays.txt")
            item.size = len(payload)
            archive.addfile(item, io.BytesIO(payload))
        broken = bytearray(zipbuf.getvalue())
        broken[30 + len("contenu/pays.txt")] ^= 0x40
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            disk = Path(tmp) / "volume.img"
            fixture_disk(disk, {"test.zip": zipbuf.getvalue(), "test.tgz": gzip.compress(tarbuf.getvalue()),
                                "test.rar": RAR, "casse.zip": broken,
                                "echange.img": gzip.decompress((ROOT / "tests/fixtures/exfat-ivoire-test.img.gz").read_bytes())})
            with Guest(fs_disk=disk) as guest:
                shell = Shell(guest.ports["shell"])
                self.addCleanup(shell.close)
                shell.read_until(b"/$ ")
                def command(line):
                    return shell.command(line, prompt=b"/$ ")
                self.assertEqual(command("lang fr"), "Langue : fr\n")
                for archive in ("test.zip", "test.tgz", "test.rar"):
                    with self.subTest(archive=archive):
                        self.assertEqual(command(f"lire /{archive}"), "contenu/pays.txt\n")
                        self.assertEqual(command(f"lire /{archive} contenu/pays.txt"), payload.decode())
                self.assertIn("ZIP", command("lire /casse.zip contenu/pays.txt"))
                self.assertIn("exFAT | 2048 secteurs", command("lire --volume /echange.img"))
                self.assertEqual(command("lire --volume /echange.img IVOIRE.TXT"), "Lecture exFAT Ivoire OS\n")
                self.assertEqual(command("cp /bin/hello_exit /tmp/test.ivo"), "")
                self.assertIn("ELF Ivoire AArch64", command("lire /tmp/test.ivo"))
                self.assertIn("code de sortie 42", command("run /tmp/test.ivo"))
                self.assertRegex(command("versions lire"), r"lire\s+\d+\s+[0-9.]+\s+1\s+\S+\s+[0-9a-f]{64}")
                self.assertIn("PID ÉTAT", command("taches"))
