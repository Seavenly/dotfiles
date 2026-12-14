#!/usr/bin/env python3
"""Prepare the pinned AndroidX classes used by WebView startup."""

from hashlib import sha256
from pathlib import Path
import sys
from tempfile import NamedTemporaryFile
from urllib.request import urlopen
from zipfile import ZipFile


GOOGLE_MAVEN = "https://dl.google.com/dl/android/maven2/androidx"
DEPENDENCIES = (
    ("webkit", "1.16.0", "031706e8350a0b238aac2ed705189ec01267cdce02a3d51d8b6a13f41bab1201"),
    ("core", "1.1.0", "76c7cfbe596fe3c09a6983bf1c89e889299c08ac9a3b52ce5182a088d056647e"),
)


def fetch(cache, artifact, version, checksum):
    filename = f"{artifact}-{version}.aar"
    archive = cache / filename
    if archive.is_file() and sha256(archive.read_bytes()).hexdigest() == checksum:
        return archive

    with urlopen(f"{GOOGLE_MAVEN}/{artifact}/{artifact}/{version}/{filename}", timeout=30) as response:
        contents = response.read()
    if sha256(contents).hexdigest() != checksum:
        raise SystemExit(f"AndroidX {filename} does not match the pinned checksum")

    with NamedTemporaryFile(dir=cache, delete=False) as output:
        pending = Path(output.name)
        output.write(contents)
    pending.replace(archive)
    return archive


def main(cache, output):
    cache.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    for artifact, version, checksum in DEPENDENCIES:
        with ZipFile(fetch(cache, artifact, version, checksum)) as archive:
            (output / f"{artifact}.jar").write_bytes(archive.read("classes.jar"))
            if artifact == "webkit":
                license_name = "META-INF/androidx/webkit/webkit/LICENSE.txt"
                (output / "LICENSE.txt").write_bytes(archive.read(license_name))


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
