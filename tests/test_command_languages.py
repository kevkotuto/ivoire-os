"""Check translation coverage and execute the localized commands in the ARM64 guest."""
import gzip
import json
from pathlib import Path
import re
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_lecture import fixture_disk
from tests.test_server_persist import SHELL_READY, session
from tools.arm64 import ROOT


RUST_STRINGS = re.compile(r'//[^\n]*|/\*.*?\*/|(?:\bb)?"(?P<text>(?:\\.|[^"\\\n])*)"', re.S)
TRANSLATION = re.compile(r'^\s*\(("(?:\\.|[^"\\])*")\s*,\s*("(?:\\.|[^"\\])*")\s*,\s*("(?:\\.|[^"\\])*")\),', re.M)
IDENTIFIERS = {
    "FAT32", "exFAT", "NTFS", "ELF Ivoire AArch64", "Mach-O ARM", "Mach-O ARM64",
    "Mach-O PowerPC", "Mach-O x64", "Mach-O x86", "PE32 Windows x86", "PE32+ Windows x64",
}


def human_strings(source):
    for token in RUST_STRINGS.finditer(source):
        value = token["text"]
        if value is not None and token[0].startswith('"') and not value.endswith(".rs"):
            yield value


class CommandLanguages(unittest.TestCase):
    def test_catalog_covers_static_messages_from_formats_readers_and_exporters(self):
        user = ROOT / "user/src"
        rows = [tuple(json.loads(field) for field in row)
                for row in TRANSLATION.findall((user / "formats_i18n.rs").read_text())]
        keys = [source for source, _, _ in rows]
        self.assertEqual(keys, sorted(set(keys)))
        self.assertTrue(all(fr and en and fr != en for _, fr, en in rows))

        expected = set()
        for path in (user / "formats").glob("*.rs"):
            if path.stem.endswith("_tests"):
                continue
            source = re.split(r"#\[cfg\(test\)\]\s*(?:pub\s+)?mod\s+", path.read_text(), maxsplit=1)[0]
            expected.update(human_strings(source))
        for tool in ("lire", "exporter"):
            source = (user / "bin" / f"{tool}.rs").read_text()
            errors = (line for line in source.splitlines() if re.search(r"(?:\bErr\(|\.ok_or\(|let usage = \s*\")", line))
            expected.update(value for line in errors for value in human_strings(line))
        self.assertEqual(set(keys), expected - IDENTIFIERS)

    def test_command_output_and_data_in_both_session_languages(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="commands-i18n-") as directory:
            stage = Path(directory)
            system = stage / "system.img"
            data = stage / "volume.img"
            fixture_disk(system, {"original.txt": "Données inchangées\n".encode()})
            data.write_bytes(gzip.decompress((ROOT / "tests/fixtures/fat32-ivoire-test.img.gz").read_bytes()))
            with Guest(fs_disk=system, volume_disk=data, lab_volume=True,
                       volume_writable=True, wait_for=SHELL_READY) as guest:
                shell = session(guest)
                try:
                    def command(line):
                        return shell.command(line, prompt=b"/$ ")

                    self.assertEqual(command("lang en"), "Language: en\n")
                    self.assertEqual(command("stat /original.txt"), "/original.txt: file, 21 bytes, 1 link\n")
                    self.assertIn("PID STATE\n", command("taches"))
                    self.assertIn("bytes/sector", command("lire --volume @volume"))
                    self.assertEqual(command("lire /original.txt ; echo $?"), "/original.txt: unknown format\n1\n")
                    self.assertEqual(command("versions absent ; echo $?"), "absent: unknown program\n1\n")
                    catalog = command("versions")
                    self.assertTrue(catalog.startswith("nom\tid\tversion\tabi\tarchitecture\tsha256\n"))
                    self.assertEqual(command("exporter /original.txt @volume EN.TXT ; echo $?"),
                                     "copy synced and verified\n0\n")
                    self.assertEqual(command("lire --volume @volume EN.TXT"), "Données inchangées\n")

                    self.assertEqual(command("lang fr"), "Langue : fr\n")
                    self.assertEqual(command("stat /original.txt"), "/original.txt: fichier, 21 octets, 1 lien\n")
                    self.assertIn("PID ÉTAT\n", command("taches"))
                    self.assertIn("octets/secteur", command("lire --volume @volume"))
                    self.assertEqual(command("lire /original.txt ; echo $?"), "/original.txt: format inconnu\n1\n")
                    self.assertEqual(command("versions absent ; echo $?"), "absent: programme inconnu\n1\n")
                    self.assertEqual(command("versions"), catalog)
                    self.assertEqual(command("exporter /original.txt @volume FR.TXT ; echo $?"),
                                     "copie synchronisée et vérifiée\n0\n")
                    self.assertEqual(command("lire --volume @volume FR.TXT"), "Données inchangées\n")
                    self.assertNotIn("PANIC", guest.text())
                finally:
                    shell.close()


if __name__ == "__main__":
    unittest.main()
