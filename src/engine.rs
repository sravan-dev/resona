//! The audio engine: a PipeWire filter-chain (biquad DSP) run as a child
//! process. It exposes a virtual "Resona Equalizer" sink, processes the audio
//! and plays it into the chosen real output. Parameters are changed live with
//! `pw-cli set-param`, so moving a slider never interrupts playback.

use crate::settings::*;
use serde_json::Value;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

pub const SINK_NAME: &str = "resona_eq_sink";
const OUT_NAME: &str = "resona_eq_output";

#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    pub name: String,
    pub description: String,
}

pub struct Engine {
    child: Option<Child>,
    updates: Sender<String>,
    limiter: bool,
}

impl Engine {
    pub fn new() -> Self {
        // A single worker applies updates in order and skips stale ones.
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            while let Ok(mut arg) = rx.recv() {
                while let Ok(newer) = rx.try_recv() {
                    arg = newer;
                }
                let _ = Command::new("pw-cli")
                    .args(["set-param", SINK_NAME, "Props", &arg])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        });
        Self { child: None, updates: tx, limiter: has_limiter() }
    }

    pub fn start(&mut self, s: &Settings, target: &str) -> io::Result<()> {
        self.stop();
        self.limiter = has_limiter();
        let dir = runtime_dir();
        fs::create_dir_all(&dir)?;
        let path = dir.join("filter-chain.conf");
        fs::write(&path, build_config(s, target))?;

        let mut cmd = Command::new("pipewire");
        cmd.arg("-c")
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // If Resona dies, take the filter down with it.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        self.child = Some(cmd.spawn()?);
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.as_mut().map(|c| c.try_wait()), Some(Ok(None)))
    }

    pub fn push_controls(&mut self, s: &Settings) {
        if !self.is_running() {
            return;
        }
        let body: Vec<String> = controls(s, self.limiter)
            .into_iter()
            .map(|(k, v)| format!("\"{k}\" {v:.6}"))
            .collect();
        let _ = self.updates.send(format!("{{ params = [ {} ] }}", body.join(" ")));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("resona")
}

