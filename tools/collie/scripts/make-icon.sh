#!/usr/bin/env bash
# Render assets/icon.png into assets/Collie.icns, the icon package-mac.sh puts
# in every bundle, and assets/logo.png, the logo beside Collie's name in the
# window. Run it after updating the source PNG and commit all three files.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo "Build the icon on a Mac: it needs sips and iconutil." >&2; exit 69; }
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
