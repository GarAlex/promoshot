//! MP3 and FLAC decoded in Rust against ffmpeg's decode of the same
//! file (issue #36): the same length, the same channels and rate, and the
//! same samples within a decoder's rounding — so a word, a beat or a
//! loudness read from a song lands where it did when ffmpeg read it.
//! `PROMO_DECODE_FILES` (`:`-separated) adds files to compare.

use std::path::{Path, PathBuf};

fn ffmpeg_pcm(path: &Path) -> Option<(Vec<f32>, usize, f64)> {
    let probe = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries"])
        .args(["stream=sample_rate,channels", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&probe.stdout);
    let mut fields = text.trim().split(',');
    let rate: f64 = fields.next()?.trim().parse().ok()?;
    let channels: usize = fields.next()?.trim().parse().ok()?;
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vn", "-f", "f32le", "-acodec", "pcm_f32le", "-"])
        .output()
        .ok()?;
    let samples = out
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    Some((samples, channels, rate))
}

fn compare(path: &Path) {
    let Some((reference, channels, rate)) = ffmpeg_pcm(path) else {
        eprintln!("skipped {}: no ffmpeg", path.display());
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase());
    let pcm = promo_media::dsp::decode(bytes, ext.as_deref()).expect("decoded natively");
    assert_eq!(pcm.channels, channels, "{}", path.display());
    assert_eq!(pcm.rate, rate, "{}", path.display());
    let frames = |n: usize| n / channels;
    let (a, b) = (frames(pcm.samples.len()), frames(reference.len()));
    // Where the two line up best, within ±4,096 frames: 0 means the
    // encoder's delay was trimmed the way ffmpeg trims it.
    let probe = 48_000.min(a).min(b);
    let start = a.min(b) / 3;
    let offset = (-4096i64..=4096)
        .min_by(|x, y| {
            let err = |o: i64| -> f64 {
                (0..probe.min(a.min(b) - start - 4097))
                    .map(|i| {
                        let i = start + i;
                        let j = (i as i64 + o) as usize;
                        let d = pcm.samples[i * channels] - reference[j * channels];
                        f64::from(d * d)
                    })
                    .sum()
            };
            err(*x).total_cmp(&err(*y))
        })
        .unwrap();
    let n = a.min(b);
    let worst = (0..n * channels)
        .map(|i| (pcm.samples[i] - reference[i]).abs())
        .fold(0.0f32, f32::max);
    let peak = reference.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    let rms = |v: &mut dyn Iterator<Item = f32>| -> f64 {
        let (sum, count) = v.fold((0.0f64, 0usize), |(s, c), x| (s + f64::from(x * x), c + 1));
        (sum / count.max(1) as f64).sqrt()
    };
    let error = rms(&mut (0..n * channels).map(|i| pcm.samples[i] - reference[i]));
    let signal = rms(&mut reference.iter().copied());
    eprintln!(
        "{}: {a} vs ffmpeg {b} frames, offset {offset}, worst |Δ| {worst:.5} of peak {peak:.3}, \
         error {:.1} dB under the signal",
        path.display(),
        20.0 * (signal / error.max(1e-12)).log10()
    );
    assert_eq!(offset, 0, "{}: shifted against ffmpeg", path.display());
    assert!(
        a.abs_diff(b) as f64 <= rate * 0.03,
        "{}: {a} frames vs ffmpeg's {b}",
        path.display()
    );
    // Decoders round differently, most at a clipped peak: the difference
    // must be noise far under the music, and no sample far off.
    assert!(
        error <= signal * 0.001,
        "{}: error {error} of {signal}",
        path.display()
    );
    assert!(
        worst <= 0.05 * peak.max(0.01),
        "{}: worst |Δ| {worst}",
        path.display()
    );
}

#[test]
fn compressed_audio_decodes_as_ffmpeg_decodes_it() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = vec![root.join("fixtures/speech/elevenlabs-with-timestamps.mp3")];
    if let Ok(more) = std::env::var("PROMO_DECODE_FILES") {
        files.extend(more.split(':').filter(|f| !f.is_empty()).map(PathBuf::from));
    }
    for file in &files {
        compare(file);
    }
}
