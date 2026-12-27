#!/usr/bin/env bash
# Packages a Linux release build as a tar.gz, a .deb, an AppImage (with its .zsync file, for
# updates) and the KDE panel widget (.plasmoid), in dist/:
#   package-linux.sh [--no-appimage] [build dir]   (default target/linux-dist; build-linux.sh makes it)
# The AppImage needs linuxdeploy (downloaded to dist/.tools when missing; --no-appimage leaves the AppImage out).
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
appimage=1
[[ "${1:-}" != --no-appimage ]] || { appimage=""; shift; }
build="${1:-$root/target/linux-dist}"
version="$(cat "$root/VERSION")"
dist="$root/dist"
tools="$dist/.tools"
linux="$root/app/packaging/linux"
mkdir -p "$dist" "$tools"
[[ -x "$build/konrul" ]] || { echo "Build first: $build/konrul" >&2; exit 1; }

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

# The program and what sits next to it: its notices (KompozR's Konrul has its fonts inside).
put_program() {  # dir
    install -Dm755 "$build/konrul" "$1/konrul"
    cp -r "$build/licenses" "$1/"
    install -Dm644 "$root/LICENSE" "$1/LICENSE"
}

desktop_entry() {  # Exec
    cat <<DESKTOP
[Desktop Entry]
Type=Application
Name=Konrul
GenericName=Device link
Comment=Linux, Windows ve Android cihazlarınız arasında dosya, pano, bildirim ve arama
Exec=$1 %F
Icon=airlink
Terminal=false
Categories=Network;FileTransfer;Utility;
Keywords=phone;android;share;transfer;clipboard;sms;
StartupWMClass=konrul
MimeType=application/octet-stream;
DESKTOP
}

# The KDE panel widget, as a folder: `bin` is the binary it starts, empty for the released
# widget (contents/code/launch.sh then finds Konrul).
put_plasmoid() {  # dir [bin]
    mkdir -p "$1"
    cp -r "$linux/plasmoid/." "$1/"
    sed -i "s|\"Version\": \"[^\"]*\"|\"Version\": \"$version\"|" "$1/metadata.json"
    [[ -z "${2:-}" ]] || sed -i "s|@AIRLINK_BIN@|$2|" "$1/contents/ui/main.qml"
}

# ---- .plasmoid: the panel widget on its own, for any of the packages below ----------------
put_plasmoid "$stage/plasmoid"
rm -f "$dist/Konrul-$version.plasmoid"
(cd "$root" && cargo run -q --release --locked -p konrul-package -- zip "$dist/Konrul-$version.plasmoid" "$stage/plasmoid" metadata.json contents)
echo "$dist/Konrul-$version.plasmoid"

# ---- tar.gz: the binary, its files and install.sh (menus, file-manager entries, plasmoid) ----
tarname="Konrul-$version-linux-x86_64"
put_program "$stage/$tarname"
# AirLink before 0.5.6 updates this archive over its folder and starts `airlink` from it: a link to
# konrul, which Konrul removes once it runs (pointing the menus and the rest at konrul).
ln -s konrul "$stage/$tarname/airlink"
mkdir -p "$stage/$tarname/packaging"
cp -r "$linux"/. "$stage/$tarname/packaging/"
cp "$root/README.md" "$stage/$tarname/"
cat > "$stage/$tarname/INSTALL.txt" <<TXT
Konrul $version for Linux (x86_64, glibc 2.35+)

Run ./konrul, or install the menu entry, the file-manager menus and the KDE panel widget
for this user:

    ./packaging/install.sh

packaging/install.sh --uninstall removes them. Needs PipeWire and PulseAudio's client
libraries (libpipewire-0.3, libpulse); BlueZ, bluetoothctl and pactl for call audio.
TXT
tar -C "$stage" -czf "$dist/$tarname.tar.gz" "$tarname"
echo "$dist/$tarname.tar.gz"

# ---- .deb: /opt/konrul, a /usr/bin link, the menu entry, icon and panel widget -------------
# The package was "airlink" (/opt/airlink) before 0.5.6: "konrul" replaces it, and keeps
# /usr/bin/airlink, which AirLink's updater starts after installing this.
deb="$stage/deb"
put_program "$deb/opt/konrul"
mkdir -p "$deb/usr/bin" "$deb/usr/share/applications" "$deb/usr/share/icons/hicolor/scalable/apps" "$deb/DEBIAN"
ln -s /opt/konrul/konrul "$deb/usr/bin/konrul"
ln -s /opt/konrul/konrul "$deb/usr/bin/airlink"
desktop_entry /usr/bin/konrul > "$deb/usr/share/applications/com.plyg.AirLink.desktop"
cp "$linux/airlink.svg" "$deb/usr/share/icons/hicolor/scalable/apps/airlink.svg"
mkdir -p "$deb/usr/lib/udev/rules.d"
cp "$linux/udev/70-airlink-gamepad.rules" "$deb/usr/lib/udev/rules.d/"  # the phone as a full DualSense
mkdir -p "$deb/usr/share/kio/servicemenus"
cat > "$deb/usr/share/kio/servicemenus/airlink-send.desktop" <<DESKTOP
[Desktop Entry]
Type=Service
MimeType=all/all;
Actions=airlinkSend;
X-KDE-Priority=TopLevel

