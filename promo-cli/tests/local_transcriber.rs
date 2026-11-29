//! The local transcriber against a voice's own word times (issue #36):
//! lines synthesized by an installed Kokoro voice — whose duration
//! predictor says when each word is — heard by the installed Whisper and
//! mapped onto the script. Not the takes its lag was measured on: these
//! sentences are the aligner's AC3 corpus. And tones are not speech. Runs
//! where a transcriber model and the voice are installed.

use std::path::Path;

const CORPUS: [&str; 10] = [
    "Draw a triangle, and watch the angles add up.",
    "Every proof starts with something you already know.",
    "Open the project, pick a voice, and press play.",
    "Your slides follow the music. Your captions follow the voice.",
    "The new dashboard shows what matters, and nothing else.",
    "Save forty dollars today, then cancel any time.",
    "It reads the script, measures the take, and cuts on the words.",
    "Ask a question. The answer arrives in plain words.",
    "Start with a template. Change the words. Render.",
    "Try it free for thirty days.",
];
const VOICE: &str = "kokoro-en-q8/af_heart";

fn installed() -> bool {
    let there = promo_cli::listen::model_for(None).is_some();
    if !there {
        eprintln!("skipped: no transcriber model installed");
    }
    there
}

#[test]
fn heard_words_start_where_the_voice_says_them() {
    if !installed() {
        return;
    }
    let voices = promo_speech::local::voices_dir();
    if !promo_speech::local::catalog::installed(&voices).contains(&"kokoro-en-q8") {
        eprintln!(
            "skipped: kokoro-en-q8 is not installed in {}",
            voices.display()
        );
        return;
    }
    let dir = std::env::temp_dir().join(format!("promo-hear-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut offsets = Vec::new();
    for (n, line) in CORPUS.iter().enumerate() {
        let take = promo_speech::synthesize_local_timed(VOICE, line, None).unwrap();
        let file = dir.join(format!("line-{n}.wav"));
        std::fs::write(&file, &take.audio).unwrap();
        let pcm = promo_media::dsp::read_pcm(&file).unwrap();
        let seconds = pcm.samples.len() as f64 / pcm.channels as f64 / pcm.rate;
        let truth = promo_speech::timing::record(line, &take.spoken.expect("timed"), seconds);
        let heard =
            promo_cli::listen::timing(&file, line, &promo_cli::listen::Ask::default()).unwrap();
        assert_eq!(heard.source.as_text(), "transcribed:local");
        assert!(heard.confidence >= 0.6, "{line}: {}", heard.confidence);
        for (h, t) in heard.words.iter().zip(&truth.words) {
            assert!(!h.interpolated, "{line}: \"{}\" was not heard", h.text);
            offsets.push(h.start - t.start);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let mut abs: Vec<f64> = offsets.iter().map(|o| o.abs()).collect();
    abs.sort_by(f64::total_cmp);
    offsets.sort_by(f64::total_cmp);
    let (median, p90) = (abs[abs.len() / 2], abs[abs.len() * 9 / 10]);
    let signed = offsets[offsets.len() / 2];
    eprintln!(
        "{} words: start median {median:.3} s, p90 {p90:.3} s, signed median {signed:+.3} s",
        abs.len()
    );
    // The aligner's AC3 bar for a voice's own timing: 60 ms median.
    assert!(median <= 0.06, "median {median}");
    assert!(p90 <= 0.15, "p90 {p90}");
    assert!(signed.abs() <= 0.04, "a lag of {signed}");
}

#[test]
fn tones_are_not_heard_as_words() {
    if !installed() {
        return;
    }
    // The ElevenLabs fixture is a 180 Hz tone per word, not a voice.
    let tones = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures/speech/elevenlabs-with-timestamps.mp3");
    let (words, seconds, _) = promo_cli::listen::hear(
        &tones,
        "Meet Euclid. Geometry, proved step by step.",
        &promo_cli::listen::Ask::default(),
    )
    .unwrap();
    assert!((seconds - 3.7).abs() < 0.05, "{seconds}");
    assert!(words.is_empty(), "heard {words:?}");
}
