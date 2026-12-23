//! Persistent user settings, built-in presets and the login autostart entry.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

/// Centre frequencies of the ten graphic-EQ bands, in Hz.
pub const BANDS: [f64; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// One-octave band spacing.
pub const BAND_Q: f64 = 1.41;
/// Bass-boost shelf corner and clarity (treble) shelf corner, in Hz.
pub const BASS_FREQ: f64 = 100.0;
pub const CLARITY_FREQ: f64 = 6000.0;
pub const SHELF_Q: f64 = 0.707;

pub const GAIN_RANGE: f64 = 12.0;
pub const CUSTOM: &str = "Custom";

/// Enhancer amounts, each from 0.0 (off) to 1.0 (full).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Effects {
    pub clarity: f64,
    pub ambience: f64,
    pub surround: f64,
    pub dynamic: f64,
    pub bass: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    /// PipeWire `node.name` of the real output device.
    pub output: Option<String>,
    pub preset: String,
    pub gains: [f64; 10],
    /// Band centre frequencies (adjustable with the knobs).
    pub freqs: [f64; 10],
    pub fx: Effects,
    pub prevent_clipping: bool,
    pub compact: bool,
    pub user_presets: BTreeMap<String, [f64; 10]>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            output: None,
            preset: "Flat".into(),
            gains: [0.0; 10],
            freqs: BANDS,
            fx: Effects::default(),
            prevent_clipping: true,
            compact: false,
            user_presets: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        fs::read(settings_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = settings_path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)
    }

    /// Preamp actually applied: when clipping protection is on, the loudest
    /// point of the EQ curve is pulled back down to 0 dB.
    pub fn effective_preamp(&self) -> f64 {
        if self.prevent_clipping {
            -crate::dsp::peak_db(self).max(0.0)
        } else {
            0.0
        }
    }

    pub fn bass_db(&self) -> f64 {
        self.fx.bass * 12.0
    }

    pub fn clarity_db(&self) -> f64 {
        self.fx.clarity * 9.0
    }

    pub fn preset_gains(&self, name: &str) -> Option<[f64; 10]> {
        builtin_presets()
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, g)| *g)
            .or_else(|| self.user_presets.get(name).copied())
    }
}

/// Range a band's knob can move its centre frequency across.
/// Symmetric in log terms, so a band's default always sits at the knob centre.
pub fn freq_range(band: usize) -> (f64, f64) {
    let f = BANDS[band];
    let r = 2f64.min(20_000.0 / f).min(f / 20.0);
    (f / r, f * r)
}

pub fn format_freq(f: f64) -> String {
    if f >= 1000.0 {
        let k = format!("{:.1}", f / 1000.0);
        format!("{} kHz", k.trim_end_matches(".0"))
    } else {
        format!("{f:.0} Hz")
    }
}

pub fn builtin_presets() -> &'static [(&'static str, [f64; 10])] {
    &[
        ("Flat", [0.0; 10]),
        ("Bass Boost", [6.0, 5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("Bass Cut", [-6.0, -5.0, -3.5, -2.0, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ("Rock", [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 3.0, 4.0, 4.0]),
        ("Pop", [-1.0, 1.0, 3.0, 4.0, 3.0, 0.0, -1.0, -1.0, 0.0, 1.0]),
        ("Electronic", [5.0, 4.0, 1.5, 0.0, -2.0, 1.0, 0.0, 1.5, 4.0, 5.0]),
        ("Hip-Hop", [5.0, 4.5, 2.0, 2.5, -1.0, -1.0, 1.0, -0.5, 1.5, 2.5]),
        ("Jazz", [3.0, 2.0, 1.0, 2.0, -1.5, -1.5, 0.0, 1.5, 2.5, 3.0]),
        ("Classical", [3.5, 3.0, 2.0, 1.0, -1.0, -1.0, 0.0, 2.0, 3.0, 3.5]),
        ("Vocal / Podcast", [-2.0, -2.0, -1.0, 1.0, 3.0, 4.0, 3.5, 1.5, 0.0, -1.0]),
        ("Movie", [3.0, 2.5, 1.0, 0.0, 0.0, 1.0, 2.5, 2.0, 1.0, 0.0]),
        ("Gaming", [2.5, 2.0, 0.0, -1.0, -0.5, 1.0, 3.0, 3.5, 2.5, 1.0]),
        ("Treble Boost", [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 3.0, 5.0, 6.0, 6.0]),
        ("Late Night", [4.0, 3.0, 1.0, 0.0, 0.0, 0.0, 1.0, 2.0, 2.0, 1.0]),
    ]
}

pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(dir) = std::env::var_os("APPDATA") {
        return dir.into();
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/tmp".into())
}

fn settings_path() -> PathBuf {
    config_dir().join("resona").join("settings.json")
}

fn autostart_path() -> PathBuf {
    config_dir().join("autostart").join("resona.desktop")
}

pub fn autostart_enabled() -> bool {
    autostart_path().exists()
}

pub fn set_autostart(on: bool) -> io::Result<()> {
    let path = autostart_path();
    if !on {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    let exe = std::env::current_exe()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(
        path,
        format!(
            "[Desktop Entry]\nType=Application\nName=Resona Equalizer\n\
             Comment=Start the system equalizer in the background\n\
             Exec=\"{}\" --background\nIcon=multimedia-equalizer\n\
             X-GNOME-Autostart-enabled=true\nNoDisplay=true\n",
            exe.display()
        ),
    )
}
