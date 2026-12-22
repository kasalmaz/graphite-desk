use serde::Serialize;
use std::f32::consts::PI;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};

const FFT_SIZE: usize = 512;
const NUM_BANDS: usize = 24;
const WAVE_FORMAT_PCM_TAG: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE_TAG: u16 = 0xFFFE;

#[derive(Debug, Clone, Serialize)]
pub struct AudioFrame {
    pub bands: [u8; NUM_BANDS],
    pub bass: u8,
    pub level: u8,
    pub active: bool,
}

impl Default for AudioFrame {
    fn default() -> Self {
        Self {
            bands: [0; NUM_BANDS],
            bass: 0,
            level: 0,
            active: false,
        }
    }
}

pub struct AudioVisualizer {
    latest: Arc<Mutex<AudioFrame>>,
    enabled: Arc<AtomicBool>,
}

impl AudioVisualizer {
    pub fn start() -> Arc<Self> {
        let latest = Arc::new(Mutex::new(AudioFrame::default()));
        let enabled = Arc::new(AtomicBool::new(true));

        let viz = Arc::new(Self {
            latest: Arc::clone(&latest),
            enabled: Arc::clone(&enabled),
        });

        let latest_bg = Arc::clone(&latest);
        let enabled_bg = Arc::clone(&enabled);

        thread::spawn(move || {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let _should_uninit = hr.is_ok();

            loop {
                if !enabled_bg.load(Ordering::Relaxed) {
                    if let Ok(mut g) = latest_bg.lock() {
                        *g = AudioFrame::default();
                    }
                    thread::sleep(Duration::from_millis(200));
                    continue;
                }

                run_loopback_session(&enabled_bg, &latest_bg);

                if let Ok(mut g) = latest_bg.lock() {
                    *g = AudioFrame::default();
                }
                thread::sleep(Duration::from_millis(800));
            }

            #[allow(unreachable_code)]
            if _should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        });

        viz
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> AudioFrame {
        self.latest
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

fn run_loopback_session(enabled: &AtomicBool, latest: &Mutex<AudioFrame>) {
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) else {
            return;
        };
        let Ok(client) = device.Activate::<IAudioClient>(CLSCTX_ALL, None) else {
            return;
        };
        let Ok(pwfx) = client.GetMixFormat() else {
            return;
        };
        if pwfx.is_null() {
            return;
        }

        let fmt = parse_wave_format(pwfx);
        let init_res = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            500_000, // 50 мс в единицах 100 нс
            0,
            pwfx,
            None,
        );
        CoTaskMemFree(Some(pwfx as *const c_void));

        if init_res.is_err() {
            return;
        }

        let Ok(capture) = client.GetService::<IAudioCaptureClient>() else {
            return;
        };
        if client.Start().is_err() {
            return;
        }

        let mut ring = [0.0f32; FFT_SIZE];
        let mut ring_pos = 0usize;
        let mut smooth_bands = [0.0f32; NUM_BANDS];
        let mut agc_peak = 0.08f32;

        loop {
            if !enabled.load(Ordering::Relaxed) {
                let _ = client.Stop();
                return;
            }

            let mut received_audio = false;
            loop {
                let Ok(packet_frames) = capture.GetNextPacketSize() else {
                    let _ = client.Stop();
                    return;
                };
                if packet_frames == 0 {
                    break;
                }

                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    let _ = client.Stop();
                    return;
                }

                let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0;
                if is_silent || data_ptr.is_null() {
                    for _ in 0..num_frames {
                        ring[ring_pos] = 0.0;
                        ring_pos = (ring_pos + 1) & (FFT_SIZE - 1);
                    }
                } else {
                    let frame_bytes = fmt.block_align.max(1);
                    let total_bytes = (num_frames as usize).saturating_mul(frame_bytes);
                    let slice = std::slice::from_raw_parts(data_ptr, total_bytes);
                    push_pcm_to_ring(slice, num_frames as usize, &fmt, &mut ring, &mut ring_pos);
                    received_audio = true;
                }

                if capture.ReleaseBuffer(num_frames).is_err() {
                    let _ = client.Stop();
                    return;
                }
            }

            // Собираем линейный буфер последних FFT_SIZE сэмплов для анализа
            let mut linear = [0.0f32; FFT_SIZE];
            for (i, out) in linear.iter_mut().enumerate() {
                *out = ring[(ring_pos + i) & (FFT_SIZE - 1)];
            }
            if !received_audio && smooth_bands.iter().all(|&v| v < 0.005) {
                if let Ok(mut g) = latest.lock() {
                    *g = AudioFrame::default();
                }
            } else {
                let frame = compute_spectrum_24(
                    &linear,
                    fmt.sample_rate,
                    &mut smooth_bands,
                    &mut agc_peak,
                );
                if let Ok(mut g) = latest.lock() {
                    *g = frame;
                }
            }

            thread::sleep(Duration::from_millis(33));
        }
    }
}

