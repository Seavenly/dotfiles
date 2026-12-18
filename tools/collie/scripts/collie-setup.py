#!/usr/bin/env python3
"""Print one Collie Android setup code on the target SSH host. Check HQ before pairing."""
import argparse
import json
import os
import pwd
import re
import socket
import subprocess
import sys
import time
from contextlib import closing
from http.client import HTTPConnection, HTTPException
from pathlib import Path


def run(*cmd):
    return subprocess.check_output(cmd, text=True, timeout=10).strip()


def netbird_host():
    try:
        return json.loads(run("netbird", "status", "--json"))["netbirdIp"].split("/")[0]
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, TypeError, AttributeError):
        return ""


DEFAULT_TOKEN = Path.home() / ".local/state/collie-hq/token"


def hq_ready(port, token_file):
    """Check the loopback API directly. Never follow redirects or HTTP proxies."""
    try:
        token = token_file.read_text().strip()
        if not re.fullmatch("[0-9a-fA-F]{64}", token):
            return False
        with closing(HTTPConnection("127.0.0.1", port, timeout=4)) as client:
            client.request("GET", "/v1/attention?scope=live", headers={"Authorization": "Bearer " + token})
            response = client.getresponse()
            return response.status == 200 and response.getheader("Content-Type", "").startswith("application/json")
    except (OSError, HTTPException, ValueError):
        return False


def install_hq():
    scripts = Path(__file__).resolve().parent
    if not (scripts / "hq-host.py").is_file():
        sys.exit("Run --install-hq from a complete tools/collie/scripts checkout.")
    if sys.platform == "darwin":
        subprocess.run(["bash", scripts / "install-hq-mac.sh"], stdout=sys.stderr, check=True)
    elif sys.platform.startswith("linux"):
        # Follow the repository's systemd user installation. Don't overwrite a
        # stopped installation or switch an existing service to another build.
        home = Path.home()
        unit = home / ".config/systemd/user/collie-hq.service"
        binary = home / ".local/bin/collie-hq"
        if not unit.exists():
            if binary.exists() or unit.is_symlink() or binary.is_symlink():
                sys.exit("Existing HQ installation found. Restore its user service before pairing.")
            run("/usr/bin/python3", "-c", "import sys; sys.exit(sys.version_info < (3, 10))")
            for module in sorted(scripts.glob("hq_*.py")):
                run("install", "-Dm644", str(module), str(binary.parent / module.name))
            run("install", "-Dm755", str(scripts / "hq-host.py"), str(binary))
            run("install", "-Dm644", str(scripts / unit.name), str(unit))
            run("systemctl", "--user", "daemon-reload")
        run("systemctl", "--user", "enable", "--now", "collie-hq.service")
    else:
        sys.exit("Automatic installation supports Linux with systemd or macOS. Start HQ manually.")


def ensure_hq(args):
    if args.skip_hq_check or hq_ready(args.hq_port, args.hq_token_file):
        return
    try:
        with socket.create_connection(("127.0.0.1", args.hq_port), timeout=1):
            sys.exit("The HQ port is occupied but authentication failed. Check the existing service and token.")
    except ConnectionRefusedError:
        pass
    if args.hq_port != 8765 or args.hq_token_file != DEFAULT_TOKEN:
        sys.exit("Start the custom HQ service and check its token file before pairing.")
    install = args.install_hq
    if not install and sys.stdin.isatty():
        print("HQ is offline. Install or start the user service from this checkout? [y/N] ",
              file=sys.stderr, end="", flush=True)
        install = sys.stdin.readline().strip().lower() in ("y", "yes")
    if not install:
        sys.exit("HQ is offline. Run collie-setup.py --install-hq from the Collie checkout to install or start it.")
    install_hq()
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if hq_ready(args.hq_port, args.hq_token_file):
            return
        time.sleep(.3)
    sys.exit("HQ did not become ready. Check the user service log, then rerun setup.")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--host", help="SSH address reachable from the phone (default NetBird IP)")
    p.add_argument("--name", default=socket.gethostname().split(".")[0][:32])
    p.add_argument("--port", type=int, default=22)
    p.add_argument("--socket", type=Path, help="override rex whoami's Unix socket")
    p.add_argument("--host-key", type=Path, default=Path("/etc/ssh/ssh_host_ed25519_key.pub"))
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--install-hq", action="store_true", help="install or start HQ if offline")
    mode.add_argument("--skip-hq-check", action="store_true", help="skip the host check for manual terminal-only setup")
    mode.add_argument("--include-hq", action="store_true", help="legacy only: print a secret token for private transfer")
    p.add_argument("--hq-port", type=int, default=8765)
    p.add_argument("--hq-token-file", type=Path, default=DEFAULT_TOKEN)
    p.add_argument("--qr", action="store_true", help="display the non-secret setup code as a QR in the terminal")
    a = p.parse_args()
    if a.qr:
        if a.include_hq:
            p.error("QR setup cannot include private HQ credentials.")
        try:
            import segno
        except ImportError:
            p.error("QR display requires the optional segno package. Omit --qr for plain text.")
    host = a.host or netbird_host()
    if not host or not re.fullmatch(r"[a-zA-Z0-9._:][a-zA-Z0-9._:-]{0,252}", host):
        p.error("Pass --host with the SSH address reachable from your phone.")
    if not 0 < a.port <= 65535 or not 0 < a.hq_port <= 65535:
        p.error("Use ports from 1 to 65535.")
    if not a.name.strip() or a.name != a.name.strip() or len(a.name) > 32 or not a.name.isprintable():
        p.error("Choose a server name of 1 to 32 characters.")
    path = a.socket
    if path is None:
        endpoint = json.loads(run("rex", "whoami", "--json"))["endpoint"]
        if not isinstance(endpoint, str) or not endpoint.startswith("unix:///"):
            p.error("Run as the Rex user or pass --socket /absolute/path/to/rex.sock.")
        path = Path(endpoint[len("unix://"):])
    if not path.is_absolute() or not path.is_socket() or ":" in str(path) or not str(path).isprintable():
        p.error("Expected a local Rex Unix socket. Check rex whoami --json.")
    if not a.host_key.is_file() or not a.host_key.name.endswith(".pub"):
        p.error("Pass --host-key with the path to this SSH server's Ed25519 public .pub file.")
    key = run("ssh-keygen", "-E", "sha256", "-lf", str(a.host_key.resolve()))
    if len(key.splitlines()) != 1 or not key.endswith("(ED25519)"):
        p.error("Expected a single Ed25519 SSH host public key.")
    data = dict(name=a.name, host=host, user=pwd.getpwuid(os.getuid()).pw_name,
                port=a.port, socket=str(path), fingerprint=key.split()[1])
    if not a.include_hq and (a.hq_port != 8765 or a.hq_token_file != DEFAULT_TOKEN):
        p.error("Automatic setup uses the standard HQ port and token. For custom HQ use manual settings.")
    ensure_hq(a)
    if a.include_hq:
        token = a.hq_token_file.read_text().strip()
        if not re.fullmatch("[0-9a-fA-F]{64}", token):
            p.error("Invalid HQ token file.")
        print("Private setup code contains the HQ token. Keep out of chat and logs.", file=sys.stderr)
        data.update(hq_port=a.hq_port, hq_token=token)
    code = "collie-v1:" + json.dumps(data, separators=(",", ":"))
    if a.qr:
        segno.make_qr(code, error="m").terminal(compact=True)
    else:
        print(code)


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, KeyError, ValueError, TypeError) as exc:
        sys.exit(f"Cannot read the server details ({type(exc).__name__}). Check rex whoami, SSH host key and HQ settings.")
