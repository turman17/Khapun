#!/bin/bash
# Interactive helper for Yuriy: exports one "Apple Development" signing identity to a .p12 and
# sets it as the APPLE_CERTIFICATE_P12 / APPLE_CERTIFICATE_PASSWORD repository secrets, so CI can
# sign release builds with a stable identity (see RELEASING.md > Signing).
#
# Usage: scripts/export-signing-cert.sh [--confirm]
#   Without --confirm: exports the .p12 to a temporary folder and stops, so you can review first.
#   With --confirm: also sets the two repository secrets with `gh secret set`.
#
# `security export` has no way to pick one identity: it exports every identity in a keychain.
# So the login keychain's identities go into a throwaway keychain, every identity except the
# chosen one is deleted there, and only then is the .p12 exported. The .p12 password is
# generated; it and the base64 reach `gh` on stdin, never its argv. `security` itself only
# takes passphrases on its argv (-P/-p): those are generated per run and protect files in a
# private temporary folder that is deleted on exit.
set -euo pipefail

CONFIRM=0
case "${1:-}" in
  --confirm) CONFIRM=1 ;;
  "") ;;
  -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
  *) echo "Unknown option: $1 (try --help)" >&2; exit 2 ;;
esac

# "<SHA-1> <name>" per Apple Development codesigning identity. macOS ships bash 3.2 (no
# mapfile), so build the arrays with a read loop.
hashes=()
names=()
while IFS= read -r line; do
  hashes+=("${line%% *}")
  names+=("${line#* }")
done < <(security find-identity -v -p codesigning \
  | sed -nE 's/^[[:space:]]*[0-9]+\) ([0-9A-F]{40}) "(Apple Development:.*)"$/\1 \2/p')

if [ "${#hashes[@]}" -eq 0 ]; then
  echo "error: no \"Apple Development\" codesigning identity found in the keychain" >&2
  exit 1
fi

choice=0
if [ "${#hashes[@]}" -gt 1 ]; then
  echo "Several Apple Development identities found:"
  select name in "${names[@]}"; do
    if [ -n "${name:-}" ]; then
      choice=$((REPLY - 1))
      break
    fi
  done
fi
hash="${hashes[$choice]}"
echo "Using identity: ${names[$choice]} ($hash)"

work_dir="$(mktemp -d -t khapun-signing)"
chmod 700 "$work_dir"
keychain="$work_dir/export.keychain-db"
cleanup() {
  security delete-keychain "$keychain" 2>/dev/null || true
  rm -rf "$work_dir"
}
trap cleanup EXIT

transit_pass="$(openssl rand -base64 24)"
keychain_pass="$(openssl rand -base64 24)"
p12_pass="$(openssl rand -base64 24)"

echo "macOS asks to allow exporting each private key from the login keychain."
security export -k login.keychain-db -t identities -f pkcs12 \
  -P "$transit_pass" -o "$work_dir/all.p12"

security create-keychain -p "$keychain_pass" "$keychain"
security unlock-keychain -p "$keychain_pass" "$keychain"
security import "$work_dir/all.p12" -k "$keychain" -f pkcs12 \
  -P "$transit_pass" -T /usr/bin/security
rm -f "$work_dir/all.p12"

# Keep only the chosen identity in the throwaway keychain.
security find-identity "$keychain" \
  | sed -nE 's/^[[:space:]]*[0-9]+\) ([0-9A-F]{40}) .*/\1/p' | sort -u \
  | while IFS= read -r other; do
      if [ "$other" != "$hash" ]; then
        security delete-identity -Z "$other" "$keychain" >/dev/null
      fi
    done

left="$(security find-identity "$keychain" \
  | sed -nE 's/^[[:space:]]*[0-9]+\) ([0-9A-F]{40}) .*/\1/p' | sort -u)"
if [ "$left" != "$hash" ]; then
  echo "error: could not isolate the chosen identity; nothing was exported" >&2
  exit 1
fi

p12_path="$work_dir/khapun-signing.p12"
security export -k "$keychain" -t identities -f pkcs12 -P "$p12_pass" -o "$p12_path"
echo "Exported the identity to a .p12 ($(wc -c < "$p12_path" | tr -d ' ') bytes)."

if [ "$CONFIRM" -eq 1 ]; then
  echo "Setting APPLE_CERTIFICATE_P12 and APPLE_CERTIFICATE_PASSWORD..."
  base64 -i "$p12_path" | tr -d '\n' | gh secret set APPLE_CERTIFICATE_P12
  printf '%s' "$p12_pass" | gh secret set APPLE_CERTIFICATE_PASSWORD
  echo "Done."
else
  echo "Re-run with --confirm to set the repository secrets (the .p12 is deleted on exit)."
fi
