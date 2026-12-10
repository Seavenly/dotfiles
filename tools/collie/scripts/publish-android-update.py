#!/usr/bin/env python3
"""Publish a signed ARM64 Collie APK to the loopback preview and update feed."""

import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile


MANIFEST = "collie-android-latest.json"
MAX_BYTES = 128 * 1024 * 1024
VERSION = r"[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}"
RELEASE_FILE = re.compile(rf"collie-android-{VERSION}-arm64-v8a\.apk|install-{VERSION}\.html")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def replace(path, write):
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as pending:
        interim = Path(pending.name)
        try:
            write(pending)
            pending.flush()
            os.fsync(pending.fileno())
            os.fchmod(pending.fileno(), 0o644)
            os.replace(interim, path)
        finally:
            interim.unlink(missing_ok=True)


def write_preview(directory, version, filename):
    head = f"""<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Collie {version} for Android</title>
"""
    install_page = directory / f"install-{version}.html"
    install_html = (
        f'{head}<h1>Collie {version} for Android</h1>\n'
        f'<p><a href="{filename}" download>Download signed Android APK</a></p>\n'
    )
    index_html = (
        f'{head}<h1>Collie Android</h1>\n'
        f'<p><a href="{filename}" download>Download Collie {version} for Android</a></p>\n'
    )
    replace(install_page, lambda pending: pending.write(install_html.encode()))
    replace(directory / "index.html", lambda pending: pending.write(index_html.encode()))
    return install_page


def remove_old_releases(directory, current):
    for path in directory.iterdir():
        if (
            path not in current
            and RELEASE_FILE.fullmatch(path.name)
            and (path.is_symlink() or path.is_file())
        ):
            path.unlink()


def publish(apk, directory, tools, certificate):
    badging = subprocess.check_output([tools / "aapt2", "dump", "badging", apk], text=True)
    package = re.search(
        r"^package: name='dev\.collie\.prototype' versionCode='([0-9]+)' "
        rf"versionName='({VERSION})'",
        badging,
    )
    if not package or "native-code: 'arm64-v8a'" not in badging:
        raise ValueError("Expected a Collie Android ARM64 APK")
    code, version = int(package[1]), package[2]
    if not 0 < code <= 2**31 - 1 or not 0 < apk.stat().st_size <= MAX_BYTES:
        raise ValueError("Invalid release version code or size")
    signing = subprocess.check_output(
        [tools / "apksigner", "verify", "--print-certs", apk], text=True,
    )
    if re.findall(r"certificate SHA-256 digest: ([0-9a-f]+)", signing) != [certificate]:
        raise ValueError("APK signing certificate does not match the expected certificate")
    subprocess.run([tools / "zipalign", "-c", "-P", "16", "4", apk], check=True)
    sha = digest(apk)
    destination = directory / f"collie-android-{version}-arm64-v8a.apk"
    manifest = directory / MANIFEST
    with (directory / ".collie-update.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if manifest.exists():
            previous = json.loads(manifest.read_text())
            if previous["versionCode"] > code or (
                previous["versionCode"] == code and previous["sha256"] != sha
            ):
                raise ValueError("The update feed already contains this version or a newer one")
        if destination.exists():
            if digest(destination) != sha:
                raise ValueError("An APK with this version already has different bytes")
        else:
            with apk.open("rb") as source:
                replace(destination, lambda pending: shutil.copyfileobj(source, pending))
        install_page = write_preview(directory, version, destination.name)
        data = {"version": version, "versionCode": code, "bytes": destination.stat().st_size, "sha256": sha}
        replace(manifest, lambda pending: pending.write((json.dumps(data) + "\n").encode()))
        remove_old_releases(directory, {destination, install_page})
    return destination


if __name__ == "__main__":
    arguments = argparse.ArgumentParser(description=__doc__)
    arguments.add_argument("apk", type=Path)
    arguments.add_argument("feed_directory", type=Path)
    arguments.add_argument("--build-tools", required=True, type=Path)
    arguments.add_argument("--certificate-sha256", required=True)
    args = arguments.parse_args()
    try:
        print(publish(args.apk, args.feed_directory, args.build_tools, args.certificate_sha256))
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        arguments.exit(1, f"{error}\n")
