#!/usr/bin/env bash
# Makes Arch Linux's package (konrul-<v>-1-x86_64.pkg.tar.zst, for pacman -U) from the .deb that
# package-linux.sh made, with the same files: /opt/konrul, /usr/bin/konrul (and airlink), the menu
# entry, icon, file-manager entry, the gamepad's udev rule and the KDE panel widget.
#   package-arch.sh [deb]   (default dist/konrul_<v>_amd64.deb; the package goes to dist/)
# Runs makepkg, which needs a user other than root.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
version="$(cat "$root/VERSION")"
dist="$root/dist"
deb="$(readlink -f "${1:-$dist/konrul_${version}_amd64.deb}")"
[[ -f "$deb" ]] || { echo "Make the .deb first (package-linux.sh): $deb" >&2; exit 1; }
# (pacman's version has no "-": 0.7.0-beta.1 becomes 0.7.0_beta.1)
pkgver="${version//-/_}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cp "$deb" "$work/konrul.deb"
cat > "$work/PKGBUILD" <<PKGBUILD
pkgname=konrul
pkgver=$pkgver
pkgrel=1
pkgdesc="Seamless link between Linux, Windows and Android devices: files, clipboard, notifications, SMS, calls and the phone's screen on your own network"
arch=(x86_64)
url="https://github.com/kasimtmc/Konrul"
license=(LicenseRef-Sustainable-Use-1.0)
# (the libraries it links and the ones it opens when it runs)
depends=(glibc gcc-libs libpipewire libpulse fontconfig curl libxkbcommon wayland vulkan-icd-loader)
optdepends=(
  'libx11: on an X11 session'
  'libxcursor: on an X11 session'
  'libxi: on an X11 session'
  'libxrandr: on an X11 session'
  'bluez-utils: call audio over Bluetooth (bluetoothctl)'
  'libnotify: desktop notifications (notify-send)'
)
provides=(airlink)
conflicts=(airlink)
replaces=(airlink)
source=(konrul.deb)
noextract=(konrul.deb)
sha256sums=(SKIP)
options=(!strip !debug)

package() {
  bsdtar -xOf konrul.deb 'data.tar.*' | bsdtar -xf - -C "\$pkgdir"
  install -Dm644 "\$pkgdir/opt/konrul/LICENSE" "\$pkgdir/usr/share/licenses/\$pkgname/LICENSE"
}
PKGBUILD
(cd "$work" && PKGDEST="$dist" makepkg --nodeps --force --noconfirm >/dev/null)
ls "$dist/konrul-$pkgver-1-x86_64.pkg.tar.zst"
