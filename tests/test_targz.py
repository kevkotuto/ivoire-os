"""Exécute les tests du lecteur tar.gz sur l’hôte, indépendamment de l’ABI ARM."""
import json
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class TarGzip(unittest.TestCase):
    def test_archive_reader(self):
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            source = ROOT / "user/src/formats/targz.rs"
            (workspace / "Cargo.toml").write_text(
                '[package]\nname = "ivoire-targz-tests"\nversion = "0.1.0"\nedition = "2024"\n'
                '[lib]\npath = "lib.rs"\n'
                '[dependencies]\nminiz_oxide = { version = "=0.8.9", default-features = false }\n'
            )
            (workspace / "lib.rs").write_text(
                '#![no_std]\n#[cfg(test)] extern crate std;\n'
                f'#[path = {json.dumps(str(source), ensure_ascii=False)}]\npub mod targz;\n'
            )
            result = subprocess.run(
                ["cargo", "+1.95.0", "test", "--offline", "--manifest-path", workspace / "Cargo.toml"],
                cwd=ROOT, capture_output=True, text=True, timeout=90,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