fn db_to_lin(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

const LIMITER_PLUGIN: &str = "fast_lookahead_limiter_1913";
const CHANNELS: [(&str, &str); 2] = [("l", "r"), ("r", "l")];

/// Whether the SWH lookahead limiter (package `swh-plugins`) is installed.
/// It powers Dynamic Boost and keeps the output from clipping.
pub fn has_limiter() -> bool {
    let mut dirs: Vec<PathBuf> = std::env::var_os("LADSPA_PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(
        ["/usr/lib/ladspa", "/usr/local/lib/ladspa", "/usr/lib/x86_64-linux-gnu/ladspa"]
            .map(PathBuf::from),
    );
    dirs.iter().any(|d| d.join(format!("{LIMITER_PLUGIN}.so")).exists())
}

/// Stereo mixer gains: (direct, inverted opposite channel, delayed opposite).
/// Surround widens the image with mid/side: L' = M + k·S.
fn mix_gains(s: &Settings) -> (f64, f64, f64) {
    let k = 1.0 + 0.8 * s.fx.surround;
    ((1.0 + k) / 2.0, (k - 1.0) / 2.0, 0.45 * s.fx.ambience)
}

fn limiter_gain(s: &Settings) -> f64 {
    s.fx.dynamic * 12.0
}

fn controls(s: &Settings, limiter: bool) -> Vec<(String, f64)> {
    let pre = db_to_lin(s.effective_preamp());
    let (direct, cross, amb) = mix_gains(s);
    let mut v = Vec::new();
    for (ch, _) in CHANNELS {
        v.push((format!("pre_{ch}:Mult"), pre));
        for i in 0..10 {
            v.push((format!("b{}_{ch}:Gain", i + 1), s.gains[i]));
            v.push((format!("b{}_{ch}:Freq", i + 1), s.freqs[i]));
        }
        v.push((format!("bass_{ch}:Gain"), s.bass_db()));
        v.push((format!("clar_{ch}:Gain"), s.clarity_db()));
        v.push((format!("mix_{ch}:Gain 1"), direct));
        v.push((format!("mix_{ch}:Gain 2"), cross));
        v.push((format!("mix_{ch}:Gain 3"), amb));
    }
    if limiter {
        v.push(("lim:Input gain (dB)".into(), limiter_gain(s)));
    }
    v
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Per channel: preamp → 10 peaking bands → bass shelf → clarity shelf, then a
/// mixer that blends in the inverted (surround) and delayed, darkened
/// (ambience) opposite channel, and finally a stereo lookahead limiter.
pub fn build_config(s: &Settings, target: &str) -> String {
    let limiter = has_limiter();
    let pre = db_to_lin(s.effective_preamp());
    let (direct, cross, amb) = mix_gains(s);
    let mut nodes = Vec::new();
    let mut links: Vec<(String, String)> = Vec::new();
    let mut link = |a: String, b: String| links.push((a, b));

    for (ch, other) in CHANNELS {
        nodes.push(format!(
            "{{ type = builtin name = pre_{ch} label = linear control = {{ \"Mult\" = {pre:.6} \"Add\" = 0.0 }} }}"
        ));
        let mut prev = format!("pre_{ch}");
        for i in 0..10 {
            let name = format!("b{}_{ch}", i + 1);
            nodes.push(format!(
                "{{ type = builtin name = {name} label = bq_peaking control = {{ \"Freq\" = {:.2} \"Q\" = {BAND_Q:.3} \"Gain\" = {:.2} }} }}",
                s.freqs[i], s.gains[i]
            ));
            link(format!("{prev}:Out"), format!("{name}:In"));
            prev = name;
        }
        nodes.push(format!(
            "{{ type = builtin name = bass_{ch} label = bq_lowshelf control = {{ \"Freq\" = {BASS_FREQ:.1} \"Q\" = {SHELF_Q:.3} \"Gain\" = {:.2} }} }}",
            s.bass_db()
        ));
        nodes.push(format!(
            "{{ type = builtin name = clar_{ch} label = bq_highshelf control = {{ \"Freq\" = {CLARITY_FREQ:.1} \"Q\" = {SHELF_Q:.3} \"Gain\" = {:.2} }} }}",
            s.clarity_db()
        ));
        link(format!("{prev}:Out"), format!("bass_{ch}:In"));
        link(format!("bass_{ch}:Out"), format!("clar_{ch}:In"));

        let delay = if ch == "l" { 0.019 } else { 0.027 };
        nodes.push(format!("{{ type = builtin name = inv_{ch} label = invert }}"));
        nodes.push(format!(
            "{{ type = builtin name = dly_{ch} label = delay config = {{ \"max-delay\" = 0.1 }} control = {{ \"Delay (s)\" = {delay} }} }}"
        ));
        nodes.push(format!(
            "{{ type = builtin name = lp_{ch} label = bq_lowpass control = {{ \"Freq\" = 4500.0 \"Q\" = 0.707 }} }}"
        ));
        nodes.push(format!(
            "{{ type = builtin name = mix_{ch} label = mixer control = {{ \"Gain 1\" = {direct:.6} \"Gain 2\" = {cross:.6} \"Gain 3\" = {amb:.6} }} }}"
        ));
        link(format!("clar_{ch}:Out"), format!("mix_{ch}:In 1"));
        link(format!("clar_{ch}:Out"), format!("inv_{ch}:In"));
        link(format!("clar_{ch}:Out"), format!("dly_{ch}:In"));
        link(format!("dly_{ch}:Out"), format!("lp_{ch}:In"));
        link(format!("inv_{other}:Out"), format!("mix_{ch}:In 2"));
        link(format!("lp_{other}:Out"), format!("mix_{ch}:In 3"));
    }

    let outputs = if limiter {
        nodes.push(format!(
            "{{ type = ladspa name = lim plugin = {LIMITER_PLUGIN} label = fastLookaheadLimiter control = {{ \"Input gain (dB)\" = {:.2} \"Limit (dB)\" = -1.0 \"Release time (s)\" = 0.08 }} }}",
            limiter_gain(s)
        ));
        link("mix_l:Out".into(), "lim:Input 1".into());
        link("mix_r:Out".into(), "lim:Input 2".into());
        "\"lim:Output 1\" \"lim:Output 2\""
    } else {
        "\"mix_l:Out\" \"mix_r:Out\""
    };

    let nodes: String = nodes.iter().map(|n| format!("          {n}\n")).collect();
    let links: String = links
        .iter()
        .map(|(a, b)| format!("          {{ output = \"{a}\" input = \"{b}\" }}\n"))
        .collect();

    format!(
        r#"# Generated by Resona. Rewritten every time the equalizer starts.
context.properties = {{ log.level = 0 }}
context.spa-libs = {{
  audio.convert.* = audioconvert/libspa-audioconvert
  support.*       = support/libspa-support
}}
context.modules = [
  {{ name = libpipewire-module-rt args = {{ }} flags = [ ifexists nofail ] }}
  {{ name = libpipewire-module-protocol-native }}
  {{ name = libpipewire-module-client-node }}
  {{ name = libpipewire-module-adapter }}
  {{ name = libpipewire-module-filter-chain
    args = {{
      node.description = "Resona Equalizer"
      media.name       = "Resona Equalizer"
      filter.graph = {{
        nodes = [
{nodes}        ]
        links = [
{links}        ]
        inputs  = [ "pre_l:In" "pre_r:In" ]
        outputs = [ {outputs} ]
      }}
      audio.channels = 2
      audio.position = [ FL FR ]
      capture.props = {{
        node.name   = "{SINK_NAME}"
        media.class = Audio/Sink
      }}
      playback.props = {{
        node.name     = "{OUT_NAME}"
        node.passive  = true
        target.object = {target}
      }}
    }}
  }}
]
"#,
        target = quote(target)
    )
}

fn pw_dump() -> Vec<Value> {
    Command::new("pw-dump")
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

/// Real output devices, excluding Resona's own sink.
pub fn list_sinks() -> Vec<Sink> {
    let mut sinks: Vec<Sink> = pw_dump()
        .iter()
        .filter_map(|o| {
            let p = &o["info"]["props"];
            if p["media.class"].as_str() != Some("Audio/Sink") {
                return None;
            }
            let name = p["node.name"].as_str()?.to_string();
            if name == SINK_NAME {
                return None;
            }
            let description = p["node.description"]
                .as_str()
                .or(p["node.nick"].as_str())
                .unwrap_or(&name)
                .to_string();
            Some(Sink { name, description })
        })
        .collect();
    sinks.sort_by(|a, b| a.description.cmp(&b.description));
    sinks
}

fn node_exists(name: &str) -> bool {
    pw_dump()
        .iter()
        .any(|o| o["info"]["props"]["node.name"].as_str() == Some(name))
}

pub fn wait_for_node(name: &str, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if node_exists(name) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// `node.name` of the current default output, if any.
pub fn default_sink() -> Option<String> {
    let out = Command::new("pw-metadata")
        .args(["-n", "default", "0", "default.audio.sink"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let start = text.find("value:'")? + "value:'".len();
    let end = start + text[start..].find('\'')?;
    let v: Value = serde_json::from_str(&text[start..end]).ok()?;
    v["name"].as_str().map(str::to_string)
}

pub fn set_default_sink(name: &str) {
    let value = serde_json::json!({ "name": name }).to_string();
    let _ = Command::new("pw-metadata")
        .args([
            "-n",
            "default",
            "0",
            "default.configured.audio.sink",
            &value,
            "Spa:String:JSON",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_wires_both_channels() {
        let conf = build_config(&Settings::default(), "bluez_output.F8:31:66:A3:7B:DD");
        assert!(conf.contains("target.object = \"bluez_output.F8:31:66:A3:7B:DD\""));
        for (ch, other) in CHANNELS {
            assert!(conf.contains(&format!("{{ output = \"pre_{ch}:Out\" input = \"b1_{ch}:In\" }}")));
            assert!(conf.contains(&format!("{{ output = \"inv_{other}:Out\" input = \"mix_{ch}:In 2\" }}")));
        }
    }

    #[test]
    fn controls_cover_all_parameters() {
        // Per channel: preamp + 10×(gain, freq) + 2 shelves + 3 mixer gains.
        assert_eq!(controls(&Settings::default(), false).len(), 2 * 26);
        assert_eq!(controls(&Settings::default(), true).len(), 2 * 26 + 1);
    }

    #[test]
    fn surround_off_is_transparent() {
        let (direct, cross, amb) = mix_gains(&Settings::default());
        assert_eq!((direct, cross, amb), (1.0, 0.0, 0.0));
    }
}
