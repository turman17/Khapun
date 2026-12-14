#!/bin/bash
# Interactive helper for Yuriy: exports an "Apple Development" signing identity to a .p12 and
# sets it as the APPLE_CERTIFICATE_P12 / APPLE_CERTIFICATE_PASSWORD repository secrets, so CI can
# sign release builds with a stable identity (see RELEASING.md > Signing).
#
# Usage: scripts/export-signing-cert.sh [--confirm]
#   Without --confirm: exports the .p12 locally and prints the two `gh secret set` commands
#   (redacted) without running them, so you can review first.
#   With --confirm: also runs those two commands against this repo.
#
# The exported .p12 password and its base64 are never printed or echoed to the terminal.
set -euo pipefail

CONFIRM=0
case "${1:-}" in
  --confirm) CONFIRM=1 ;;
  "") ;;
  -h|--help) sed -n '2,13p' "$0"; exit 0 ;;
  *) echo "Unknown option: $1 (try --help)" >&2; exit 2 ;;
esac

# macOS ships bash 3.2 (no mapfile), so build the array with a read loop instead.
identities=()
while IFS= read -r line; do
  identities+=("$line")
done < <(security find-identity -v -p codesigning \
  | grep '"Apple Development:' \
  | sed -E 's/^[[:space:]]*[0-9]+\) [0-9A-F]+ "(.*)"$/\1/')

if [ "${#identities[@]}" -eq 0 ]; then
  echo "error: no \"Apple Development\" codesigning identity found in the keychain" >&2
  exit 1
fi

if [ "${#identities[@]}" -eq 1 ]; then
  identity="${identities[0]}"
else
  echo "Several Apple Development identities found:"
  select identity in "${identities[@]}"; do
    [ -n "${identity:-}" ] && break
  done
fi
echo "Using identity: $identity"

p12_path="$(mktemp -t khapun-signing).p12"
trap 'rm -f "$p12_path"' EXIT

read -r -s -p "Password to protect the exported .p12: " password
echo
read -r -s -p "Confirm password: " password_confirm
echo
if [ "$password" != "$password_confirm" ]; then
  echo "error: passwords do not match" >&2
  exit 1
fi

security export -k login.keychain-db -t identities -f pkcs12 \
  -P "$password" -o "$p12_path" "$identity"

cert_b64="$(base64 -i "$p12_path" | tr -d '\n')"

echo
echo "Commands to set the repository secrets (values redacted here):"
echo "  gh secret set APPLE_CERTIFICATE_P12 --body <base64 .p12, ${#cert_b64} chars>"
echo "  gh secret set APPLE_CERTIFICATE_PASSWORD --body <the password you entered>"

if [ "$CONFIRM" -eq 1 ]; then
  echo
  echo "Setting secrets..."
  gh secret set APPLE_CERTIFICATE_P12 --body "$cert_b64"
  gh secret set APPLE_CERTIFICATE_PASSWORD --body "$password"
  echo "Done."
else
  echo
  echo "Re-run with --confirm to actually set them."
fi
