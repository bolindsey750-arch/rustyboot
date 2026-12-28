#!/usr/bin/env bash
# Usage: packaging/linux.sh <binary> <version> <output.deb>
set -euo pipefail
bin=$1 version=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d)
install -Dm755 "$bin" "$root/usr/bin/rustyboot"
install -Dm644 "$here/icon.png" "$root/usr/share/icons/hicolor/256x256/apps/rustyboot.png"
install -Dm644 "$here/../LICENSE" "$root/usr/share/doc/rustyboot/copyright"
mkdir -p "$root/usr/share/applications" "$root/DEBIAN"
cat > "$root/usr/share/applications/rustyboot.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=rustyboot
Comment=Create bootable USB drives
Exec=rustyboot %f
Icon=rustyboot
Terminal=false
Categories=System;Utility;
MimeType=application/x-cd-image;application/x-raw-disk-image;
StartupWMClass=rustyboot
EOF
cat > "$root/DEBIAN/control" <<EOF
Package: rustyboot
Version: $version
Architecture: amd64
Maintainer: rustyboot <https://github.com/bolindsey750-arch/rustyboot>
Depends: libc6, libgtk-3-0t64 | libgtk-3-0, libxkbcommon0, libgl1, libegl1
Recommends: pkexec | policykit-1
Section: admin
Priority: optional
Homepage: https://github.com/bolindsey750-arch/rustyboot
Description: Create bootable USB drives
 rustyboot writes operating system images to USB drives.
EOF
chmod 755 "$root"
dpkg-deb --build --root-owner-group "$root" "$out"
rm -rf "$root"
