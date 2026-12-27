#!/usr/bin/env bash
# The notices a release ships beside the program, into <dir>/licenses: OpenH264's (its patent license) and KompozR's
# (Apache-2.0: its LICENSE and NOTICE, from the KompozR Cargo built against — the tag's checkout, or a [patch]'s
# folder).
#   put-licenses.sh <dir>
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
dir="$(realpath "$1")"
# (app-rs/package does it)
cd "$root" && cargo run -q --release --locked -p konrul-package -- licenses "$dir"
