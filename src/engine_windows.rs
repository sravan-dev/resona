//! The Windows audio engine. Equalizer APO does the processing: Resona writes
//! its settings into Equalizer APO's config folder, which reloads them live.
//! They stay active when Resona is closed and after a restart.

pub use crate::apo::build_config;
use crate::apo::{self, Hook};
use crate::settings::*;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows_registry::LOCAL_MACHINE;

/// Equalizer APO works inside the real device, so there is no extra output.
pub const SINK_NAME: &str = "";
const REG_PATH: &str = r"SOFTWARE\EqualizerAPO";

/// An output device; `name` is its endpoint GUID.
#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    pub name: String,
    pub description: String,
}

pub struct Engine {
    active: Option<(PathBuf, String)>,
    warning: Option<String>,
}

impl Engine {
    pub fn new() -> Self {
        Self { active: None, warning: None }
    }

    pub fn start(&mut self, s: &Settings, target: &str) -> io::Result<()> {
        let dir = config_path().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Install Equalizer APO first: equalizerapo.com")
        })?;
        write(&dir.join(apo::FILE_NAME), build_config(s, target).as_bytes())?;
        let others = install_hook(&dir)?;
        self.warning = if !device_enabled(target) {
            Some("Turn this device on in Equalizer APO's Device Selector".into())
        } else if others {
            Some("Your own Equalizer APO settings are active too".into())
        } else {
            None
        };
        self.active = Some((dir, target.to_string()));
        Ok(())
    }

    pub fn stop(&mut self) {
        self.active = None;
        if let Some(dir) = config_path() {
            let file = dir.join(apo::FILE_NAME);
            if file.exists() {
                let _ = write(&file, apo::off_config().as_bytes());
            }
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.active.is_some()
    }

    pub fn push_controls(&mut self, s: &Settings) {
        if let Some((dir, target)) = &self.active {
            let _ = write(&dir.join(apo::FILE_NAME), build_config(s, target).as_bytes());
        }
    }

    /// Something the user should know after a successful start.
    pub fn take_warning(&mut self) -> Option<String> {
        self.warning.take()
    }
}

pub fn start_error(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::NotFound {
        e.to_string()
    } else {
        format!("Could not update Equalizer APO: {e}")
    }
}

fn config_path() -> Option<PathBuf> {
    let path = LOCAL_MACHINE.open(REG_PATH).ok()?.get_string("ConfigPath").ok()?;
    Some(PathBuf::from(path)).filter(|p| p.is_dir())
}

/// Write in place. Equalizer APO waits for writers to finish, but while it is
/// reading a file itself the open fails, so try again for a moment.
fn write(path: &Path, data: &[u8]) -> io::Result<()> {
    const SHARING_VIOLATION: i32 = 32;
    let mut tries = 0;
    loop {
        match fs::write(path, data) {
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) && tries < 20 => tries += 1,
            r => return r,
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Make config.txt load Resona's file, keeping a backup of the original.
/// Returns whether config.txt also contains the user's own settings.
fn install_hook(dir: &Path) -> io::Result<bool> {
    let path = dir.join("config.txt");
    let current = match fs::read(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        r => r?,
    };
    let new = match apo::hook(&current) {
        Hook::Present => return Ok(apo::has_other_settings(&current)),
        Hook::Replace(new) | Hook::Prepend(new) => new,
    };
    let backup = dir.join("config.before-resona.txt");
    if !backup.exists() {
        write(&backup, &current)?;
    }
    write(&path, &new)?;
    Ok(apo::has_other_settings(&new))
}

/// Whether Equalizer APO is installed on this output device.
fn device_enabled(guid: &str) -> bool {
    LOCAL_MACHINE.open(format!(r"{REG_PATH}\Child APOs\{guid}")).is_ok()
        || LOCAL_MACHINE
            .open(format!(r"{REG_PATH}\Child APOs"))
            .is_ok_and(|k| k.get_value(guid).is_ok())
}

/// Run COM code on its own thread, away from the apartment GTK sets up.
fn with_com<T: Send + 'static>(
    f: impl FnOnce() -> windows::core::Result<T> + Send + 'static,
) -> Option<T> {
    std::thread::spawn(move || {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        f()
    })
    .join()
    .ok()?
    .ok()
}

pub fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Endpoint ids look like `{0.0.0.00000000}.{guid}`.
pub const RENDER_PREFIX: &str = "{0.0.0.00000000}.";

fn guid(device: &IMMDevice) -> windows::core::Result<String> {
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string().unwrap_or_default();
        CoTaskMemFree(Some(id.0 as *const _));
        Ok(text.rsplit('.').next().unwrap_or_default().to_string())
    }
}

pub fn list_sinks() -> Vec<Sink> {
    let mut sinks = with_com(|| unsafe {
        let devices = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut sinks = Vec::new();
        for i in 0..devices.GetCount()? {
            let device = devices.Item(i)?;
            let name = guid(&device)?;
            let description = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|p| p.GetValue(&PKEY_Device_FriendlyName))
                .map(|v| v.to_string())
                .unwrap_or_else(|_| name.clone());
            sinks.push(Sink { name, description });
        }
        Ok(sinks)
    })
    .unwrap_or_default();
    sinks.sort_by(|a, b| a.description.cmp(&b.description));
    sinks
}

pub fn default_sink() -> Option<String> {
    with_com(|| unsafe { guid(&enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole)?) })
}

/// Nothing to wait for: the settings apply as soon as they are written.
pub fn wait_for_node(_name: &str, _timeout: Duration) -> bool {
    true
}

