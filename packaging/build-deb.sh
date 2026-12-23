#!/usr/bin/env bash
# Build a Debian/Ubuntu package: target/debian/resona_<version>_<arch>.deb
# Needs dpkg-dev as well as the normal build dependencies.
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
out=target/debian
root=$out/root

# Keep the builder's home directory out of the binary.
RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build" cargo build --release --locked

rm -rf "$out"
install -Dm755 target/release/resona "$root/usr/bin/resona"
install -Dm644 README.md "$root/usr/share/doc/resona/README.md"
install -Dm644 /dev/stdin "$root/usr/share/doc/resona/copyright" <<'COPYRIGHT'
Resona - system-wide equalizer for PipeWire desktops
Source: https://github.com/sravan-dev/resona
License: MIT
COPYRIGHT
install -Dm644 /dev/stdin "$root/usr/share/applications/io.github.resona.Equalizer.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Resona Equalizer
GenericName=Equalizer
Comment=System-wide equalizer and sound enhancer
Exec=resona
Icon=multimedia-equalizer
Categories=AudioVideo;Audio;Settings;
Keywords=equalizer;eq;bass;sound;audio;
StartupNotify=true
DESKTOP

# Work out library dependencies from the symbols the binary really uses.
mkdir -p "$out/debian"
printf 'Source: resona\n\nPackage: resona\nArchitecture: any\n' > "$out/debian/control"
libs=$(cd "$out" && dpkg-shlibdeps -O root/usr/bin/resona | sed -n 's/^shlibs:Depends=//p')
[ -n "$libs" ]

mkdir -p "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<CONTROL
Package: resona
Version: $version
Architecture: $arch
Maintainer: sravan-dev <49355356+sravan-dev@users.noreply.github.com>
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $libs, pipewire, pipewire-bin
Recommends: swh-plugins
Section: sound
Priority: optional
Homepage: https://github.com/sravan-dev/resona
Description: system-wide equalizer and sound enhancer for PipeWire
 Resona applies a 10-band equalizer to all desktop audio. It also has bass
 boost, clarity, ambience and surround effects, built-in and custom presets,
 and an output device picker.
 .
 The Dynamic Boost effect needs the limiter from swh-plugins.
CONTROL
(cd "$root" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)

dpkg-deb --root-owner-group --build "$root" "$out/resona_${version}_${arch}.deb"
