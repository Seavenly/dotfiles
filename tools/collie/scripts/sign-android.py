#!/usr/bin/env python3
"""Sign a staged APK. Release builds must match the established certificate."""
import argparse
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import tempfile


def private_file(path):
    info = path.stat()
    if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
        raise ValueError(f"Expected an owner-only file (chmod 600): {path}")


def development_key(directory):
    # Create a complete pair before making it visible to concurrent builds.
    directory.parent.mkdir(parents=True, exist_ok=True)
    if directory.exists():
        return
    with tempfile.TemporaryDirectory(dir=directory.parent) as temp:
        pair = Path(temp) / "debug"
        pair.mkdir(mode=0o700)
        password = pair / "password"
        password.write_text(secrets.token_hex(32) + "\n")
        subprocess.run([
            "keytool", "-genkeypair", "-noprompt", "-storetype", "PKCS12",
            "-keystore", pair / "key.p12", "-storepass:file", password,
            "-alias", "collie-dev", "-keyalg", "RSA", "-keysize", "3072",
            "-validity", "10000", "-dname", "CN=Collie Development",
        ], check=True)
        try:
            pair.rename(directory)
        except OSError:
            if not directory.is_dir():
                raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=["dev", "release"])
    parser.add_argument("apksigner", type=Path)
    parser.add_argument("cache", type=Path)
    parser.add_argument("unsigned", type=Path)
    parser.add_argument("signed", type=Path)
    args = parser.parse_args()
    os.umask(0o077)
    config = Path.home() / ".config/collie"
    pin = None
    if args.profile == "release":
        pin = (config / "android-signing.sha256").read_text().strip().lower()
        if not re.fullmatch("[0-9a-f]{64}", pin):
            raise ValueError("Invalid Android release signer pin")
        directory = config / "android-signing"
    else:
        directory = args.cache / "development-signing"
        if not os.environ.get("COLLIE_ANDROID_KEYSTORE"):
            development_key(directory)

    key = Path(os.environ.get("COLLIE_ANDROID_KEYSTORE") or directory / "key.p12")
    password = Path(os.environ.get("COLLIE_ANDROID_PASSWORD_FILE") or directory / "password")
    private_file(key)
    private_file(password)
    if len(password.read_bytes().splitlines()) != 1 or len(password.read_bytes().strip()) < 16:
        raise ValueError("Use a single strong keystore password of at least 16 characters")
    with tempfile.TemporaryDirectory(dir=args.signed.parent) as temp:
        apk = Path(temp) / "signed.apk"
        subprocess.run([
            args.apksigner, "sign", "--ks", key, "--ks-pass", f"file:{password}",
            "--v4-signing-enabled", "false",
            "--out", apk, args.unsigned,
        ], check=True)
        report = subprocess.check_output(
            [args.apksigner, "verify", "--print-certs", apk], text=True)
        certs = re.findall(r"^Signer #\d+ certificate SHA-256 digest: ([0-9a-f]+)$", report, re.M)
        if pin and certs != [pin]:
            raise ValueError("Android release signer differs from the pinned certificate")
        apk.replace(args.signed)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"Android signing failed: {error}")
