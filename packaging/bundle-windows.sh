#!/usr/bin/env bash
# Collect resona.exe and everything it needs into target/windows/Resona.
# Run in an MSYS2 UCRT64 shell after `cargo build --release`.
set -euo pipefail
cd "$(dirname "$0")/.."

out=target/windows/Resona
prefix=$MINGW_PREFIX
rm -rf "$out"
mkdir -p "$out/share/icons" "$out/share/glib-2.0/schemas" "$out/lib"
cp target/release/resona.exe "$out/Resona.exe"
cp README.md "$out/"

loaders=lib/gdk-pixbuf-2.0
if [ -d "$prefix/$loaders" ]; then
  cp -r "$prefix/$loaders" "$out/lib/"
  find "$out/lib" -name '*.a' -delete
fi

# ldd also lists indirect dependencies.
find "$out" \( -name '*.exe' -o -name '*.dll' \) -print0 | xargs -0 -n1 ldd |
  awk -v p="$prefix/bin/" 'index($3, p) == 1 { print $3 }' | sort -u > target/windows/dlls.txt
xargs -a target/windows/dlls.txt cp -t "$out"

cp "$prefix"/share/glib-2.0/schemas/org.gtk.gtk4.* "$out/share/glib-2.0/schemas/"
glib-compile-schemas "$out/share/glib-2.0/schemas"
cp -r "$prefix/share/icons/hicolor" "$prefix/share/icons/Adwaita" "$out/share/icons/"
rm -rf "$out/share/icons/Adwaita/cursors"

# Licences of the bundled libraries.
xargs -a target/windows/dlls.txt pacman -Qqo | sort -u | while read -r pkg; do
  dir=$prefix/share/licenses/${pkg#"${MINGW_PACKAGE_PREFIX}-"}
  if [ -d "$dir" ]; then
    mkdir -p "$out/licenses"
    cp -r "$dir" "$out/licenses/"
  fi
done
du -sh "$out"