struct ParsedFormat {
    channels: usize,
    sample_rate: u32,
    bits: u16,
    block_align: usize,
    is_float: bool,
}

unsafe fn parse_wave_format(pwfx: *const WAVEFORMATEX) -> ParsedFormat {
    let wfx = std::ptr::read_unaligned(pwfx);
    let mut is_float = wfx.wFormatTag == WAVE_FORMAT_IEEE_FLOAT_TAG;
    if wfx.wFormatTag == WAVE_FORMAT_EXTENSIBLE_TAG && wfx.cbSize >= 22 {
        // SubFormat GUID в WAVEFORMATEXTENSIBLE начинается со смещения 24 байта
        let sub_ptr = (pwfx as *const u8).add(24);
        let sub_data1 = u32::from_le_bytes(std::ptr::read_unaligned(sub_ptr as *const [u8; 4]));
        if sub_data1 == WAVE_FORMAT_IEEE_FLOAT_TAG as u32 {
            is_float = true;
        } else if sub_data1 == WAVE_FORMAT_PCM_TAG as u32 {
            is_float = false;
        }
    }
    ParsedFormat {
        channels: (wfx.nChannels as usize).max(1),
        sample_rate: wfx.nSamplesPerSec.max(8000),
        bits: wfx.wBitsPerSample,
        block_align: (wfx.nBlockAlign as usize).max(1),
        is_float,
    }
}

fn push_pcm_to_ring(
    bytes: &[u8],
    frames: usize,
    fmt: &ParsedFormat,
    ring: &mut [f32; FFT_SIZE],
    ring_pos: &mut usize,
) {
    let ch = fmt.channels;
    let bytes_per_sample = (fmt.bits as usize / 8).max(1);
    for f in 0..frames {
        let frame_off = f * fmt.block_align;
        if frame_off + fmt.block_align > bytes.len() {
            break;
        }
        let mut sum = 0.0f32;
        for c in 0..ch {
            let off = frame_off + c * bytes_per_sample;
            if off + bytes_per_sample > bytes.len() {
                break;
            }
            let sample = match (fmt.is_float, fmt.bits) {
                (true, 32) => f32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]),
                (false, 16) => i16::from_le_bytes([bytes[off], bytes[off + 1]]) as f32 / 32768.0,
                (false, 24) => {
                    let raw = ((bytes[off] as i32)
                        | ((bytes[off + 1] as i32) << 8)
                        | ((bytes[off + 2] as i32) << 16))
                        << 8
                        >> 8;
                    raw as f32 / 8_388_608.0
                }
                (false, 32) => {
                    i32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
                        as f32
                        / 2_147_483_648.0
                }
                _ => 0.0,
            };
            if sample.is_finite() {
                sum += sample;
            }
        }
        ring[*ring_pos] = (sum / ch as f32).clamp(-1.0, 1.0);
        *ring_pos = (*ring_pos + 1) & (FFT_SIZE - 1);
    }
}

pub(crate) fn compute_spectrum_24(
    samples: &[f32; FFT_SIZE],
    sample_rate: u32,
    smooth_bands: &mut [f32; NUM_BANDS],
    agc_peak: &mut f32,
) -> AudioFrame {
    let mut sum_sq = 0.0f32;
    for &s in samples {
        sum_sq += s * s;
    }
    let rms = (sum_sq / FFT_SIZE as f32).sqrt();

    if rms < 0.0005 {
        let mut max_val = 0.0f32;
        for b in smooth_bands.iter_mut() {
            *b *= 0.78;
            if *b < 0.004 {
                *b = 0.0;
            }
            if *b > max_val {
                max_val = *b;
            }
        }
        *agc_peak = (*agc_peak * 0.992).max(0.08);
        if max_val < 0.006 {
            return AudioFrame::default();
        }
        return pack_audio_frame(smooth_bands, true);
    }

    let mut re = [0.0f32; FFT_SIZE];
    let mut im = [0.0f32; FFT_SIZE];
    let denom = (FFT_SIZE - 1) as f32;
    for i in 0..FFT_SIZE {
        let hann = 0.5 * (1.0 - ((2.0 * PI * i as f32) / denom).cos());
        re[i] = samples[i] * hann;
    }
    fft_512(&mut re, &mut im);

    let nyquist = (sample_rate as f32 * 0.5).max(4000.0);
    let min_freq = 45.0f32;
    let max_freq = nyquist.min(14000.0);
    let bin_hz = sample_rate as f32 / FFT_SIZE as f32;

    let mut raw_bands = [0.0f32; NUM_BANDS];
    let mut frame_peak = 0.0f32;

    for b in 0..NUM_BANDS {
        let t0 = b as f32 / NUM_BANDS as f32;
        let t1 = (b + 1) as f32 / NUM_BANDS as f32;
        let f0 = min_freq * (max_freq / min_freq).powf(t0);
        let f1 = min_freq * (max_freq / min_freq).powf(t1);

        let bin0 = ((f0 / bin_hz).floor() as usize).clamp(1, FFT_SIZE / 2 - 1);
        let bin1 = ((f1 / bin_hz).ceil() as usize).clamp(bin0 + 1, FFT_SIZE / 2);

        let mut max_mag = 0.0f32;
        for k in bin0..bin1 {
            let mag = (re[k] * re[k] + im[k] * im[k]).sqrt() / (FFT_SIZE as f32 * 0.25);
            if mag > max_mag {
                max_mag = mag;
            }
        }
        // Лёгкий подъём для высоких полос, где энергия музыки обычно ниже, чем в басе
        let tilt = 1.0 + (b as f32 / NUM_BANDS as f32) * 0.65;
        let val = max_mag * tilt;
        raw_bands[b] = val;
        if val > frame_peak {
            frame_peak = val;
        }
    }

    if frame_peak > *agc_peak {
        *agc_peak = *agc_peak * 0.4 + frame_peak * 0.6;
    } else {
        *agc_peak = (*agc_peak * 0.992).max(0.08);
    }

    let norm = (*agc_peak).max(0.08);
    for b in 0..NUM_BANDS {
        let target = (raw_bands[b] / norm).sqrt().clamp(0.0, 1.0);
        if target > smooth_bands[b] {
            smooth_bands[b] = smooth_bands[b] * 0.42 + target * 0.58;
        } else {
            smooth_bands[b] = smooth_bands[b] * 0.82 + target * 0.18;
        }
    }

    pack_audio_frame(smooth_bands, true)
}

