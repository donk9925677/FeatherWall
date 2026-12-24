//! Lightweight zero-allocation WASAPI loopback audio spectrum capture (64 bins)
//! for Wallpaper Engine audio visualizers (bars, rings, and AUDIOPROCESSING effects).
use std::{
    f32::consts::TAU,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    },
};

pub const SPECTRUM_BINS: usize = 64;

pub struct AudioSpectrum {
    bins: Arc<Mutex<[f32; SPECTRUM_BINS]>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl AudioSpectrum {
    pub fn start() -> Self {
        let bins = Arc::new(Mutex::new([0.0f32; SPECTRUM_BINS]));
        let stop = Arc::new(AtomicBool::new(false));
        let b2 = Arc::clone(&bins);
        let s2 = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("fw-audio-fft".into())
            .spawn(move || unsafe { capture_loop(b2, s2) })
            .ok();
        Self { bins, stop, worker }
    }

    pub fn snapshot(&self) -> [f32; SPECTRUM_BINS] {
        self.bins.lock().map(|g| *g).unwrap_or([0.0; SPECTRUM_BINS])
    }
}

impl Drop for AudioSpectrum {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

const FFT_N: usize = 512;

fn fft_magnitudes(samples: &[f32; FFT_N]) -> [f32; SPECTRUM_BINS] {
    let mut re = [0.0f32; FFT_N];
    let mut im = [0.0f32; FFT_N];
    // Hann window
    for i in 0..FFT_N {
        let w = 0.5 * (1.0 - (TAU * i as f32 / (FFT_N - 1) as f32).cos());
        re[i] = samples[i] * w;
    }
    // Bit-reversal permutation
    let mut j = 0usize;
    for i in 1..FFT_N {
        let mut bit = FFT_N >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
        }
    }
    // Iterative radix-2 Cooley-Tukey FFT
    let mut len = 2usize;
    while len <= FFT_N {
        let ang = -TAU / len as f32;
        let wlen_re = ang.cos();
        let wlen_im = ang.sin();
        let half = len / 2;
        let mut start = 0;
        while start < FFT_N {
            let (mut w_re, mut w_im) = (1.0f32, 0.0f32);
            for k in 0..half {
                let u_re = re[start + k];
                let u_im = im[start + k];
                let v_re = re[start + k + half] * w_re - im[start + k + half] * w_im;
                let v_im = re[start + k + half] * w_im + im[start + k + half] * w_re;
                re[start + k] = u_re + v_re;
                im[start + k] = u_im + v_im;
                re[start + k + half] = u_re - v_re;
                im[start + k + half] = u_im - v_im;
                let nre = w_re * wlen_re - w_im * wlen_im;
                let nim = w_re * wlen_im + w_im * wlen_re;
                w_re = nre;
                w_im = nim;
            }
            start += len;
        }
        len <<= 1;
    }

    // Logarithmic perceptual grouping into 64 bins (covers ~40 Hz to ~14 kHz)
    let mut out = [0.0f32; SPECTRUM_BINS];
    let half_n = (FFT_N / 2) as f32;
    for b in 0..SPECTRUM_BINS {
        let t0 = b as f32 / SPECTRUM_BINS as f32;
        let t1 = (b + 1) as f32 / SPECTRUM_BINS as f32;
        let k0 = ((half_n.powf(t0)).floor() as usize).clamp(1, FFT_N / 2 - 1);
        let k1 = ((half_n.powf(t1)).ceil() as usize).clamp(k0 + 1, FFT_N / 2);
        let mut peak = 0.0f32;
        for k in k0..k1 {
            let mag = (re[k] * re[k] + im[k] * im[k]).sqrt() / (FFT_N as f32 * 0.25);
            if mag > peak {
                peak = mag;
            }
        }
        // Slight high-frequency tilt + soft compression to match WE visualizer response
        let tilt = 1.0 + (b as f32 / SPECTRUM_BINS as f32) * 1.4;
        out[b] = (peak * tilt * 2.2).powf(0.75).clamp(0.0, 1.0);
    }
    out
}

unsafe fn capture_loop(bins: Arc<Mutex<[f32; SPECTRUM_BINS]>>, stop: Arc<AtomicBool>) {
    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    let _ = capture_inner(&bins, &stop);
    CoUninitialize();
}

unsafe fn capture_inner(
    bins: &Arc<Mutex<[f32; SPECTRUM_BINS]>>,
    stop: &Arc<AtomicBool>,
) -> windows::core::Result<()> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
    let mix_ptr = client.GetMixFormat()?;
    if mix_ptr.is_null() {
        return Ok(());
    }
    let wf = *mix_ptr;
    let channels = (wf.nChannels as usize).max(1);
    let bits = wf.wBitsPerSample;
    let is_float = wf.wFormatTag == 3
        || (wf.wFormatTag == 0xFFFE && bits == 32);

