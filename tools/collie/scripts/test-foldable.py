#!/usr/bin/env python3
"""Exercise the shared Fold layouts, including live resize and input recovery."""

import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def check(binary, out):
    scripts = Path(__file__).resolve().parent
    # A live session or an inherited proof selector can silently change the test.
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("REX_", "RUNE_REX_", "COLLIE_"))}
    with tempfile.TemporaryDirectory(prefix="fold-") as home:
        env.update(HOME=home, XDG_CONFIG_HOME=f"{home}/config",
                   XDG_STATE_HOME=f"{home}/state", XDG_CACHE_HOME=f"{home}/cache")

        def run(*args, **extra):
            subprocess.run(args, cwd=out, env={**env, **extra}, check=True)

        for name in ("DRAWER_MOTION", "COMPOSER_MOTION", "STATUS_MOTION",
                     "DRAWER_MENU", "FOLDED_TERMINAL", "RESPONSIVE"):
            run(binary, "--proof", out / name.lower(), COLLIE_DEMO="1",
                **{f"COLLIE_{name}_PROOF": "1"})
        for mode in ("unfold", "pan", "ime", "search", "ui-scale"):
            run(sys.executable, scripts / "test-terminal-exit.py", binary, f"--{mode}")
        run(sys.executable, scripts / "test-usage.py", binary, out / "usage")
        folded_receipt = out / "receipts/phone-composer-retry-folded-125.png"
        folded_receipt.unlink(missing_ok=True)
        run(sys.executable, scripts / "test-catalog-recovery.py", binary,
            out / "receipts", "composer-ack", COLLIE_FOLDED_COMPOSER_RECEIPTS_PROOF="1")
        if not folded_receipt.is_file():
            raise RuntimeError("The receipt test skipped the folded composer at 125%")
        run(sys.executable, scripts / "test-catalog-recovery.py", binary,
            out / "preview", "preview-retry")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    check(args.binary.resolve(strict=True), args.output.resolve())
