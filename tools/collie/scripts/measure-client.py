#!/usr/bin/env python3
"""Measure Collie's isolated layouts and HQ transfers or sample a running Android app."""

import argparse
import json
import os
from pathlib import Path
import re
import statistics
import subprocess
import tempfile
import time


def layouts(binary, rounds, runs):
    results = []
    with tempfile.TemporaryDirectory() as root:
        for index in range(runs):
            home = Path(root) / str(index)
            home.mkdir()
            env = {k: v for k, v in os.environ.items()
                   if not k.startswith(("COLLIE_", "RUNE_REX_", "XDG_", "REX_"))}
            env.update(HOME=str(home), COLLIE_DEMO="1", COLLIE_PERFORMANCE_PROOF="1",
                       COLLIE_STRESS_ROUNDS=str(rounds))
            subprocess.run([binary.resolve(), "--proof", home / "proof"], check=True, env=env)
            data = json.loads((home / "proof/performance.json").read_text())
            rss = data.pop("rss_kib")
            if rss:
                data.update(warm_kib=rss[0], final_kib=rss[-1], peak_sample_kib=max(rss))
            results.append(data)
    first = [r["first_layout_ms"] for r in results]
    return {"median_first_layout_ms": statistics.median(first), "results": results}


def number(text, pattern):
    found = re.search(pattern, text, re.M)
    return int(found[1].replace(",", "")) if found else None


def device(serial, duration, package):
    """Read aggregate counters only. Leave device state and statistics untouched."""
    adb = ["adb"] + (["-s", serial] if serial else [])

    def read(*args):
        return subprocess.check_output([*adb, "shell", *args], timeout=90, text=True)

    def sample():
        pid = read("pidof", package).split()[0]
        battery = read("dumpsys", "battery")
        memory = read("dumpsys", "-t", "60", "meminfo", "-s", package)
        graphics = read("dumpsys", "gfxinfo", package)
        return {
            "pid": int(pid),
            "powered": bool(re.search(r"powered: true", battery)),
            "charge_uah": number(battery, r"Charge counter:\s*(-?\d+)"),
            "pss_kib": number(memory, r"TOTAL PSS:\s*([\d,]+)"),
            "view_frames": number(graphics, r"Total frames rendered:\s*(\d+)"),
            "view_jank": number(graphics, r"Janky frames:\s*(\d+)"),
        }

    emulator = read("getprop", "ro.kernel.qemu").strip() == "1"
    first = sample()
    start = time.monotonic()
    time.sleep(duration)
    last = sample()
    result = {"emulator": emulator, "elapsed_s": time.monotonic() - start,
              "first": first, "last": last, "device_charge_used_uah": None}
    if (not emulator and first["pid"] == last["pid"]
            and not first["powered"] and not last["powered"]):
        a, b = first["charge_uah"], last["charge_uah"]
        if a and b and a > b > 0:
            result["device_charge_used_uah"] = a - b
    return result


def feeds():
    """Count authenticated HTTP bytes on loopback, outside SSH and any VPN."""
    from http.client import parse_headers
    from io import BytesIO
    import runpy
    import socket

    fixture = runpy.run_path(str(Path(__file__).with_name("test-hq-attention.py")))

    def sample(server, path, checks, conditional):
        tag = None
        total = payload = unchanged = 0
        for _ in range(checks):
            lines = [f"GET {path} HTTP/1.1", f"Host: 127.0.0.1:{server.server_port}",
                     "Connection: close", f"Authorization: Bearer {fixture['TOKEN']}"]
            if conditional and tag:
                lines.append(f"If-None-Match: {tag}")
            request = ("\r\n".join(lines) + "\r\n\r\n").encode()
            with socket.create_connection(server.server_address, timeout=5) as conn:
                conn.sendall(request)
                with conn.makefile("rb") as output:
                    response = output.read()
            wire = BytesIO(response)
            status = int(wire.readline().split()[1])
            headers = parse_headers(wire)
            body = wire.read()
            expected = 304 if conditional and tag else 200
            if status != expected or not headers["ETag"] or (status == 304 and (body or tag != headers["ETag"])):
                raise ValueError(f"Unexpected response for {path}: {status}, expected {expected}")
            tag = headers["ETag"]
            unchanged += status == 304
            total += len(request) + len(response)
            payload += len(body)
        return dict(checks=checks, unchanged=unchanged, http_bytes=total, json_bytes=payload)

    with fixture["fixture"]() as server, fixture["workspace_feeds"](server):
        return {path: {"full": sample(server, path, checks, False),
                       "conditional": sample(server, path, checks, True)}
                for path, checks in [(fixture["LIVE"], 60), ("/v1/review", 30), ("/v1/today", 4)]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--layouts", type=Path, metavar="COLLIE")
    mode.add_argument("--android", action="store_true")
    mode.add_argument("--feeds", action="store_true", help="Count HTTP bytes in fixed local HQ snapshots")
    parser.add_argument("--rounds", type=int, default=250)
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--serial")
    parser.add_argument("--package", default="io.github.seavenly.collie",
                        choices=["io.github.seavenly.collie", "dev.collie.prototype"])
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if min(args.runs, args.seconds, args.rounds) <= 0:
        parser.error("Measurement counts and duration must be positive")
    if args.layouts and args.rounds > 10_000:
        parser.error("Use at most 10,000 rounds per run")
    if args.layouts:
        data = layouts(args.layouts, args.rounds, args.runs)
    elif args.feeds:
        data = feeds()
    else:
        data = device(args.serial, args.seconds, args.package)
    text = json.dumps(data, indent=2)
    if args.output:
        args.output.write_text(text + "\n")
    print(text)


if __name__ == "__main__":
    main()
