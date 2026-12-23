//! Audio level capture for the visualizer: records the monitor of the real
//! output device with `pw-record` and turns it into a stream of peak levels.

use std::collections::VecDeque;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

const RATE: usize = 16_000;
/// 256 samples at 16 kHz = 16 ms per level, about one per display frame.
const CHUNK: usize = 256;

pub struct Visualizer {
    child: Option<Child>,
    target: Option<String>,
    pub levels: Arc<Mutex<VecDeque<f32>>>,
}

impl Visualizer {
    pub fn new() -> Self {
        Self { child: None, target: None, levels: Arc::new(Mutex::new(VecDeque::new())) }
    }

    pub fn start(&mut self, target: &str) {
        let running = matches!(self.child.as_mut().map(|c| c.try_wait()), Some(Ok(None)));
        if running && self.target.as_deref() == Some(target) {
            return;
        }
        self.stop();
        let mut cmd = Command::new("pw-record");
        cmd.args(["--raw", "--format", "f32", "--channels", "1", "--latency", "16ms"])
            .args(["--rate", &RATE.to_string(), "--target", target])
            .args([
                "-P",
                "{ stream.capture.sink = true node.name = resona_visualizer \
                   node.description = \"Resona visualizer\" node.passive = true }",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let Ok(mut child) = cmd.spawn() else { return };
        let Some(mut out) = child.stdout.take() else { return };
        let levels = self.levels.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; CHUNK * 4];
            while out.read_exact(&mut buf).is_ok() {
                let peak = buf
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]).abs())
                    .fold(0.0f32, f32::max);
                let mut q = levels.lock().unwrap();
                q.push_back(peak.min(1.0));
                while q.len() > 64 {
                    q.pop_front();
                }
            }
        });
        self.child = Some(child);
        self.target = Some(target.to_string());
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.target = None;
    }

    /// Levels captured since the last call.
    pub fn drain(&self) -> Vec<f32> {
        self.levels.lock().unwrap().drain(..).collect()
    }
}

impl Drop for Visualizer {
    fn drop(&mut self) {
        self.stop();
    }
}
