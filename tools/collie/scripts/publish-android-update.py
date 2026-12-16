#!/usr/bin/env python3
"""Publish or verify a signed ARM64 Collie APK on the loopback update feed."""

import argparse
from contextlib import contextmanager
import fcntl
import gzip
import hashlib
from http.client import HTTPConnection, HTTPException
import json
import os
from pathlib import Path
import re
import shutil
from string import Template
import subprocess
import sys
import tempfile
import zlib


MANIFEST = "collie-android-latest.json"
MAX_BYTES = 128 * 1024 * 1024
VERSION = r"[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}"
RELEASE_FILE = re.compile(rf"collie-android-{VERSION}-arm64-v8a\.apk(?:\.gz)?|install-{VERSION}\.html")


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


@contextmanager
def rollback_on_failure(directory, paths):
    """Keep the previous release available until the live phone endpoints pass."""
    # All writes use atomic replacement. Same-filesystem links retain the old
    # bytes without copying another APK, even when republishing the same build.
    with tempfile.TemporaryDirectory(dir=directory, prefix=".rollback-") as name:
        backup = Path(name)
        for path in paths:
            if path.exists():
                os.link(path, backup / path.name)
        try:
            yield
        except BaseException:
            for path in paths:
                saved = backup / path.name
                if saved.exists():
                    os.replace(saved, path)
                else:
                    path.unlink(missing_ok=True)
            raise


def write_preview(directory, data, filename):
    template = Template(Path(__file__).with_name("android-download.html").read_text())
    page = template.substitute(
        version=data["version"], filename=filename, code=data["versionCode"],
        size=f'{data["bytes"] / 1_000_000:.1f} MB', sha256=data["sha256"], bytes=f'{data["bytes"]:,}',
    ).encode()
    install_page = directory / f'install-{data["version"]}.html'
    replace(install_page, lambda pending: pending.write(page))
    replace(directory / "index.html", lambda pending: pending.write(page))
    return install_page


def remove_old_releases(directory, current):
    for path in directory.iterdir():
        if (
            path not in current
            and RELEASE_FILE.fullmatch(path.name)
            and (path.is_symlink() or path.is_file())
        ):
            path.unlink()


def write_compressed(apk, pending):
    # Preserve the aligned, signed APK byte for byte for direct native loading.
    with apk.open("rb") as source, gzip.GzipFile(
        filename="", fileobj=pending, mode="wb", compresslevel=6, mtime=0,
    ) as archive:
        shutil.copyfileobj(source, archive)


def verify_compressed(response, expected):
    if response.status != 200 or response.length != expected["gzipBytes"]:
        raise ValueError("Invalid compressed APK response")
    sha = hashlib.sha256()
    remaining = expected["bytes"]
    try:
        with gzip.GzipFile(fileobj=response, mode="rb") as archive:
            while chunk := archive.read(65536):
                remaining -= len(chunk)
                if remaining < 0:
                    raise ValueError("Oversized compressed APK")
                sha.update(chunk)
    except (OSError, EOFError, zlib.error) as error:
        raise ValueError("Could not decode compressed APK") from error
    if remaining or sha.hexdigest() != expected["sha256"]:
        raise ValueError("Served compressed APK does not match the signed build")


