#!/usr/bin/env bash
# Builds the Linux release program (KompozR's Konrul, app-rs) into a folder package-linux.sh packages:
#   build-linux.sh [dir]   (default target/linux-dist: konrul and licenses/)
# GCC's C++ library (openh264's) is linked in statically (app-rs/build.rs), and the program needs glibc 2.35
# (Ubuntu 22.04) at most: built there (linux-deps.sh), it runs on that and newer.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
build="${1:-$root/target/linux-dist}"
# (Ubuntu 22.04's GCC 11 is old; linux-deps.sh installs 14: the static C++ library is taken from the one cc uses)
if command -v g++-14 >/dev/null; then export CC="${CC:-gcc-14}" CXX="${CXX:-g++-14}"; fi
(cd "$root" && cargo build --release --locked -p konrul)
rm -rf "$build"
mkdir -p "$build"
install -m755 "${CARGO_TARGET_DIR:-$root/target}/release/konrul" "$build/konrul"
strip "$build/konrul"
"$root/scripts/release/put-licenses.sh" "$build"
# What it needs of the system's C library: glibc 2.35 (Ubuntu 22.04) at most.
need="$(objdump -T "$build/konrul" | grep -o 'GLIBC_[0-9.]*' | sort -Vu | tail -1)"
echo "Needs $need"
printf '%s\n' "$need" GLIBC_2.35 | sort -VC || echo "warning: needs a newer glibc than 2.35: $need" >&2
[[ -z "${CI:-}" ]] || printf '%s\n' "$need" GLIBC_2.35 | sort -VC || exit 1
! objdump -T "$build/konrul" | grep -q 'GLIBCXX_\|CXXABI_' || { echo "Links the system's libstdc++" >&2; exit 1; }
echo "$build/konrul"
