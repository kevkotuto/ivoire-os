"""Measure verified TCP echo round trips to the ARM64 server over QEMU host forwarding."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import math
import platform
import subprocess
import socket
import statistics
import time
from pathlib import Path

from tests.server_harness import Guest
from tools.arm64 import build, rust_tools


def bulk_transfer(port):
    # Read concurrently so TCP backpressure on the response cannot block the sender.
    payload = bytes(range(256)) * 4096
    with socket.create_connection(("127.0.0.1", port), timeout=15) as client:
        received = bytearray()
        with ThreadPoolExecutor(max_workers=1) as pool:
            start = time.perf_counter()
            sending = pool.submit(client.sendall, payload)
            while len(received) < len(payload):
                chunk = client.recv(65536)
                if not chunk:
                    raise EOFError("transfert interrompu")
                received.extend(chunk)
            sending.result()
            seconds = time.perf_counter() - start
        if received != payload:
            raise ValueError("données reçues incorrectes")
        return 1 / seconds  # one MiB in each direction


def echo(client, message):
    client.sendall(message)
    received = bytearray()
    while len(received) < len(message):
        fragment = client.recv(len(message) - len(received))
        if not fragment:
            raise EOFError("TCP fermé avant la fin de la réponse")
        received.extend(fragment)
    if received != message:
        raise ValueError("réponse TCP différente du message envoyé")


def trial(image, count, pause_ms, fresh=False):
    samples = []
    with Guest(kernel_image=image, wait_for=("echod: listening on ",)) as guest:
        address = ("127.0.0.1", guest.ports["echo"])
        persistent = None if fresh else socket.create_connection(address, timeout=10)
        try:
            if persistent is not None:
                persistent.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            for sequence in range(count + 10):
                message = sequence.to_bytes(4, "little") * 8
                if pause_ms:
                    time.sleep(pause_ms / 1000)
                start = time.perf_counter_ns()
                if fresh:
                    with socket.create_connection(address, timeout=10) as client:
                        client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                        echo(client, message)
                        end = time.perf_counter_ns()
                else:
                    echo(persistent, message)
                    end = time.perf_counter_ns()
                if sequence >= 10:
                    samples.append((end - start) / 1e6)
        finally:
            if persistent is not None:
                persistent.close()
        throughput = bulk_transfer(guest.ports["echo"])
    return {"rtt_ms": samples, "echo_mib_per_s": throughput}


def summarize(samples):
    ordered = sorted(samples)
    return {
        "median_ms": round(statistics.median(ordered), 3),
        "p95_ms": round(ordered[math.ceil(.95 * len(ordered)) - 1], 3),
        "p99_ms": round(ordered[math.ceil(.99 * len(ordered)) - 1], 3),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kernel", type=Path, help="ARM64 server ELF (defaults to release)")
    parser.add_argument("--baseline", type=Path, help="second ELF for alternating paired trials")
    parser.add_argument("--boots", type=int, default=3)
    parser.add_argument("--count", type=int, default=200, help="round trips per boot after warmup")
    parser.add_argument("--pause-ms", type=int, default=0, help="idle time before each timed request")
    parser.add_argument("--fresh", action="store_true", help="measure from TCP connect through first verified reply")
    args = parser.parse_args()
    if args.boots < 1 or args.count < 1:
        parser.error("boots and count must be positive")
    if args.pause_ms < 0:
        parser.error("pause-ms must be nonnegative")
    image = args.kernel or build("release", "server", rust_tools())[0]
    images = {"reference": args.baseline, "candidate": image} if args.baseline else {"kernel": image}
    reports = {key: {"sha256": hashlib.sha256(path.read_bytes()).hexdigest(), "boots": []}
               for key, path in images.items()}
    for index in range(args.boots):
        order = list(images)
        if index % 2:
            order.reverse()
        for key in order:
            reports[key]["boots"].append(trial(images[key], args.count, args.pause_ms, args.fresh))
    for report in reports.values():
        samples = [value for boot in report["boots"] for value in boot["rtt_ms"]]
        report["summary"] = summarize(samples)
        report["summary"]["echo_mib_per_s"] = round(statistics.median(b["echo_mib_per_s"] for b in report["boots"]), 3)
    version = subprocess.check_output(["qemu-system-aarch64", "--version"], text=True).splitlines()[0]
    print(json.dumps({"host": platform.platform(), "qemu": version, "message_bytes": 32, "warmup_per_boot": 10, "tcp_nodelay_host": True, "pause_ms": args.pause_ms, "fresh_connection": args.fresh,
                      "results": reports}, indent=2))


if __name__ == "__main__":
    main()
