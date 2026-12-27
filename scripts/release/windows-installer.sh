#!/usr/bin/env bash
# The per-user Windows installer from the portable zip (build-windows.sh): needs makensis (NSIS).
#   windows-installer.sh dist/Konrul-<version>-windows-x64.zip
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
version="$(cat "$root/VERSION")"
zip="$(realpath "${1:-$root/dist/Konrul-$version-windows-x64.zip}")"
# Absolute: makensis works in the .nsi's folder.
out="$(dirname "$zip")/Konrul-$version-windows-x64-setup.exe"
# Windows 11's new menu signed (the release workflow's windows-shell job puts konrul-shell.msix
# beside the zip): into the zip, so the portable one has it too.
msix="$(dirname "$zip")/konrul-shell.msix"
# (app-rs/package's zips, for this machine)
package() { (cd "$root" && cargo run -q --release --locked -p konrul-package -- "$@"); }
if [ -f "$msix" ]; then
    package zip-add "$zip" Konrul/shell/konrul-shell.msix "$msix"
fi
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
package unzip "$zip" "$stage"
# The certificate's thumbprint (SHA-1 of its DER): the installer looks for it among the trusted ones.
thumb="$(package sha1 "$stage/Konrul/shell/konrul-sign.cer")"
# (C locale: under a Turkish one makensis lowercases "/IfNDef" with a dotless ı and rejects its own headers)
LC_ALL=C makensis -V2 -DVERSION="$version" -DSOURCE="$stage/Konrul" -DOUTFILE="$out" -DCERT_THUMB="$thumb" \
    "$root/app/packaging/windows/installer.nsi"
ls -la "$out"
