"""Local stdio MCP for an installed ivOS desktop started with --mcp."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import socket
import struct
import tempfile

from mcp.server.fastmcp import FastMCP, Image
from tools.arm64_elf import ELF, KERNEL_BASE
from tools.bench_desktop import physical_word
from tools.bench_raspi4 import command


def server(instance, control):
    mcp = FastMCP("ivOS")
    instance = instance.resolve()

    @contextmanager
    def connection():
        info = instance.stat()
        if info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise PermissionError("Le dossier de la VM doit appartenir au compte et être privé.")
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(8)
            sock.connect(str(instance / "ivos-mcp.sock"))
            with sock.makefile("rwb") as stream:
                if "QMP" not in json.loads(stream.readline()):
                    raise RuntimeError("La VM ivOS ne répond pas.")
                command(stream, "qmp_capabilities")
                yield stream

    @mcp.tool()
    def kernel_status() -> dict:
        """Read VM state and the ivOS kernel's input IRQ, report and redraw counters."""
        image = ELF(instance / "kernel.elf")
        counters = {"input_irqs": "LOCAL_INPUT_IRQ_EPOCH", "input_reports": "LOCAL_INPUT_REPORTS",
                    "input_render_batches": "LOCAL_INPUT_RENDER_BATCHES"}
        with connection() as q:
            result = command(q, "query-status")
            for key, symbol in counters.items():
                address, size, _, _ = image.symbol_records[symbol]
                if size != 4 or address < KERNEL_BASE:
                    raise ValueError("Symbole noyau incompatible")
                result[key] = physical_word(q, address - KERNEL_BASE, "w")
        return result

    @mcp.tool()
    def processes() -> dict:
        """Read a consistent, timestamped snapshot of guest process IDs and scheduler states."""
        image = ELF(instance / "kernel.elf")
        address, size, _, _ = image.symbol_records["IVOS_TASKS_V1"]
        if size != 96 or address < KERNEL_BASE:
            raise ValueError("Table des processus incompatible.")
        names = ["absent", "ready", "running", "blocked", "sleeping"]
        with connection() as q:
            for _ in range(3):
                dump = command(q, "human-monitor-command", **{
                    "command-line": f"xp /12gx {address - KERNEL_BASE:#x}"})
                words = [int(word, 16) for line in dump.splitlines() if ":" in line
                         for word in line.split(":", 1)[1].split()]
                if len(words) != 12:
                    raise ValueError("Lecture du noyau incomplète.")
                raw = struct.pack("<12Q", *words)
                magic, version, slots, generation, millis, states, end = struct.unpack("<4sHHQQ64sQ", raw)
                if (magic, version, slots) != (b"IVTP", 1, 64):
                    raise ValueError("La table des processus n’est pas prête.")
                if generation and generation == end and not generation % 2:
                    return {"sample_ms": millis, "generation": generation, "processes": [
                        {"pid": i, "state": names[state]} for i, state in enumerate(states) if state]}
        raise RuntimeError("La table des processus est en cours de mise à jour.")

    @mcp.tool()
    def screen() -> Image:
        """Read the current guest display as a PNG."""
        with connection() as q, tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "screen.png"
            command(q, "screendump", filename=str(path), format="png")
            return Image(data=path.read_bytes(), format="png")

    if control:
        @mcp.tool()
        def press(keys: list[str]) -> str:
            """Press a guest key or chord using QEMU qcodes, e.g. ["ctrl", "t"]."""
            if not 1 <= len(keys) <= 6 or any(not re.fullmatch(r"[a-z0-9_]{1,24}", k) for k in keys):
                raise ValueError("Combinaison de touches invalide.")
            events = [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": key}}}
                      for down, group in [(True, keys), (False, reversed(keys))] for key in group]
            with connection() as q:
                command(q, "input-send-event", events=events)
            return "Touches envoyées."

        @mcp.tool()
        def click(x: float, y: float) -> str:
            """Left click inside the guest, using normalized coordinates from 0 to 1."""
            if not (0 <= x <= 1 and 0 <= y <= 1):
                raise ValueError("Coordonnées hors écran.")
            with connection() as q:
                command(q, "input-send-event", events=[
                    {"type": "abs", "data": {"axis": axis, "value": round(v * 32767)}}
                    for axis, v in (("x", x), ("y", y))])
                for down in (True, False):
                    command(q, "input-send-event", events=[{"type": "btn", "data": {"button": "left", "down": down}}])
            return "Clic envoyé."
    return mcp


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--instance", type=Path, required=True)
    parser.add_argument("--control", action="store_true", help="activer le clavier et le pointeur")
    args = parser.parse_args()
    server(args.instance, args.control).run(transport="stdio")
