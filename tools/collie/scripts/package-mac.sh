#!/usr/bin/env bash
# Assemble a signed, versioned app from the local native build.
set -euo pipefail
source_dir=$(cd "$(dirname "$0")/.." && pwd)
usage() {
  cat <<USAGE
Usage: $0 --socket PATH [--hq-token FILE --rex-cli PATH] [--hq-port PORT]
          [--binary PATH] [--output PATH.app]
       $0 --ssh HOST [--remote-socket PATH] [--ssh-config FILE]
          [--hq-token FILE] [--hq-port PORT] [--binary PATH] [--output PATH.app]
       $0 --demo [--binary PATH] [--output PATH.app]
       $0 --from-app OLD.app [--binary PATH] [--output PATH.app]

Use a connected Rex socket, a local Unix socket, or an existing SSH host or alias.
Use --from-app to keep an existing bundle's connection settings in a new version.
USAGE
}
socket='' ssh_host='' ssh_config='' remote_socket='' token='' client='' output='' binary='' demo='' previous='' port=8765 custom_port=''
while (($#)); do
  case "$1" in
    --socket) socket=${2:?Missing Unix socket path}; shift 2 ;;
    --ssh) ssh_host=${2:?Missing SSH host}; shift 2 ;;
    --ssh-config) ssh_config=${2:?Missing SSH config path}; shift 2 ;;
    --remote-socket) remote_socket=${2:?Missing remote Rex socket path}; shift 2 ;;
    --hq-token) token=${2:?Missing HQ token file}; shift 2 ;;
    --rex-cli) client=${2:?Missing Rex CLI path}; shift 2 ;;
    --hq-port) port=${2:?Missing HQ port}; custom_port=1; shift 2 ;;
    --binary) binary=${2:?Missing native binary path}; shift 2 ;;
    --output) output=${2:?Missing app destination}; shift 2 ;;
    --demo) demo=1; shift ;;
    --from-app) previous=${2:?Missing prior app path}; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 64 ;;
  esac
done
[[ "$(uname -s)" == Darwin ]] || { echo "Build the app bundle on your Mac." >&2; exit 69; }
if [[ -n "$previous" ]]; then
  [[ -z "$socket$ssh_host$ssh_config$remote_socket$token$client$demo$custom_port" ]] ||
    { echo "Use --from-app by itself for connection settings." >&2; exit 64; }
  exec python3 - "$source_dir/scripts/package-mac.sh" "$previous" "$binary" "$output" <<'PYTHON'
import json
import os
from pathlib import Path
import sys

script, previous, binary, output = sys.argv[1:]
bundle = Path(previous)
settings = bundle / "Contents" / "Resources" / "collie.json"
if not settings.exists():
    # A bundle packaged as Rune Rex, before the rename to Collie.
    settings = settings.with_name("rune-rex.json")

def invalid():
    sys.exit("Could not read connection settings from the existing Collie app.")

try:
    with settings.open("rb") as stream:
        contents = stream.read(65537)
    if len(contents) > 65536 or bundle.suffix != ".app":
        invalid()
    data = json.loads(contents)
except (OSError, ValueError, UnicodeError, RecursionError):
    invalid()
if not isinstance(data, dict):
    invalid()

args = [script]

def include(flag, value, optional=False):
    if optional and value is None:
        return
    if not isinstance(value, str) or not value or "\0" in value:
        invalid()
    args.extend((flag, value))

demo, local, ssh, hq = (data.get(key) for key in ("demo", "socket", "ssh", "hq"))
if (demo is not None and not isinstance(demo, bool)
        or sum((demo is True, local is not None, ssh is not None)) != 1):
    invalid()
if demo:
    if hq is not None:
        invalid()
    args.append("--demo")
elif local is not None:
    include("--socket", local)
else:
    if not isinstance(ssh, dict):
        invalid()
    include("--ssh", ssh.get("host"))
    include("--remote-socket", ssh.get("socket"), optional=True)
    include("--ssh-config", ssh.get("config"), optional=True)
if hq is not None:
    if not isinstance(hq, dict):
        invalid()
    include("--hq-token", hq.get("token"))
    include("--rex-cli", hq.get("client"), optional=True)
    if "port" in hq:
        if type(hq["port"]) is not int:
            invalid()
        args.extend(("--hq-port", str(hq["port"])))
if binary:
    include("--binary", binary)
if output:
    include("--output", output)
os.execv(script, args)
PYTHON
fi
if [[ -n "$demo" ]]; then
  [[ -z "$socket$ssh_host$ssh_config$remote_socket$token$client" ]] || { usage >&2; exit 64; }
