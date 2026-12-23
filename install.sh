#!/usr/bin/env bash
# Build Resona and install it for the current user (no root needed).
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release
install -Dm755 target/release/resona "$HOME/.local/bin/resona"
install -Dm644 /dev/stdin "$HOME/.local/share/applications/io.github.resona.Equalizer.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Resona Equalizer
GenericName=Equalizer
Comment=System-wide equalizer and sound enhancer
Exec=$HOME/.local/bin/resona
Icon=multimedia-equalizer
Categories=AudioVideo;Audio;Settings;
Keywords=equalizer;eq;bass;sound;audio;
StartupNotify=true
DESKTOP
echo "Installed. Launch “Resona Equalizer” from the app grid, or run: resona"
