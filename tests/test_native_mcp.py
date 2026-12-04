"""Exercise the native ARM64 MCP server via its file descriptors inside QEMU."""
import json
from pathlib import Path
import tempfile
import unittest

from tests.server_harness import Guest
from tests.test_lecture import fixture_disk
from tests.test_server_shell import Shell
from tools.arm64 import ROOT


def message(method, identifier=None, **params):
    packet = {"jsonrpc": "2.0", "method": method, "params": params}
    if identifier is not None:
        packet["id"] = identifier
    return json.dumps(packet).encode()


class NativeMcp(unittest.TestCase):
    def test_stdio_in_guest(self):
        frames = [
            b"[", message("tools/list", 1),
            message("initialize", 'hello"', protocolVersion="2025-06-18",
                    clientInfo={"name": "fixture", "version": "1"}, capabilities={}),
            message("notifications/initialized"), message("tools/list", 2),
            message("tools/call", 3, name="os_info"),
            message("tools/call", 4, name="processes", arguments={}),
            message("tools/call", 5, name="mkdir", arguments={"name": "../outside"}),
            message("tools/call", 6, name="mkdir", arguments={"name": "fenêtre"}),
            message("tools/call", 7, name="mkdir", arguments={"name": "fenêtre"}),
            b" " * 4097, message("ping", 8), message("nonexistent", 9),
        ]
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            disk = Path(tmp) / "requests.img"
            fixture_disk(disk, {"requests": b"\n".join(frames) + b"\n"})
            with Guest(fs_disk=disk) as guest:
                shell = Shell(guest.ports["shell"])
                self.addCleanup(shell.close)
                shell.read_until(b"/$ ")
                shell.command("cd /tmp", prompt=b"/tmp$ ")
                output = shell.command("/bin/mcp < /requests", prompt=b"/tmp$ ")
                rows = [json.loads(line) for line in output.splitlines()]
                self.assertEqual([r["id"] for r in rows], [None, 1, 'hello"', 2, 3, 4, 5, 6, 7, None, 8, 9])
                self.assertTrue(all(r["jsonrpc"] == "2.0" for r in rows))
                self.assertEqual(rows[0]["error"]["code"], -32700)
                self.assertEqual(rows[1]["error"]["code"], -32002)
                self.assertEqual(rows[2]["result"]["protocolVersion"], "2025-06-18")
                self.assertEqual({tool["name"] for tool in rows[3]["result"]["tools"]},
                                 {"os_info", "processes", "mkdir"})
                self.assertIn("ivOS aarch64", rows[4]["result"]["content"][0]["text"])
                self.assertRegex(rows[5]["result"]["content"][0]["text"], r"PID STATE\n\d+ ")
                self.assertEqual(rows[6]["error"]["code"], -32602)
                self.assertFalse(rows[7]["result"]["isError"])
                self.assertTrue(rows[8]["result"]["isError"])
                self.assertEqual(rows[9]["error"]["code"], -32700)
                self.assertEqual(rows[10]["result"], {})
                self.assertEqual(rows[11]["error"]["code"], -32601)
                self.assertIn("fenêtre/", shell.command("ls", prompt=b"/tmp$ "))
                self.assertNotIn("outside", shell.command("ls /", prompt=b"/tmp$ "))
