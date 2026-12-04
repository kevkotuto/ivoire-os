"""Exercise the native SSH server with the system OpenSSH client and disposable identities."""
from contextlib import contextmanager
import os
from pathlib import Path
import socket
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from tests import server_harness
from tests.server_harness import Guest, free_port
from tools.arm64 import DISK, build, rust_tools
from tools.ssh_admin import DATA_DISK_BYTES, DATA_DISK_NAME, ensure_data_disk, firmware_options, main, provision


@contextmanager
def server(image, config, *, rng=True, ready="sshd: listening"):
    port = free_port()
    opts = [s.replace("user,id=net0", f"user,id=net0,hostfwd=tcp:127.0.0.1:{port}-:22")
            for s in server_harness.QEMU_OPTIONS]
    if config is not None:
        opts += firmware_options(config)
    with patch.object(server_harness, "QEMU_OPTIONS", opts):
        with Guest(kernel_image=image, wait_for=(ready,), lab_shell=False, rng=rng, timeout=12) as guest:
            yield guest, port


class InstanceDisk(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.instance = self.root / "instance,locale"
        key = self.root / "admin"
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(key)], check=True)
        self.admins = [f"admin={key}.pub"]
        provision(self.instance, self.admins)
        self.disk = self.instance / DATA_DISK_NAME

    def test_provisioning_gives_each_instance_a_private_image(self):
        first = self.disk.stat()
        self.assertEqual(first.st_size, DATA_DISK_BYTES)
        self.assertEqual(stat.S_IMODE(first.st_mode), 0o600)
        with self.disk.open("r+b") as file:
            file.write(b"data to retain")
        with self.assertRaises(FileExistsError):
            provision(self.instance, self.admins)
        provision(self.instance, self.admins, update=True)
        self.assertEqual(ensure_data_disk(self.instance).stat().st_ino, first.st_ino)
        with self.disk.open("rb") as file:
            self.assertEqual(file.read(14), b"data to retain")
        other = self.root / "other"
        provision(other, self.admins)
        with (other / DATA_DISK_NAME).open("rb") as file:
            self.assertEqual(file.read(14), bytes(14))

    def test_run_adds_missing_legacy_disk_and_keeps_network_on_loopback(self):
        self.disk.unlink()
        config = self.instance / "config.bin"
        credentials = config.read_bytes()
        argv = ["ssh_admin", "--directory", str(self.instance), "run", "--port", "23022"]
        with (patch.object(sys, "argv", argv), patch("tools.ssh_admin.shutil.which", return_value="qemu"),
              patch("tools.arm64.build", return_value=(Path("test.elf"), None, None)),
              patch("tools.arm64.rust_tools"), patch("tools.ssh_admin.os.execv") as execute):
            main()
        execute.assert_called_once()
        command = execute.call_args.args[1]
        drives = [value for flag, value in zip(command, command[1:]) if flag == "-drive"]
        disk_path = str(self.disk.resolve()).replace(",", ",,")
        self.assertEqual(drives, [f"file={DISK},if=none,id=hd0,format=raw,snapshot=on",
                                 f"file={disk_path},if=none,id=hd1,format=raw,cache=writeback"])
        self.assertIn("user,id=net0,hostfwd=tcp:127.0.0.1:23022-:22", command)
        self.assertEqual(self.disk.stat().st_size, DATA_DISK_BYTES)
        self.assertEqual(config.read_bytes(), credentials)

    def test_exclusive_mode_keeps_writes_in_a_private_overlay(self):
        argv = ["ssh_admin", "--directory", str(self.instance), "run"]
        with (patch.object(sys, "argv", argv), patch.dict(os.environ, IVOIRE_VM_ISOLATION="exclusive"),
              patch("tools.ssh_admin.shutil.which", return_value="qemu"),
              patch("tools.arm64.build", return_value=(Path("test.elf"), None, None)),
              patch("tools.arm64.rust_tools"), patch("tools.ssh_admin.os.execv") as execute):
            main()
        disks = [v for v in execute.call_args.args[1] if "format=raw" in v]
        self.assertEqual(len(disks), 2)
        self.assertTrue(all("snapshot=on" in disk for disk in disks))

    def test_existing_unsafe_images_are_refused_without_touching_them(self):
        self.disk.chmod(0o644)
        with self.assertRaises(ValueError):
            ensure_data_disk(self.instance)
        self.assertEqual(stat.S_IMODE(self.disk.stat().st_mode), 0o644)
        self.disk.unlink()
        self.disk.write_bytes(b"unexpected image")
        self.disk.chmod(0o600)
        with self.assertRaises(ValueError):
            ensure_data_disk(self.instance)
        self.assertEqual(self.disk.read_bytes(), b"unexpected image")
        self.disk.unlink()
        other = self.root / "other.img"
        with other.open("wb") as file:
            file.truncate(DATA_DISK_BYTES)
        other.chmod(0o600)
        self.disk.symlink_to(other)
        with self.assertRaises(ValueError):
            ensure_data_disk(self.instance)
        self.assertEqual(self.disk.readlink(), other)
        self.disk.unlink()
        os.link(other, self.disk)
        with self.assertRaises(ValueError):
            ensure_data_disk(self.instance)
        self.assertEqual(other.stat().st_nlink, 2)


