#!/usr/bin/env bash
# Render assets/icon.png into assets/Collie.icns, the icon package-mac.sh puts
# in every bundle, and assets/logo.png, the logo beside Collie's name in the
# window. Run it after updating the source PNG and commit all three files.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -s)" != Darwin ]]; then
  # On the Linux release host, package the same standard PNG representations.
  # Each ICNS record starts with its four-byte type and inclusive big-endian length.
  node <<'JS'
const {execFileSync} = require("node:child_process");
const fs = require("node:fs");
const source = "assets/icon.png";
const png = fs.readFileSync(source);
if (png.readUInt32BE(16) !== 1024 || png.readUInt32BE(20) !== 1024 || png[25] !== 6)
  throw Error("Use a 1024 × 1024 RGBA PNG for assets/icon.png.");
function render(size, crop = "") {
  return execFileSync("ffmpeg", ["-loglevel", "error", "-i", source, "-vf",
    crop + "scale=" + size + ":" + size + ":flags=lanczos,format=rgba",
    "-frames:v", "1", "-f", "image2pipe", "-vcodec", "png", "-"], {maxBuffer: 8388608});
}
function record(tag, data) {
  const header = Buffer.alloc(8);
  header.write(tag);
  header.writeUInt32BE(data.length + 8, 4);
  return Buffer.concat([header, data]);
}
const sizes = {icp4:16, icp5:32, ic07:128, ic08:256, ic09:512,
               ic11:32, ic12:64, ic13:256, ic14:512, ic10:1024};
const icons = Object.entries(sizes).map(([tag, size]) => record(tag, size === 1024 ? png : render(size)));
fs.writeFileSync("assets/Collie.icns", record("icns", Buffer.concat(icons)));
fs.writeFileSync("assets/logo.png", render(104, "crop=824:824:100:100,"));
JS
  exit 0
fi
source=assets/icon.png
[[ "$(sips -g pixelWidth -g pixelHeight -g hasAlpha "$source" | awk '/pixelWidth|pixelHeight|hasAlpha/ { print $2 }' | tr '\n' ' ')" == "1024 1024 yes " ]] ||
  { echo "Use a 1024 × 1024 RGBA PNG for assets/icon.png." >&2; exit 70; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

iconset="$work/Collie.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$source" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$source" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o assets/Collie.icns
# Remove the source's 100-pixel inset for the window logo. Its 104 pixels
# cover 26 points at 4x.
sips --cropToHeightWidth 824 824 --cropOffset 100 100 "$source" --out "$work/tile.png" >/dev/null
sips -z 104 104 "$work/tile.png" --out assets/logo.png >/dev/null
echo "assets/Collie.icns"
echo "assets/logo.png"
