"""Exercise the shared HID layout mapper without requiring a keyboard or a VM."""

import json
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "user/src/keymap.rs"
RUSTC = ["rustup", "run", "1.95.0", "rustc", "--edition", "2024"]


class InputLayouts(unittest.TestCase):
    def test_host_and_freestanding_arm64(self):
        with tempfile.TemporaryDirectory(prefix="ivoire-hid-") as directory:
            temp = Path(directory)
            exe = temp / "keymap-test"
            subprocess.run([*RUSTC, "--test", SOURCE, "-o", exe], check=True, timeout=30)
            subprocess.run([exe], check=True, timeout=30)

            guest = temp / "guest.rs"
            guest.write_text(
                f"#![no_std]\n#[path = {json.dumps(str(SOURCE), ensure_ascii=False)}]\n"
                "pub mod keymap;\n",
                encoding="utf-8",
            )
            subprocess.run(
                [*RUSTC, "--target", "aarch64-unknown-none-softfloat", "--crate-type", "lib",
                 guest, "-o", temp / "libkeymap.rlib"],
                check=True, timeout=30,
            )
