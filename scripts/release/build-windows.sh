#!/usr/bin/env bash
# Cross-compiles the Windows release with MinGW-w64 and packages it as the portable zip in dist/;
# windows-installer.sh makes the installer from it:
#   build-windows.sh [dir]   (default target/windows-dist)
# All Rust (x86_64-pc-windows-gnu), linking only Windows' own DLLs (app-rs/build.rs): konrul.exe is KompozR's
# Konrul (app-rs); beside it Windows 11's new right-click menu (konrul_shell.dll, app-rs/shell: the sparse
# package's COM server) and airlink.exe (app-rs/launcher: AirLink before 0.5.6 starts it after unpacking a zip
# update, it starts konrul.exe).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
build="${1:-$root/target/windows-dist}"
version="$(cat "$root/VERSION")"
dist="$root/dist"
target=x86_64-pc-windows-gnu
mkdir -p "$dist"
(cd "$root" && cargo build --release --locked -p konrul -p konrul-shell -p konrul-launcher --target "$target")
rm -rf "$build"
mkdir -p "$build"
out="${CARGO_TARGET_DIR:-$root/target}/$target/release"
for file in konrul.exe konrul_shell.dll airlink.exe; do install -m755 "$out/$file" "$build/$file"; done
x86_64-w64-mingw32-strip "$build/konrul.exe" "$build/konrul_shell.dll" "$build/airlink.exe"
"$root/scripts/release/put-licenses.sh" "$build"
# Only Windows' own DLLs: none of MinGW's (libstdc++-6, libgcc_s_seh-1, libwinpthread-1).
for file in konrul.exe konrul_shell.dll airlink.exe; do
    ! x86_64-w64-mingw32-objdump -p "$build/$file" | grep -i 'DLL Name: \(libstdc\|libgcc\|libwinpthread\)' \
        || { echo "$file needs MinGW's DLLs" >&2; exit 1; }
done

zip="$dist/Konrul-$version-windows-x64.zip"
# (the zip: app-rs/package, for this machine)
(cd "$root" && cargo run -q --release --locked -p konrul-package -- windows-zip "$build" "$zip")

ls -la "$zip"