fn pack_audio_frame(smooth_bands: &[f32; NUM_BANDS], active: bool) -> AudioFrame {
    let mut bands = [0u8; NUM_BANDS];
    let mut sum_all = 0u32;
    let mut sum_bass = 0u32;
    for i in 0..NUM_BANDS {
        let v = (smooth_bands[i].clamp(0.0, 1.0) * 255.0).round() as u8;
        bands[i] = v;
        sum_all += v as u32;
        if i < 5 {
            sum_bass += v as u32;
        }
    }
    let bass = ((sum_bass / 5) as u8).max(bands[0]).max(bands[1]);
    let level = (sum_all / NUM_BANDS as u32) as u8;
    AudioFrame {
        bands,
        bass,
        level,
        active,
    }
}

fn fft_512(re: &mut [f32; FFT_SIZE], im: &mut [f32; FFT_SIZE]) {
    let mut j = 0usize;
    for i in 1..FFT_SIZE {
        let mut bit = FFT_SIZE >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= FFT_SIZE {
        let half = len / 2;
        let angle = -2.0 * PI / len as f32;
        let wlen_r = angle.cos();
        let wlen_i = angle.sin();
        let mut i = 0usize;
        while i < FFT_SIZE {
            let mut wr = 1.0f32;
            let mut wi = 0.0f32;
            for k in 0..half {
                let even = i + k;
                let odd = even + half;
                let tr = re[odd] * wr - im[odd] * wi;
                let ti = re[odd] * wi + im[odd] * wr;
                re[odd] = re[even] - tr;
                im[odd] = im[even] - ti;
                re[even] += tr;
                im[even] += ti;

                let next_wr = wr * wlen_r - wi * wlen_i;
                wi = wr * wlen_i + wi * wlen_r;
                wr = next_wr;
            }
            i += len;
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_detects_bass_sine_and_silence() {
        let mut sine = [0.0f32; FFT_SIZE];
        let sr = 48000u32;
        for i in 0..FFT_SIZE {
            sine[i] = (2.0 * PI * 120.0 * (i as f32) / (sr as f32)).sin() * 0.6;
        }

        let mut smooth = [0.0f32; NUM_BANDS];
        let mut agc = 0.08f32;
        let mut frame = AudioFrame::default();
        for _ in 0..4 {
            frame = compute_spectrum_24(&sine, sr, &mut smooth, &mut agc);
        }
        assert!(frame.active);
        assert!(frame.bass > 120, "expected strong bass, got {}", frame.bass);
        let low_peak = frame.bands[0..5].iter().copied().max().unwrap_or(0);
        let high_peak = frame.bands[18..24].iter().copied().max().unwrap_or(0);
        assert!(low_peak > high_peak);

        let silence = [0.0f32; FFT_SIZE];
        let mut silent_frame = frame;
        for _ in 0..40 {
            silent_frame = compute_spectrum_24(&silence, sr, &mut smooth, &mut agc);
        }
        assert!(!silent_frame.active);
        assert_eq!(silent_frame.bass, 0);
        assert_eq!(silent_frame.level, 0);
        assert!(silent_frame.bands.iter().all(|&b| b == 0));
    }
}