    // 40ms loopback buffer
    let hr = client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK,
        400_000,
        0,
        mix_ptr,
        None,
    );
    CoTaskMemFree(Some(mix_ptr.cast()));
    hr?;

    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;

    let mut ring = [0.0f32; FFT_N];
    let mut write_pos = 0usize;
    let mut smoothed = [0.0f32; SPECTRUM_BINS];

    while !stop.load(Ordering::Relaxed) {
        let mut got_audio = false;
        while let Ok(pkt) = capture.GetNextPacketSize() {
            if pkt == 0 {
                break;
            }
            let mut data_ptr = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            if capture
                .GetBuffer(&mut data_ptr, &mut frames, &mut flags, None, None)
                .is_err()
            {
                break;
            }
            let silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
            if !silent && !data_ptr.is_null() && frames > 0 {
                got_audio = true;
                if is_float && bits == 32 {
                    let slice = std::slice::from_raw_parts(
                        data_ptr as *const f32,
                        frames as usize * channels,
                    );
                    for f in 0..frames as usize {
                        let mut sum = 0.0f32;
                        for ch in 0..channels {
                            sum += slice[f * channels + ch];
                        }
                        ring[write_pos] = sum / channels as f32;
                        write_pos = (write_pos + 1) % FFT_N;
                    }
                } else if bits == 16 {
                    let slice = std::slice::from_raw_parts(
                        data_ptr as *const i16,
                        frames as usize * channels,
                    );
                    for f in 0..frames as usize {
                        let mut sum = 0.0f32;
                        for ch in 0..channels {
                            sum += slice[f * channels + ch] as f32 / 32768.0;
                        }
                        ring[write_pos] = sum / channels as f32;
                        write_pos = (write_pos + 1) % FFT_N;
                    }
                }
            }
            let _ = capture.ReleaseBuffer(frames);
        }

        if got_audio {
            let mut ordered = [0.0f32; FFT_N];
            for i in 0..FFT_N {
                ordered[i] = ring[(write_pos + i) % FFT_N];
            }
            let raw = fft_magnitudes(&ordered);
            for i in 0..SPECTRUM_BINS {
                let target = raw[i];
                let k = if target > smoothed[i] { 0.65 } else { 0.22 };
                smoothed[i] += (target - smoothed[i]) * k;
            }
        } else {
            for v in &mut smoothed {
                *v *= 0.80;
                if *v < 0.002 {
                    *v = 0.0;
                }
            }
        }

        if let Ok(mut g) = bins.lock() {
            *g = smoothed;
        }
        thread::sleep(Duration::from_millis(24));
    }

    let _ = client.Stop();
    Ok(())
}

#[test]
fn fft_detects_sine_wave_energy() {
    let mut buf = [0.0f32; FFT_N];
    for (i, v) in buf.iter_mut().enumerate() {
        *v = (TAU * 12.0 * i as f32 / FFT_N as f32).sin();
    }
    let spec = fft_magnitudes(&buf);
    let peak = spec.iter().copied().fold(0.0f32, f32::max);
    assert!(peak > 0.3, "expected FFT sine peak > 0.3, got {peak}");
}