def verify_resume(connection, path, headers, directory):
    """Exercise the phone's continuation request when the server offers it."""
    if directory is None or headers.get("Accept-Ranges", "").lower() != "bytes":
        return
    tag = headers.get("ETag", "")
    if not (3 <= len(tag) <= 128 and tag.startswith('"') and tag.endswith('"')):
        raise ValueError(f"Missing strong validator for resume of {path}")
    size = int(headers["Content-Length"])
    offset = max(size // 2, size - 65536)
    with (directory / Path(path).name).open("rb") as source:
        source.seek(offset)
        tail = source.read()
    connection.request("GET", path, headers={"Range": f"bytes={offset}-", "If-Range": tag})
    with connection.getresponse() as part:
        if (part.status != 206 or part.length != size - offset
                or part.headers.get("ETag") != tag
                or part.headers.get("Content-Range") != f"bytes {offset}-{size-1}/{size}"
                or part.read() != tail):
            raise ValueError(f"Served bytes failed resume verification for {path}")


def verify_pages(connection, prefix, expected, directory):
    """The browser fallback must offer the same build as Check for updates."""
    version = expected["version"]
    page = (directory / "index.html").read_bytes()
    link = f'href="collie-android-{version}-arm64-v8a.apk"'.encode()
    if link not in page or expected["sha256"].encode() not in page:
        raise ValueError("The download page does not identify the verified APK")
    for route in ("/", "/index.html", f"/install-{version}.html"):
        connection.request("GET", prefix + route)
        with connection.getresponse() as response:
            if (response.status != 200 or response.headers.get_content_type() != "text/html"
                    or response.read(len(page) + 1) != page):
                raise ValueError(f"Served download page is missing or stale at {prefix}{route}")


def verify_served(expected, port=18766, prefix="", *, directory=None):
    """Check the VM end of the phone's SSH forward, including the actual APK."""
    connection = HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        connection.request("GET", f"{prefix}/{MANIFEST}")
        with connection.getresponse() as response:
            raw = response.read(8193)
            if response.status != 200 or len(raw) > 8192 or json.loads(raw) != expected:
                raise ValueError("Served manifest does not match the published build")
        if directory is not None:
            verify_pages(connection, prefix, expected, directory)
        apk = f"{prefix}/collie-android-{expected['version']}-arm64-v8a.apk"
        connection.request("GET", apk)
        with connection.getresponse() as response:
            if response.status != 200 or response.length != expected["bytes"] or (
                hashlib.file_digest(response, "sha256").hexdigest() != expected["sha256"]
            ):
                raise ValueError("Served APK does not match the signed build")
        verify_resume(connection, apk, response.headers, directory)
        if "gzipBytes" in expected:
            connection.request("GET", apk + ".gz")
            with connection.getresponse() as response:
                verify_compressed(response, expected)
            verify_resume(connection, apk + ".gz", response.headers, directory)
    finally:
        connection.close()


def verify_visuals(version):
    """Check the same shared UI on the release host before replacing any feed files."""
    root = Path(__file__).resolve().parents[1]
    state = Path.home() / ".local/state/collie/android-visuals"
    baseline = state / "reviewed"
    if not (baseline / "manifest.json").is_file():
        raise ValueError(f"Missing reviewed visual baseline at {baseline}. See android/README.md.")
    # The Android target cache can live on a different volume from the desktop client.
    target = Path(os.environ.get("COLLIE_DESKTOP_TARGET_DIR", root / "target")).resolve()
    subprocess.run(["rustup", "run", "1.99.1", "cargo", "build", "--locked", "--bin", "collie",
                    "--target-dir", target], cwd=root, check=True)
    report = state / f"comparison-{version}.html"
    subprocess.run([sys.executable, root / "scripts/component-gallery.py",
                    target / "debug/collie", report, "--screens", "--baseline", baseline],
                   cwd=root, check=True)


def signed_build(apk, tools, certificate, *, app):
    badging = subprocess.check_output([tools / "aapt2", "dump", "badging", apk], text=True)
    identifier = "io.github.seavenly.collie" if app else "dev.collie.prototype"
    package = re.search(
        rf"^package: name='{re.escape(identifier)}' versionCode='([0-9]+)' "
        rf"versionName='({VERSION})'",
        badging,
    )
    if not package or "native-code: 'arm64-v8a'" not in badging:
        raise ValueError("Expected a Collie Android ARM64 APK")
    if "android.permission.REQUEST_INSTALL_PACKAGES" in badging:
        raise ValueError("Collie updates must not request package installation privileges")
    code, version = int(package[1]), package[2]
    if not 0 < code <= 2**31 - 1 or not 0 < apk.stat().st_size <= MAX_BYTES:
        raise ValueError("Invalid release version code or size")
    signing = subprocess.check_output(
        [tools / "apksigner", "verify", "--print-certs", apk], text=True,
    )
    if re.findall(r"certificate SHA-256 digest: ([0-9a-f]+)", signing) != [certificate]:
        raise ValueError("APK signing certificate does not match the expected certificate")
    subprocess.run([tools / "zipalign", "-c", "-P", "16", "4", apk], check=True)
    return code, version, digest(apk)


def check_live(apk, directory, tools, certificate, *, app=False):
    """Compare a known signed APK with the current feed without publishing."""
    code, version, sha = signed_build(apk, tools, certificate, app=app)
    if app:
        directory = directory / "app"
    data = json.loads((directory / MANIFEST).read_text())
    expected = dict(version=version, versionCode=code, bytes=apk.stat().st_size, sha256=sha)
    if isinstance(data, dict) and data.get("versionCode") != code:
        raise ValueError(f"Live feed has code {data.get('versionCode')!r}. "
                         f"The supplied signed build is {version} (code {code}).")
    if not isinstance(data, dict) or any(data.get(k) != v for k, v in expected.items()):
        raise ValueError("Update manifest does not match the supplied signed build")
    if "gzipBytes" in data and not (
        type(data["gzipBytes"]) is int and 0 < data["gzipBytes"] < expected["bytes"]
    ):
        raise ValueError("Invalid compressed size in update manifest")
    verify_served(data, prefix="/app" if app else "", directory=directory)
    return f"Verified live feed against signed build {version} (code {code})"


def publish(apk, directory, tools, certificate, *, live=False, app=False):
    code, version, sha = signed_build(apk, tools, certificate, app=app)
    if live:
        verify_visuals(version)
        if digest(apk) != sha:
            raise ValueError("APK changed during visual checks. Retry with the verified artifact.")
    if app:
        directory = directory / "app"
        directory.mkdir(exist_ok=True)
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
        compact = directory / (destination.name + ".gz")
        paths = (manifest, directory / "index.html", directory / f"install-{version}.html",
                 compact, destination)
        with rollback_on_failure(directory, paths):
            if destination.exists():
                if digest(destination) != sha:
                    raise ValueError("An APK with this version already has different bytes")
            else:
                with apk.open("rb") as source:
                    replace(destination, lambda pending: shutil.copyfileobj(source, pending))
            if digest(destination) != sha:
                raise ValueError("The staged APK differs from the verified release")
            data = {"version": version, "versionCode": code, "bytes": destination.stat().st_size, "sha256": sha}
            replace(compact, lambda pending: write_compressed(destination, pending))
            install_page = write_preview(directory, data, destination.name)
            current = {destination, install_page}
            if compact.stat().st_size < data["bytes"]:
                data["gzipBytes"] = compact.stat().st_size
                current.add(compact)
            replace(manifest, lambda pending: pending.write((json.dumps(data) + "\n").encode()))
            if live:
                verify_served(data, prefix="/app" if app else "", directory=directory)
                print(f"Verified Check for updates over loopback: {version} (code {code})")
        remove_old_releases(directory, current)
    return destination


if __name__ == "__main__":
    arguments = argparse.ArgumentParser(description=__doc__)
    arguments.add_argument("apk", type=Path)
    arguments.add_argument("feed_directory", type=Path, nargs="?")
    arguments.add_argument("--app", action="store_true", help="Use the separate app/ feed for the current package")
    mode = arguments.add_mutually_exclusive_group()
    mode.add_argument("--check-live", action="store_true",
                      help="Verify the supplied signed APK against the live feed without writing")
    mode.add_argument("--live", action="store_true",
                      help="Publish to the VM update service and verify its HTTP responses")
    arguments.add_argument("--build-tools", required=True, type=Path)
    arguments.add_argument("--certificate-sha256")
    args = arguments.parse_args()
    try:
        if args.live or args.check_live:
            if args.feed_directory or args.certificate_sha256:
                arguments.error("Live checks use the VM feed directory and pinned signing certificate")
            args.feed_directory = Path.home() / ".local/share/collie/android-releases"
            pin = Path.home() / ".config/collie/android-signing.sha256"
            args.certificate_sha256 = pin.read_text().strip()
        elif not args.feed_directory or not args.certificate_sha256:
            arguments.error("provide --live or both feed_directory and --certificate-sha256")
        inputs = (args.apk, args.feed_directory, args.build_tools, args.certificate_sha256)
        if args.check_live:
            print(check_live(*inputs, app=args.app))
        else:
            print(publish(*inputs, live=args.live, app=args.app))
    except (OSError, ValueError, HTTPException, subprocess.CalledProcessError) as error:
        arguments.exit(1, f"{error}\n")
