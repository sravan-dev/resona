# Resona: System-Wide Equalizer for Linux (PipeWire)

**Resona is a free, open-source system-wide audio equalizer and sound enhancer for Ubuntu and other Linux desktops that use PipeWire.** It gives every app, including browsers, music players, games and video calls, a 10-band EQ, bass boost, surround sound and more. It is written in Rust with GTK4 and libadwaita.

![Resona, a 10-band system-wide equalizer for Linux with bass boost, clarity and surround sound controls](docs/screenshot.png)

## Features

- **10-band equalizer** from 31 Hz to 16 kHz, ±12 dB per band, with a live frequency-response curve
- **Adjustable band frequencies**: turn a band's knob to move its centre frequency
- **Five sound enhancers**: Clarity, Ambience, Surround Sound, Dynamic Boost and Bass Boost
- **14 built-in EQ presets**: Flat, Bass Boost, Bass Cut, Rock, Pop, Electronic, Hip-Hop, Jazz, Classical, Vocal / Podcast, Movie, Gaming, Treble Boost and Late Night
- **Custom presets**: save your own EQ settings and switch between them
- **Prevent Clipping**: lowers the level automatically to make room for EQ boosts
- **Output device picker** for speakers, headphones, HDMI and Bluetooth; newly connected devices appear without a restart
- **Live audio visualizer** and a compact view
- **Runs in the background** when you close the window, and can start on login

## Requirements

- A Linux desktop using PipeWire for audio, with its command-line tools (`pipewire-bin` on Ubuntu)
- GTK 4.12 or newer and libadwaita 1.5 or newer (Ubuntu 24.04 or newer)
- To build from source: Rust 1.92 or newer; if your distribution's version is older, use [rustup](https://rustup.rs)
- Optional: `swh-plugins`, which provides the limiter that Dynamic Boost needs

## Install on Ubuntu (.deb package)

For 64-bit Intel/AMD PCs (amd64) running Ubuntu 24.04 or newer:

```sh
wget https://github.com/sravan-dev/resona/releases/download/v0.1.0/resona_0.1.0_amd64.deb
sudo apt install ./resona_0.1.0_amd64.deb
```

All versions are on the [Releases page](https://github.com/sravan-dev/resona/releases).

## Build from source

```sh
sudo apt install git build-essential pkg-config libgtk-4-dev libadwaita-1-dev pipewire-bin swh-plugins
git clone https://github.com/sravan-dev/resona.git
cd resona
./install.sh
```

The script builds Resona and installs it for your user in `~/.local/bin`, with an app-grid entry. The script itself doesn't need root.

To try it without installing, run `cargo run --release`.

On other distributions, install the equivalent development packages, then run the same script.

To build the `.deb` yourself, install `dpkg-dev` and run `./packaging/build-deb.sh`.

## Windows (experimental)

Resona also runs on 64-bit Windows, where [Equalizer APO](https://equalizerapo.com) does the audio processing.

1. Install Equalizer APO, tick your output device in its Device Selector, and restart Windows.
2. Unzip Resona and run `Resona.exe`. Keep it in its folder, next to the files it needs.
3. Choose the same output device in Resona and press the power button.

The equalizer stays on after you close Resona, and after a restart. To stop it, turn it off with the power button.

- Resona adds one line to Equalizer APO's `config.txt` and saves the original as `config.before-resona.txt`. Your own settings there are kept; only Equalizer APO's unchanged sample settings are replaced.
- Dynamic Boost isn't available on Windows yet.
- Apps that use ASIO or WASAPI exclusive mode bypass Equalizer APO.

## How to use

1. Open **Resona Equalizer** from the app grid, or run `resona`.
2. Choose your output device.
3. Press the power button to turn the equalizer on.
4. Pick a preset, or drag the points on the curve to shape the sound.

Saving presets, Prevent Clipping and Start on Login are in the menu at the bottom left.

## How it works

When the equalizer is on, Resona runs a PipeWire `filter-chain` that creates a virtual **Resona Equalizer** output and makes it the default. Apps that follow the default output play through it, and the processed audio goes to the device you picked. Changes are applied live with `pw-cli set-param`, without interrupting playback. When you turn the equalizer off, your real output device becomes the default again.

## FAQ

### Does it work with Spotify, Firefox, Chrome and games?

Yes, with any app that plays to the default PipeWire output. An app set to use a specific device bypasses the equalizer.

### Does it work with PulseAudio?

Resona needs PipeWire as the sound server. Apps written for PulseAudio work through PipeWire's PulseAudio compatibility layer.

### Can I use it with Bluetooth headphones?

Yes. Connect them, then select them in the output device list.

### Why is Dynamic Boost greyed out?

It needs a limiter plugin. Run `sudo apt install swh-plugins`, then restart Resona.

### Where are my settings stored?

In `~/.config/resona/settings.json`.

### How do I uninstall it?

Quit Resona from its menu. If you installed the `.deb`, run `sudo apt remove resona`. If you used `install.sh`, run:

```sh
rm -f ~/.local/bin/resona ~/.local/share/applications/io.github.resona.Equalizer.desktop ~/.config/autostart/resona.desktop
```

If you turned on Start on Login with the `.deb` version, also delete `~/.config/autostart/resona.desktop`.

## Contributing

Bug reports and pull requests are welcome in [Issues](https://github.com/sravan-dev/resona/issues). Run `cargo test` before sending a change.

## License

MIT