class NativeSSH(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.image = build("release", "server", rust_tools(), extra=("ssh-admin",))[0]

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.config = self.root / "instance"
        self.keys = []
        for name in ("premier", "second"):
            path = self.root / name
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", str(path)], check=True)
            self.keys.append(path)
        provision(self.config, [f"admin={self.keys[0]}.pub"])

    def client(self, port, *, identity=0, user="admin", command="statut", known_hosts=None, method="publickey", extra=()):
        options = ["BatchMode=yes", "ConnectTimeout=8", "IdentitiesOnly=yes", "IdentityAgent=none",
                   "StrictHostKeyChecking=yes", "HostKeyAlias=ivoire-admin", "GlobalKnownHostsFile=/dev/null",
                   f"UserKnownHostsFile={known_hosts or self.config / 'known_hosts'}", f"PreferredAuthentications={method}"]
        args = ["ssh", "-F", "/dev/null", "-nT", "-p", str(port), "-i", str(self.keys[identity])]
        for option in options:
            args += ["-o", option]
        return subprocess.run([*args, *extra, f"{user}@127.0.0.1", command], capture_output=True, timeout=16)

    def test_native_status_access_and_revocation(self):
        private_config = self.config / "config.bin"
        with server(self.image, private_config) as (guest, port):
            success = self.client(port)
            self.assertEqual(success.returncode, 0, success.stderr.decode() + guest.text()[-900:])
            self.assertIn(b"IVOIRE OS", success.stdout)
            self.assertRegex(success.stdout, rb"threads=\d+ processes=\d+")
            aes = self.client(port, extra=("-c", "aes256-ctr", "-m", "hmac-sha2-256"))
            self.assertEqual(aes.returncode, 0, aes.stderr.decode())
            self.assertIn(b"frames_free=", aes.stdout)
            refusals = (
                ({"identity": 1}, b"Permission denied (publickey)"),
                ({"user": "inconnu"}, b"Permission denied (publickey)"),
                ({"method": "password"}, b"Permission denied (publickey)"),
                ({"command": "shell"}, b"exec request failed"),
                ({"extra": ("-o", "ExitOnForwardFailure=yes", "-R", "0:127.0.0.1:9")}, b"remote port forwarding failed"),
            )
            for opts, reason in refusals:
                with self.subTest(opts=opts):
                    result = self.client(port, **opts)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(reason, result.stderr)
                    self.assertNotIn(b"frames_free=", result.stdout)
            wrong_host = self.root / "wrong_known_hosts"
            wrong_host.write_bytes(b"ivoire-admin " + self.keys[1].with_suffix(".pub").read_bytes())
            result = self.client(port, known_hosts=wrong_host)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(b"Host key verification failed", result.stderr)
        pinned = (self.config / "known_hosts").read_bytes()
        provision(self.config, [f"admin={self.keys[1]}.pub"], update=True)
        self.assertEqual((self.config / "known_hosts").read_bytes(), pinned)
        with server(self.image, private_config) as (guest, port):
            revoked = self.client(port)
            self.assertNotEqual(revoked.returncode, 0)
            self.assertIn(b"Permission denied (publickey)", revoked.stderr)
            success = self.client(port, identity=1)
            self.assertEqual(success.returncode, 0, success.stderr.decode() + guest.text()[-900:])

    def test_incomplete_provisioning_keeps_admin_closed(self):
        invalid = self.root / "invalid"
        invalid.write_bytes(bytes(320))
        for config, rng, marker in ((None, True, "missing"), (invalid, True, "invalid"),
                                    (self.config / "config.bin", False, "no_entropy")):
            with self.subTest(reason=marker):
                with server(self.image, config, rng=rng, ready="SSH_ADMIN=" + marker) as (guest, port):
                    self.assertNotIn("sshd: listening", guest.text())
                    with socket.create_connection(("127.0.0.1", port), timeout=3) as client:
                        client.settimeout(3)
                        try:
                            data = client.recv(64)
                        except (ConnectionResetError, TimeoutError):
                            data = b""
                        self.assertFalse(data.startswith(b"SSH-"))
