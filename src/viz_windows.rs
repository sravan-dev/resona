//! Audio level capture for the visualizer: records what the output device is
//! playing (WASAPI loopback) and turns it into a stream of peak levels.

use crate::engine::{enumerator, RENDER_PREFIX};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{Result, HSTRING};
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

const RATE: u32 = 16_000;
/// 256 samples at 16 kHz = 16 ms per level, about one per display frame.
const CHUNK: usize = 256;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

struct Capture {
    target: String,
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

pub struct Visualizer {
    capture: Option<Capture>,
    levels: Arc<Mutex<VecDeque<f32>>>,
}

impl Visualizer {
    pub fn new() -> Self {
        Self { capture: None, levels: Arc::new(Mutex::new(VecDeque::new())) }
    }

    pub fn start(&mut self, target: &str) {
        if self.capture.as_ref().is_some_and(|c| c.target == target && !c.thread.is_finished()) {
            return;
        }
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        let (flag, levels, id) = (stop.clone(), self.levels.clone(), format!("{RENDER_PREFIX}{target}"));
        let thread = std::thread::spawn(move || {
            let _ = record(&id, &flag, &levels);
        });
        self.capture = Some(Capture { target: target.to_string(), stop, thread });
    }

    pub fn stop(&mut self) {
        if let Some(c) = self.capture.take() {
            c.stop.store(true, Ordering::Relaxed);
            let _ = c.thread.join();
        }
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

fn record(id: &str, stop: &AtomicBool, levels: &Mutex<VecDeque<f32>>) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let device = enumerator()?.GetDevice(&HSTRING::from(id))?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            1_000_000, // 100 ms, in 100 ns units
            0,
            &format,
            None,
        )?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let (mut peak, mut count) = (0.0f32, 0);
        while !stop.load(Ordering::Relaxed) {
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                for i in 0..frames as usize {
                    if !silent {
                        peak = peak.max((data as *const f32).add(i).read_unaligned().abs());
                    }
                    count += 1;
                    if count == CHUNK {
                        let mut q = levels.lock().unwrap();
                        q.push_back(peak.min(1.0));
                        while q.len() > 64 {
                            q.pop_front();
                        }
                        (peak, count) = (0.0, 0);
                    }
                }
                capture.ReleaseBuffer(frames)?;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        client.Stop()
    }
}