elif [[ -n "$ssh_host" ]]; then
  [[ -z "$socket$client" && "$ssh_host" != -* && "$ssh_host" != *[[:space:]]* ]] || { usage >&2; exit 64; }
  remote_socket=${remote_socket:-/run/user/1000/rex/server.sock}
  [[ "$remote_socket" == /* && "$remote_socket" != *:* ]] ||
    { echo "Use an absolute remote Rex socket path without a colon." >&2; exit 64; }
  [[ -z "$ssh_config" || ( "$ssh_config" == /* && -r "$ssh_config" ) ]] ||
    { echo "Use a readable, absolute SSH config path." >&2; exit 64; }
  [[ -z "$token" || ( "$token" == /* && -r "$token" ) ]] ||
    { echo "Use a readable, absolute Mac HQ token path." >&2; exit 64; }
else
  [[ -z "$ssh_config$remote_socket" ]] || { usage >&2; exit 64; }
  [[ "$socket" == /* ]] || { echo "Use an absolute Unix socket path." >&2; exit 64; }
  if [[ -n "$token" || -n "$client" ]]; then
    [[ "$token" == /* && -r "$token" && "$client" == /* && -x "$client" ]] ||
      { echo "Use readable, absolute paths for the Mac HQ token file and executable Rex CLI." >&2; exit 64; }
  fi
fi
[[ "$port" =~ ^[1-9][0-9]{0,4}$ && "$port" -le 65535 ]] || { echo "Invalid HQ server port." >&2; exit 64; }
version=$(awk -F '"' '/^version = "/ { print $2; exit }' "$source_dir/Cargo.toml")
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid app version." >&2; exit 65; }
output=${output:-"$HOME/Applications/Collie $version.app"}
[[ "$output" == /* && "$output" == *.app ]] || { echo "Output must be an absolute .app path." >&2; exit 64; }
[[ ! -e "$output" ]] || { echo "An app already exists at $output" >&2; exit 73; }
if [[ -z "$binary" ]]; then
  (
    cd "$source_dir"
    ./scripts/bootstrap.sh
    export ZIG="${ZIG:-$PWD/.deps/zig-0.17.0/zig}"
    rustup run 1.99.1 cargo build --locked --bin collie
  )
  target_dir=${CARGO_TARGET_DIR:-"$source_dir/target"}
  [[ "$target_dir" == /* ]] || target_dir="$source_dir/$target_dir"
  binary="$target_dir/debug/collie"
fi
[[ -x "$binary" ]] || { echo "The Collie binary is missing or not executable." >&2; exit 66; }
python3 - "$binary" "$version" <<'PYTHON'
import os
import subprocess
import sys

binary, version = sys.argv[1:]
try:
    output = subprocess.check_output([os.path.abspath(binary), "--version"], encoding="utf-8",
                                     stderr=subprocess.DEVNULL, timeout=4).strip()
except (OSError, subprocess.SubprocessError, UnicodeError):
    sys.exit("Cannot read the version of this Collie binary. Build the native binary from this source.")
if output != f"collie {version}":
    sys.exit(f"The Collie binary version does not match source version {version}.")
PYTHON
parent=$(dirname "$output")
mkdir -p "$parent"
stage=$(mktemp -d "$parent/.collie-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
bundle="$stage/Collie.app"
contents="$bundle/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources/scripts"
install -m 755 "$binary" "$contents/MacOS/collie"
install -m 755 "$source_dir/scripts/run-with-rex.sh" "$contents/Resources/scripts/run-with-rex.sh"
install -m 755 "$source_dir/scripts/forward-ssh.sh" "$contents/Resources/scripts/forward-ssh.sh"
# Built from assets/icon.png by scripts/make-icon.sh.
install -m 644 "$source_dir/assets/Collie.icns" "$contents/Resources/Collie.icns"
python3 - "$contents" "$version" "$socket" "$token" "$client" "$port" "$demo" "$ssh_host" "$ssh_config" "$remote_socket" <<'PY'
import json
from pathlib import Path
import plistlib
import sys

contents, version, socket, token, client, port, demo, ssh_host, ssh_config, remote_socket = sys.argv[1:]
contents = Path(contents)
info = {
    "CFBundleDevelopmentRegion": "en",
    "CFBundleDisplayName": "Collie",
    "CFBundleExecutable": "collie",
    "CFBundleIconFile": "Collie",
    "CFBundleIdentifier": "local.collie.desktop",
    "CFBundleInfoDictionaryVersion": "6.0",
    "CFBundleName": "Collie",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": version,
    "CFBundleVersion": version,
    "CFBundleURLTypes": [{
        "CFBundleTypeRole": "Viewer",
        "CFBundleURLName": "local.collie.report",
        "CFBundleURLSchemes": ["collie", "rune-rex"],
    }],
    "NSHighResolutionCapable": True,
    # The meeting recorder Collie starts records as Collie, and macOS refuses an app
    # without these descriptions instead of asking: the microphone gives silence, and
    # the call's audio is never recorded.
    "NSMicrophoneUsageDescription": "Collie records your meetings with the dotfiles recorder when you start it.",
    "NSAudioCaptureUsageDescription": "Collie records what your call apps play, so a meeting's transcript includes everyone on the call.",
}
settings = {"demo": bool(demo)}
if socket:
    settings["socket"] = socket
if ssh_host:
    settings["ssh"] = {"host": ssh_host, "socket": remote_socket}
    if ssh_config:
        settings["ssh"]["config"] = ssh_config
if token:
    settings["hq"] = {"token": token, "port": int(port)}
    if client:
        settings["hq"]["client"] = client
with (contents / "Info.plist").open("wb") as file:
    plistlib.dump(info, file)
with (contents / "Resources" / "collie.json").open("w", encoding="utf-8") as file:
    json.dump(settings, file)
PY
# A stable identity keeps macOS's grants, such as microphone access, across builds.
identity=${COLLIE_SIGN_IDENTITY:-Collie Local Signing}
if security find-identity -p codesigning 2>/dev/null | grep -Fq "\"$identity\""; then
  codesign --force --sign "$identity" "$bundle"
else
  echo "No \"$identity\" signing identity, so signing ad hoc: macOS forgets Collie's" \
    "microphone access with each build. Run scripts/signing-identity-mac.sh once." >&2
  codesign --force --sign - "$bundle"
fi
codesign --verify --strict "$bundle"
python3 - "$bundle" "$output" <<'PY'
import os
import sys

source, output = sys.argv[1:]
if os.path.lexists(output):
    sys.exit(f"An app already exists at {output}")
os.rename(source, output)
PY
printf '%s\n' "$output"
