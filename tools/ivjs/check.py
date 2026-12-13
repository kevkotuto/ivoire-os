"""Explicit QEMU checks with a disposable disk and an already-built lab profile."""
import argparse
from contextlib import closing
from pathlib import Path
import struct
import tempfile
import zlib

from tests.server_harness import Guest
from tests.test_server_shell import Shell
from tools.ivjs.build import OUTPUT, build
from tools.media_preview import DATA_DISK_BYTES, SECTOR, SLOT_BYTES


def disk(path, elf):
    # A lab-only IVIM fixture. The desktop preview importer never admits ELF files.
    files = {b"js": elf, b"test.js": b"const value = 6; value * 7", b"large.js": b"a" * 8193}
    image = struct.pack("<4sIII", b"IVIM", 1, len(files), 0)
    for name, data in files.items():
        image += struct.pack("<HBB", 1, 1, len(name)) + name + struct.pack("<I", len(data)) + data
    block = bytearray(SECTOR)
    struct.pack_into("<4sIQQI", block, 0, b"IVSB", 1, 1, len(image), zlib.crc32(image))
    struct.pack_into("<I", block, SECTOR - 4, zlib.crc32(block[:-4]))
    with path.open("xb") as out:
        out.truncate(DATA_DISK_BYTES)
        out.seek(SECTOR)
        out.write(block)
        out.seek(2 * SECTOR + SLOT_BYTES)
        out.write(image)


def check(kernel):
    binary = build()
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        path = Path(tmp) / "data.img"
        disk(path, binary.read_bytes())
        with Guest(fs_disk=path, kernel_image=kernel, timeout=30, rng=True) as guest:
            with closing(Shell(guest.ports["shell"])) as shell:
                shell.read_until(b"/$ ")
                cases = {
                    "/js < /test.js": "42\n0\n",
                    """echo '[1,2,3].map(n=>n**2).join(",")' | /js""": "1,4,9\n0\n",
                    "echo 'Math.sqrt(4)+0.125' | /js": "2.125\n0\n",
                    "echo 'typeof fetch + typeof document + typeof require' | /js": "undefined" * 3 + "\n0\n",
                    "echo 'let = ;' | /js": "SyntaxError\n1\n",
                    "echo 'while(true){}' | /js": "124\n",
                    "/js < /large.js": "js: limit 8192 bytes\n2\n",
                    """echo '"é".repeat(160)' | /js""": "é" * 160 + "\n0\n",
                    "echo 'class A{};const a=new A();a instanceof A' | /js": "true\n0\n",
                    "echo '1+2' | /js": "3\n0\n",
                }
                for line, expected in cases.items():
                    result = shell.command(line + "; echo $?", prompt=b"/$ ")
                    if result != expected:
                        raise AssertionError((line, result, expected))
                    print("ok", line)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kernel", type=Path)
    check(parser.parse_args().kernel.resolve(strict=True))
