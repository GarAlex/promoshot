//! `excerpt_wav`: a stretch of a take written as a take of its own (the
//! story's hook from the song's file) — the right samples, the file's own
//! rate and channels.

use promo_media::dsp::{excerpt_wav, read_pcm};

#[test]
fn an_excerpt_is_the_stretch_sample_for_sample() {
    let dir = std::env::temp_dir().join(format!("promo-excerpt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A stereo ramp, 8 kHz, 2 s: each frame's left sample says its index.
    let rate = 8_000u32;
    let frames = 16_000u32;
    let mut wav = Vec::new();
    let data = frames * 4;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    for i in 0..frames {
        wav.extend_from_slice(&((i as i32 - 8_000) as i16).to_le_bytes());
        wav.extend_from_slice(&0i16.to_le_bytes());
    }
    let source = dir.join("song.wav");
    std::fs::write(&source, wav).unwrap();

    let out = dir.join("hook.wav");
    excerpt_wav(&source, 0.5, Some(1.25), &out).unwrap();
    let pcm = read_pcm(&out).unwrap();
    assert_eq!((pcm.channels, pcm.rate), (2, 8_000.0));
    assert_eq!(pcm.samples.len() / 2, 6_000, "0.75 s of frames");
    let first = (pcm.samples[0] * 32_768.0).round() as i32;
    assert_eq!(first, 4_000 - 8_000, "starts on frame 4000");

    let tail = dir.join("tail.wav");
    excerpt_wav(&source, 1.5, None, &tail).unwrap();
    assert_eq!(read_pcm(&tail).unwrap().samples.len() / 2, 4_000);
    assert!(excerpt_wav(&source, 3.0, None, &dir.join("none.wav")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
