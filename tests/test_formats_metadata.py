"""Lance les tests purs des inspecteurs d'applications et de volumes."""
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class FormatsMetadata(unittest.TestCase):
    def test_application_and_volume_inspectors(self):
        build = ROOT / "build"
        build.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=build, prefix="formats-") as directory:
            for name in ("application", "volume", "rar", "volume_export"):
                with self.subTest(name=name):
                    module = ROOT / "user/src/formats" / f"{name}.rs"
                    output = Path(directory) / name
                    subprocess.run(["rustup", "run", "1.95.0", "rustc", "--edition=2024",
                                    "--test", "-D", "warnings", module, "-o", output],
                                   check=True, timeout=30)
                    subprocess.run([output], check=True, timeout=30)