[Desktop Action airlinkSend]
Name=Send with Konrul
Name[tr]=Konrul ile gönder
Icon=airlink
Exec=/usr/bin/konrul --send %F
DESKTOP
put_plasmoid "$deb/usr/share/plasma/plasmoids/dev.airlink.panel" /usr/bin/konrul
# The libraries it links: dpkg-shlibdeps reads them from the binary.
mkdir -p "$stage/shlibs/debian"
echo "Source: konrul" > "$stage/shlibs/debian/control"
depends="$(cd "$stage/shlibs" && dpkg-shlibdeps -O -e "$deb/opt/konrul/konrul" 2>/dev/null | sed -n 's/^shlibs:Depends=//p')"
size="$(du -sk "$deb" | cut -f1)"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: konrul
Version: $version
Architecture: amd64
Maintainer: Kasim <kasimtmc@users.noreply.github.com>
Installed-Size: $size
Depends: $depends
Conflicts: airlink
Replaces: airlink
Provides: airlink
Recommends: bluez, pulseaudio-utils, libnotify-bin
Section: net
Priority: optional
Homepage: https://github.com/kasimtmc/Konrul
Description: Konrul: seamless link between Linux, Windows and Android devices
 Files, clipboard, notifications, SMS, calls, phone screen and phone audio
 between paired devices on your own network, with no account and no cloud.
CONTROL
fakeroot dpkg-deb --build -Zxz "$deb" "$dist/konrul_${version}_amd64.deb" >/dev/null
echo "$dist/konrul_${version}_amd64.deb"

# ---- AppImage: linuxdeploy bundles the libraries a distro may not have --------------------
[[ -n "$appimage" ]] || exit 0
linuxdeploy="$tools/linuxdeploy-x86_64.AppImage"
if [[ ! -x "$linuxdeploy" ]]; then
    curl -fL --retry 3 -o "$linuxdeploy" \
        https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
    chmod +x "$linuxdeploy"
fi
appdir="$stage/AppDir"
put_program "$appdir/usr/bin"
# PipeWire's client library stays the system's (excluded below), with a copy in usr/lib/fallback
# that AppRun uses only on a system without PipeWire, so that Konrul starts there too.
install -Dm644 "$(readlink -f "$(pkg-config --variable=libdir libpipewire-0.3)/libpipewire-0.3.so.0")" \
    "$appdir/usr/lib/fallback/libpipewire-0.3.so.0"
desktop_entry konrul > "$stage/com.plyg.AirLink.desktop"
# The sound server's, D-Bus', systemd's and the display server's client libraries (and what they
# link) go with the system's own: not bundled. curl, libjpeg-turbo and libwebp (and curl's TLS) are.
export APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 LINUXDEPLOY_OUTPUT_VERSION="$version" NO_STRIP=1
# Update information: AppImageUpdate and the like fetch the latest GitHub release's AppImage, only
# the changed parts, with the .zsync file published next to it.
export LDAI_UPDATE_INFORMATION="gh-releases-zsync|kasimtmc|Konrul|latest|Konrul-*-x86_64.AppImage.zsync"
export OUTPUT="Konrul-$version-x86_64.AppImage"
(cd "$dist" && "$linuxdeploy" --appdir "$appdir" \
    --executable "$appdir/usr/bin/konrul" \
    --desktop-file "$stage/com.plyg.AirLink.desktop" \
    --icon-file "$linux/airlink.png" \
    --custom-apprun "$linux/AppRun" \
    --exclude-library 'libpipewire-0.3.so*' --exclude-library 'libpulse*.so*' --exclude-library 'libdbus-1.so*' \
    --exclude-library 'libsystemd.so*' --exclude-library 'libvulkan.so*' --exclude-library 'libwayland-*.so*' \
    --exclude-library 'libxkbcommon.so*' --exclude-library 'libX*.so*' --exclude-library 'libxcb*.so*' \
    --exclude-library 'libsndfile.so*' --exclude-library 'libFLAC.so*' --exclude-library 'libogg.so*' \
    --exclude-library 'libvorbis*.so*' --exclude-library 'libopus.so*' --exclude-library 'libmpg123.so*' \
    --exclude-library 'libmp3lame.so*' --exclude-library 'libasyncns.so*' --exclude-library 'libapparmor.so*' \
    --exclude-library 'libcap.so*' --exclude-library 'libgcrypt.so*' --exclude-library 'liblz4.so*' \
    --exclude-library 'liblzma.so*' --exclude-library 'libbsd.so*' --exclude-library 'libmd.so*' \
    --exclude-library 'libffi.so*' \
    --output appimage >/dev/null)
# The AppImage catalog (appimage.github.io) and file managers want .DirIcon as a PNG, not an SVG:
# linuxdeploy links it to the icon above (a 256x256 PNG made from airlink.svg).
(cd "$stage" && "$dist/Konrul-$version-x86_64.AppImage" --appimage-extract >/dev/null \
    && file -L squashfs-root/.DirIcon | grep -q 'PNG image data') \
    || { echo "The AppImage's .DirIcon is missing or not a PNG" >&2; exit 1; }
# It carries the update information, and its .zsync file is beside it.
# (read from the runtime's .upd_info section: running the AppImage here would start Konrul)
update="$(objcopy --dump-section .upd_info=/dev/stdout "$dist/Konrul-$version-x86_64.AppImage" /dev/null 2>&1 | tr -d '\0')"
[[ "$update" == "$LDAI_UPDATE_INFORMATION" && -s "$dist/Konrul-$version-x86_64.AppImage.zsync" ]] || {
    echo "The AppImage's update information or its .zsync file is missing: '$update'" >&2
    ls "$dist" >&2
    exit 1
}
# It starts without the system's PipeWire (the AppImage catalog tests on such a system): the
# binary finds the fallback copy when AppRun adds it.
(cd "$stage/squashfs-root" && [ -x AppRun ] && [ ! -L AppRun ] \
    && LD_LIBRARY_PATH="$PWD/usr/lib/fallback" ldd usr/bin/konrul | grep -q "fallback/libpipewire-0.3.so.0") \
    || { echo "The AppImage's AppRun or its fallback PipeWire library is missing" >&2; exit 1; }
ls "$dist"/*.AppImage