/// The default output never changes on Windows.
pub fn set_default_sink(_name: &str) {}

/// The Linux limiter plugin has no counterpart in Equalizer APO.
pub fn has_limiter() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::{mix_gains, response_db};
    use std::process::Command;

    const RATE: u32 = 48_000;
    const LEN: usize = 16_384;
    const GUID: &str = "{01234567-89ab-cdef-0123-456789abcdef}";

    /// Noise, then silence for the filters to ring out. The bench writes 16-bit
    /// audio, so a single click would drown quiet results in rounding errors.
    fn noise() -> Vec<i16> {
        let mut x = 1u32;
        (0..LEN)
            .map(|n| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if n < LEN * 3 / 4 { (x >> 16) as i16 / 4 } else { 0 }
            })
            .collect()
    }

    /// Send noise on the left channel through Equalizer APO's real engine.
    fn process(benchmark: &str, dir: &Path) -> [Vec<f64>; 2] {
        let mut wav = Vec::new();
        let data = (LEN * 4) as u32;
        wav.extend(b"RIFF");
        wav.extend((36 + data).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        for v in [1u16, 2] {
            wav.extend(v.to_le_bytes());
        }
        wav.extend(RATE.to_le_bytes());
        wav.extend((RATE * 4).to_le_bytes());
        for v in [4u16, 16] {
            wav.extend(v.to_le_bytes());
        }
        wav.extend(b"data");
        wav.extend(data.to_le_bytes());
        for v in noise() {
            wav.extend(v.to_le_bytes());
            wav.extend([0, 0]);
        }
        let (input, output) = (dir.join("in.wav"), dir.join("out.wav"));
        fs::write(&input, wav).unwrap();
        let _ = fs::remove_file(&output);
        let run = Command::new(benchmark)
            .args(["--nopause", "-v", "--guid", GUID, "-i"])
            .arg(&input)
            .arg("-o")
            .arg(&output)
            .output()
            .unwrap();
        println!("{}", String::from_utf8_lossy(&run.stdout));
        let out = fs::read(&output).expect("Benchmark wrote no output");
        let start = out.windows(4).position(|w| w == b"data").unwrap() + 8;
        let mut ch = [Vec::new(), Vec::new()];
        for f in out[start..start + LEN * 4].chunks_exact(4) {
            ch[0].push(i16::from_le_bytes([f[0], f[1]]) as f64);
            ch[1].push(i16::from_le_bytes([f[2], f[3]]) as f64);
        }
        ch
    }

    fn gain_db(out: &[f64], f: f64) -> f64 {
        let input: Vec<f64> = noise().into_iter().map(f64::from).collect();
        level_db(out, f) - level_db(&input, f)
    }

    fn level_db(x: &[f64], f: f64) -> f64 {
        let w = 2.0 * std::f64::consts::PI * f / RATE as f64;
        let (re, im) = x.iter().enumerate().fold((0.0, 0.0), |(re, im), (n, v)| {
            let (s, c) = (w * n as f64).sin_cos();
            (re + v * c, im - v * s)
        });
        10.0 * (re * re + im * im).log10()
    }

    /// The audible result has to match the curve Resona draws. Needs
    /// RESONA_APO_BENCHMARK (Benchmark.exe) and a ConfigPath registry value.
    #[test]
    #[ignore]
    fn equalizer_apo_matches_the_curve() {
        let benchmark = std::env::var("RESONA_APO_BENCHMARK").unwrap();
        let dir = config_path().expect("no ConfigPath");
        let gains = Settings::default().preset_gains("Rock").unwrap();
        let mut s = Settings { gains, ..Default::default() };
        s.freqs[5] = 1200.0;
        s.fx = Effects { bass: 0.5, clarity: 0.4, surround: 0.5, ..Default::default() };
        let mut engine = Engine::new();
        engine.start(&s, GUID).unwrap();

        let freqs = [40.0, 100.0, 300.0, 1000.0, 3000.0, 8000.0, 15000.0];
        let check = |got: f64, want: f64, what: &str, f: f64| {
            println!("{what} {f} Hz: got {got:.2} dB, want {want:.2} dB");
            assert!((got - want).abs() < 0.1, "{what} at {f} Hz: {got:.2} vs {want:.2}");
        };
        let out = process(&benchmark, &dir);
        let (direct, cross, _) = mix_gains(&s);
        for f in freqs {
            let eq = response_db(&s, f) + s.effective_preamp();
            check(gain_db(&out[0], f), eq + 20.0 * direct.log10(), "direct", f);
            check(gain_db(&out[1], f), eq + 20.0 * cross.log10(), "surround", f);
        }

        // Live change: ambience only. 500 Hz is far below its 4.5 kHz low-pass.
        s.fx.surround = 0.0;
        s.fx.ambience = 1.0;
        engine.push_controls(&s);
        let out = process(&benchmark, &dir);
        let eq = response_db(&s, 500.0) + s.effective_preamp();
        check(gain_db(&out[0], 500.0), eq, "direct", 500.0);
        check(gain_db(&out[1], 500.0), eq + 20.0 * mix_gains(&s).2.log10(), "ambience", 500.0);
        let first = out[1].iter().position(|v| v.abs() > 30.0).unwrap();
        assert!((910..=930).contains(&first), "ambience starts at sample {first}, not 19 ms");

        engine.stop();
        let out = process(&benchmark, &dir);
        for f in freqs {
            check(gain_db(&out[0], f), 0.0, "off", f);
        }
    }
}
