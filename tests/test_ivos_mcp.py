"""Exercise the official MCP client against a disposable, headless ivOS VM."""
import asyncio
import base64
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

from tools import desktop
from tools.arm64 import ROOT

try:
    from mcp import ClientSession, StdioServerParameters
    from mcp.client.stdio import stdio_client
except ImportError:
    ClientSession = None


@unittest.skipIf(ClientSession is None, "requires mcp==1.26.0")
class MachineControl(unittest.TestCase):
    def test_guest_over_stdio(self):
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as tmp:
            folder = Path(tmp).resolve()
            launcher = desktop.install(folder, desktop.kernel(scale=3), graphics="virtio-gpu")
            path = folder / "machine.json"
            config = json.loads(path.read_text())
            args = config["options"]
            args[args.index("-display") + 1] = "none"
            args[args.index("-chardev") + 1] = "file,id=uart0,path=serial.txt"
            path.write_text(json.dumps(config))
            with subprocess.Popen([sys.executable, str(launcher), "--mcp"]) as guest:
                try:
                    deadline = time.monotonic() + 30
                    serial = folder / "serial.txt"
                    while not serial.exists() or b"IVOS_BOOT=normal" not in serial.read_bytes():
                        self.assertIsNone(guest.poll())
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.05)
                    asyncio.run(self.client(folder, False))
                    asyncio.run(self.client(folder, True))
                finally:
                    guest.terminate()
                    guest.wait(timeout=10)

    async def client(self, folder, control):
        params = StdioServerParameters(command=sys.executable, args=[
            "-m", "tools.ivos_mcp", "--instance", str(folder), *(["--control"] if control else [])])
        async with stdio_client(params) as (rx, tx), ClientSession(rx, tx) as client:
            await client.initialize()
            names = {t.name for t in (await client.list_tools()).tools}
            self.assertEqual("press" in names, control)
            self.assertEqual("click" in names, control)

            async def status():
                result = await client.call_tool("kernel_status", {})
                self.assertFalse(result.isError, result.content)
                return json.loads(result.content[0].text)

            before = await status()
            self.assertTrue(before["running"])
            snapshot = await client.call_tool("processes", {})
            self.assertFalse(snapshot.isError, snapshot.content)
            tasks = json.loads(snapshot.content[0].text)
            self.assertGreater(tasks["generation"], 0)
            self.assertTrue(tasks["processes"])
            if control:
                self.assertFalse((await client.call_tool("click", {"x": .50, "y": .44})).isError)
                self.assertFalse((await client.call_tool("press", {"keys": ["a"]})).isError)
                for _ in range(20):
                    after = await status()
                    if after["input_reports"] > before["input_reports"]:
                        break
                    await asyncio.sleep(.1)
                self.assertGreater(after["input_reports"], before["input_reports"])
            result = await client.call_tool("screen", {})
            self.assertFalse(result.isError)
            png = base64.b64decode(result.content[0].data)
            self.assertEqual(png[:8], b"\x89PNG\r\n\x1a\n")
            self.assertEqual(int.from_bytes(png[16:20], "big"), 2400)
