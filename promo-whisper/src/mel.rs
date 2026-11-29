//! Whisper's input: the log-mel spectrogram of 30 s of 16 kHz audio, as
//! `whisper/audio.py` makes it — a centred STFT (reflect padding, a
//! periodic 400-point Hann window, hop 160), its power, the Slaney mel
//! filter bank librosa builds (`librosa.filters.mel(sr=16000, n_fft=400)`),
//! log10 clamped at 1e-10, floored 8 below its peak, then `(x + 4) / 4`.

use rustfft::num_complex::Complex;

pub const RATE: usize = 16_000;
pub const N_FFT: usize = 400;
pub const HOP: usize = 160;
/// 30 s: what one window always holds, padded with silence.
pub const SAMPLES: usize = 30 * RATE;
pub const FRAMES: usize = SAMPLES / HOP;

fn hz_to_mel(f: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = 6.4f64.ln() / 27.0;
    if f >= min_log_hz {
        min_log_mel + (f / min_log_hz).ln() / logstep
    } else {
        f / f_sp
    }
}

fn mel_to_hz(m: f64) -> f64 {
    let f_sp = 200.0 / 3.0;
    let min_log_hz = 1000.0;
    let min_log_mel = min_log_hz / f_sp;
    let logstep = 6.4f64.ln() / 27.0;
    if m >= min_log_mel {
        min_log_hz * (logstep * (m - min_log_mel)).exp()
    } else {
        f_sp * m
    }
}

/// The Slaney-normalised triangular filters, [mels][N_FFT / 2 + 1].
pub fn filters(mels: usize) -> Vec<Vec<f64>> {
    let bins = N_FFT / 2 + 1;
    let nyquist = RATE as f64 / 2.0;
    let fft_freqs: Vec<f64> = (0..bins)
        .map(|i| i as f64 * nyquist / (bins - 1) as f64)
        .collect();
    let (lo, hi) = (hz_to_mel(0.0), hz_to_mel(nyquist));
    let mel_f: Vec<f64> = (0..mels + 2)
        .map(|i| mel_to_hz(lo + (hi - lo) * i as f64 / (mels + 1) as f64))
        .collect();
    (0..mels)
        .map(|i| {
            let (a, b) = (mel_f[i + 1] - mel_f[i], mel_f[i + 2] - mel_f[i + 1]);
            let norm = 2.0 / (mel_f[i + 2] - mel_f[i]);
            fft_freqs
                .iter()
                .map(|&f| {
                    let lower = (f - mel_f[i]) / a;
                    let upper = (mel_f[i + 2] - f) / b;
                    lower.min(upper).max(0.0) * norm
                })
                .collect()
        })
        .collect()
}

/// The log-mel of `samples` (16 kHz mono, at most 30 s), padded with
/// silence to 30 s: `mels` rows of [`FRAMES`], row-major.
pub fn log_mel(samples: &[f32], mels: usize) -> Vec<f32> {
    let mut audio: Vec<f64> = samples
        .iter()
        .take(SAMPLES)
        .map(|&s| f64::from(s))
        .collect();
    audio.resize(SAMPLES, 0.0);
    // Centre: reflect N_FFT / 2 on each side.
    let pad = N_FFT / 2;
    let mut padded = Vec::with_capacity(SAMPLES + 2 * pad);
    padded.extend((1..=pad).rev().map(|i| audio[i]));
    padded.extend_from_slice(&audio);
    padded.extend((1..=pad).map(|i| audio[SAMPLES - 1 - i]));
    let window: Vec<f64> = (0..N_FFT)
        .map(|n| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / N_FFT as f64).cos())
        .collect();
    let fft = rustfft::FftPlanner::<f64>::new().plan_fft_forward(N_FFT);
    let bank = filters(mels);
    let bins = N_FFT / 2 + 1;
    // The STFT has FRAMES + 1 frames; the last is dropped, as audio.py does.
    let mut out = vec![0f64; mels * FRAMES];
    let mut buffer = vec![Complex::new(0.0, 0.0); N_FFT];
    let mut power = vec![0f64; bins];
    for t in 0..FRAMES {
        let at = t * HOP;
        for (n, slot) in buffer.iter_mut().enumerate() {
            *slot = Complex::new(padded[at + n] * window[n], 0.0);
        }
        fft.process(&mut buffer);
        for (k, p) in power.iter_mut().enumerate() {
            *p = buffer[k].norm_sqr();
        }
        for (m, filter) in bank.iter().enumerate() {
            let e: f64 = filter.iter().zip(&power).map(|(w, p)| w * p).sum();
            out[m * FRAMES + t] = e.max(1e-10).log10();
        }
    }
    let peak = out.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    out.iter()
        .map(|&x| ((x.max(peak - 8.0) + 4.0) / 4.0) as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_bank_is_librosas() {
        // librosa.filters.mel(sr=16000, n_fft=400, n_mels=80), worked by
        // hand: the first triangle spans 0–74.48 Hz, peaks at 37.24 Hz, and
        // bin 1 (40 Hz) sits 0.9259 up its falling side × 2 / 74.48.
        let bank = filters(80);
        assert_eq!(bank.len(), 80);
        assert_eq!(bank[0].len(), 201);
        assert!((bank[0][1] - 0.024_862_04).abs() < 1e-6, "{}", bank[0][1]);
        assert!(bank[0][0].abs() < 1e-12 && bank[0][2].abs() < 1e-12);
        // Every bin above zero falls under some filter; none below zero.
        assert!(bank.iter().flatten().all(|w| *w >= 0.0));
        assert!(
            (1..200).all(|k| bank.iter().any(|row| row[k] > 0.0)),
            "a gap in the bank"
        );
    }

    #[test]
    fn a_tone_lights_its_own_band() {
        let tone: Vec<f32> = (0..RATE)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / RATE as f32).sin() * 0.5)
            .collect();
        let mel = log_mel(&tone, 80);
        let frame = 50;
        let band = (0..80)
            .max_by(|&a, &b| mel[a * FRAMES + frame].total_cmp(&mel[b * FRAMES + frame]))
            .unwrap();
        let centre = |m: usize| {
            let row = &filters(80)[m];
            let k = (0..201).max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap();
            k as f64 * 40.0
        };
        assert!(
            (centre(band) - 1000.0).abs() < 80.0,
            "band {band} at {} Hz",
            centre(band)
        );
        // The padded silence sits at the floor, 8 under the peak.
        let peak = mel.iter().copied().fold(f32::MIN, f32::max);
        assert!((mel[FRAMES - 1] - (peak - 2.0)).abs() < 1e-5);
    }
}
