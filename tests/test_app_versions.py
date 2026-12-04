"""Vérifie le catalogue de versions contre les exécutables ARM64 construits."""
import csv
import hashlib
import json
import os
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

from tools.build_user import PROGRAMS, ROOT, VERSION_CATALOG, app_versions, build


class AppVersions(unittest.TestCase):
    def test_build_catalog_matches_every_binary_and_is_reproducible(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            results = []
            for index in (0, 1):
                out = root / f"elf-{index}"
                with patch.dict(os.environ, {"CARGO_TARGET_DIR": str(root / f"cargo-{index}")}):
                    try:
                        manifest = build(out)
                    except ValueError as error:
                        log = out / "build.log"
                        self.fail(f"{error}\n{log.read_text() if log.is_file() else ''}")
                results.append(((out / VERSION_CATALOG).read_bytes(), manifest))
            self.assertEqual(results[0], results[1])
            catalog, manifest = results[0]
            self.assertEqual(json.loads((root / "elf-0/manifest.json").read_text()), manifest)
            rows = list(csv.DictReader(catalog.decode().splitlines(), delimiter="\t"))
            self.assertEqual([row["nom"] for row in rows], sorted(manifest))
            self.assertTrue(set(PROGRAMS).issubset(manifest))
            with (ROOT / "user/Cargo.toml").open("rb") as cargo:
                package = tomllib.load(cargo)["package"]
            for row in rows:
                name = row["nom"]
                elf = (root / f"elf-0/{name}.elf").read_bytes()
                self.assertEqual(row["sha256"], hashlib.sha256(elf).hexdigest(), name)
                self.assertEqual(row["sha256"], manifest[name], name)
                self.assertEqual(row["version"], package["version"], name)
                self.assertEqual(row["architecture"], "aarch64", name)
                self.assertEqual(row["abi"], rows[0]["abi"], name)
            by_name = {row["nom"]: row for row in rows}
            self.assertEqual(by_name["hello_exit"]["id"], "0")
            self.assertEqual(by_name["data_bss"]["id"], "-")
            self.assertTrue(by_name["versions"]["id"].isdecimal())

    def test_ssh_and_plaintext_shell_profiles_cannot_be_combined(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "elf"
            with self.assertRaisesRegex(ValueError, "incompatibles"):
                build(out, features=("ssh-admin", "lab-shell-insecure"))
            self.assertFalse(out.exists())

    def test_rejects_kernel_program_without_corresponding_binary(self):
        programs = 'static TABLE: [&[u8]; 1] = [\n    program!("manquant"),\n];\n'
        abi = "pub const ABI_VERSION: u64 = 1;"
        with self.assertRaisesRegex(ValueError, "registre"):
            app_versions({"versions": "a" * 64}, "0.1.0", programs, abi)
