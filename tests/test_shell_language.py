"""Exercise the language setting from two clients of the ARM64 lab shell."""

from contextlib import ExitStack
from pathlib import Path
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_server_shell import Shell
from tools.arm64 import ROOT


class ShellLanguage(unittest.TestCase):
    def test_language_preference_is_local_to_each_session(self):
        with Guest() as guest, ExitStack() as clients:
            def connect():
                shell = Shell(guest.ports["shell"])
                clients.callback(shell.close)
                self.assertEqual(
                    shell.read_until(b"/$ "),
                    b"ivoire shell (not secure: clear text, one shared account). Type help.\n",
                )
                return shell

            def command(shell, line):
                return shell.command(line, prompt=b"/$ ")

            french, english = connect(), connect()
            self.assertEqual(command(french, "lang"), "Language: en\n")
            self.assertEqual(command(french, "lang fr"), "Langue : fr\n")
            self.assertEqual(command(french, "langue"), "Langue : fr\n")
            self.assertEqual(command(english, "lang"), "Language: en\n")

            help_fr = command(french, "help")
            self.assertIn("Commandes intégrées", help_fr)
            self.assertIn("Une ligne accepte jusqu’à 1023 octets.", help_fr)
            self.assertIn("Les programmes en héritent. Le clavier est indépendant.", help_fr)
            help_en = command(english, "help")
            self.assertIn("builtins: help pwd cd", help_en)
            self.assertIn("lang [fr|en]", help_en)

            self.assertEqual(command(french, "lang de ; echo $?"), "utilisation : lang [fr|en]\n2\n")
            self.assertEqual(command(french, "lang fr en"), "utilisation : lang [fr|en]\n")
            self.assertEqual(command(french, "lang"), "Langue : fr\n")
            self.assertEqual(command(french, "echo déjà | cat"), "déjà\n")
            self.assertEqual(command(french, "echo permission denied | cat"), "permission denied\n")
            self.assertEqual(command(french, "cat /missing"), "/missing: aucun fichier ou dossier de ce nom\n")
            self.assertEqual(command(english, "cat /missing"), "/missing: no such file or directory\n")
            self.assertEqual(command(french, "write /tmp/lang-source hello"), "")
            self.assertEqual(
                command(french, "cp /tmp/lang-source /Missing-Path/out"),
                "/Missing-Path/out: aucun fichier ou dossier de ce nom\n",
            )
            self.assertEqual(
                command(french, "echo hello | commande-absente ; echo $?"),
                "commande-absente: commande introuvable\n127\n",
            )
            self.assertEqual(
                command(french, "echo hello | cat > /Missing-Path/out"),
                "/Missing-Path/out: aucun fichier ou dossier de ce nom\n",
            )
            self.assertEqual(command(french, "echo a &&"), "sh: erreur de syntaxe\n")
            self.assertEqual(command(french, "rm -z"), "-z: option inconnue (rm [-f] [-d] fichiers...)\n")
            self.assertTrue(command(french, "free").startswith("free_frames "))

            self.assertEqual(command(french, "langue en"), "Language: en\n")
            self.assertEqual(command(french, "lang"), "Language: en\n")
            self.assertEqual(command(french, "cat /missing"), "/missing: no such file or directory\n")
            self.assertEqual(command(french, "rm -z"), "-z: unknown option (rm [-f] [-d] files...)\n")
            self.assertEqual(command(french, "lang fr"), "Langue : fr\n")
            french.send(b"quit")
            self.assertEqual(french.read_until(b"Au revoir\n"), b"")
            self.assertEqual(french.connection.recv(1), b"")
            english.send(b"exit")
            self.assertEqual(english.read_until(b"bye\n"), b"")
            self.assertEqual(english.connection.recv(1), b"")

            fresh = connect()
            self.assertEqual(command(fresh, "lang"), "Language: en\n")

    def test_system_language_survives_restart_and_explicit_choices(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="shell-language-") as directory:
            image = Path(directory) / "system.img"
            with image.open("wb") as disk:
                disk.truncate(8 * 1024 * 1024)

            def command(shell, text):
                return shell.command(text, prompt=b"/$ ")

            with Guest(fs_disk=image) as guest, ExitStack() as clients:
                explicit = Shell(guest.ports["shell"])
                follower = Shell(guest.ports["shell"])
                for shell in (explicit, follower):
                    clients.callback(shell.close)
                    shell.read_until(b"/$ ")
                self.assertEqual(command(explicit, "lang en"), "Language: en\n")
                self.assertEqual(command(follower, "lang --system"), "System language: en\n")
                self.assertEqual(command(follower, "lang --systeme fr"), "Langue : fr\n")
                self.assertEqual(command(follower, "lang --systeme"), "Langue du système : fr\n")
                self.assertEqual(command(explicit, "lang"), "Language: en\n")
                self.assertEqual(command(explicit, "lang --defaut"), "Langue : fr\n")

            # The service logs use ASCII; the TCP shell text below keeps UTF-8.
            with Guest(fs_disk=image, wait_for=("shd : en attente sur ",), timeout=30) as guest, ExitStack() as clients:
                session = Shell(guest.ports["shell"], password=None)
                clients.callback(session.close)
                self.assertEqual(session.read_until(b"mot de passe : "), b"")
                session.send(b"incorrect")
                self.assertEqual(session.read_until(b"mot de passe : "), "accès refusé\n".encode())
                session.send(b"ivoire")
                self.assertEqual(
                    session.read_until(b"/$ "),
                    "Shell Ivoire (non sécurisé : échange en clair, compte partagé). Tapez help.\n".encode(),
                )
                self.assertEqual(command(session, "lang"), "Langue : fr\n")
                self.assertEqual(command(session, "cat /missing"), "/missing: aucun fichier ou dossier de ce nom\n")
