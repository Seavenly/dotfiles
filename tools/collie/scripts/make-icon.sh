#!/usr/bin/env bash
# Render assets/icon.svg into assets/Collie.icns, the icon package-mac.sh puts
# in every bundle. Run it after editing the SVG and commit both files.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ "$(uname -s)" == Darwin ]] || { echo "Build the icon on a Mac: it needs sips and iconutil." >&2; exit 69; }
chrome=${CHROME:-"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"}
[[ -x "$chrome" ]] || { echo "Set CHROME to a Chrome or Chromium binary to render the SVG." >&2; exit 69; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
printf '<!doctype html><style>html,body{margin:0;background:transparent}img{display:block;width:1024px;height:1024px}</style><img src="%s">' \
  "file://$PWD/assets/icon.svg" >"$work/icon.html"
"$chrome" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 \
  --default-background-color=00000000 --window-size=1024,1024 \
  --screenshot="$work/icon.png" "file://$work/icon.html" >/dev/null 2>&1
[[ "$(sips -g pixelWidth -g hasAlpha "$work/icon.png" | awk '/pixelWidth|hasAlpha/ { print $2 }' | tr '\n' ' ')" == "1024 yes " ]] ||
  { echo "Chrome did not render a transparent 1024-pixel icon." >&2; exit 70; }

iconset="$work/Collie.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$work/icon.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) "$work/icon.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o assets/Collie.icns
echo "assets/Collie.icns"
