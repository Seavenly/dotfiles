#!/usr/bin/env bash
# Create the local code-signing identity package-mac.sh signs Collie with, once per Mac.
#
# macOS keeps a grant such as microphone access against an app's signature. An ad hoc
# signature changes with every build, so each new Collie would be a stranger that must
# be allowed again, and until then records only silence. A self-signed certificate keeps
# the same signing identity across builds, so one Allow lasts. It never leaves this Mac:
# nothing trusts it, and it signs nothing but local builds.
set -euo pipefail
[[ "$(uname -s)" == Darwin ]] || { echo "Create the signing identity on your Mac." >&2; exit 69; }
name=${COLLIE_SIGN_IDENTITY:-Collie Local Signing}
keychain=${COLLIE_SIGN_KEYCHAIN:-$HOME/Library/Keychains/login.keychain-db}
if security find-identity -p codesigning "$keychain" | grep -Fq "\"$name\""; then
  echo "The signing identity \"$name\" is already in $keychain."
  exit 0
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat >"$work/request.cnf" <<CONFIG
[req]
distinguished_name = subject
x509_extensions = signing
prompt = no
[subject]
CN = $name
[signing]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
CONFIG
# The system's LibreSSL writes a PKCS #12 file `security` can import.
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -config "$work/request.cnf" \
  -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
password=$(/usr/bin/openssl rand -hex 16)
/usr/bin/openssl pkcs12 -export -name "$name" -inkey "$work/key.pem" -in "$work/cert.pem" \
  -out "$work/identity.p12" -passout "pass:$password"
# Let codesign use the key without asking each time.
security import "$work/identity.p12" -k "$keychain" -P "$password" -T /usr/bin/codesign >/dev/null
security find-identity -p codesigning "$keychain" | grep -Fq "\"$name\"" ||
  { echo "Imported \"$name\", but codesign can't find it." >&2; exit 1; }
echo "Created the signing identity \"$name\" in $keychain."
echo "Package Collie again; macOS asks once for its microphone access and then keeps it."
