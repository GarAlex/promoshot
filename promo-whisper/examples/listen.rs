//! `cargo run --release -p promo-whisper --example listen -- <audio> [--sung] [--prompt <text>]`
//! — what the installed model hears in a file, word by word.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = std::path::PathBuf::from(&args[0]);
    let sung = args.iter().any(|a| a == "--sung");
    let prompt = args
        .iter()
        .position(|a| a == "--prompt")
        .and_then(|i| args.get(i + 1).cloned());
    let pcm = promo_media::dsp::read_pcm(&path).unwrap();
    let mono: Vec<f32> = pcm
        .samples
        .chunks_exact(pcm.channels)
        .map(promo_media::dsp::mix)
        .collect();
    let x = promo_media::dsp::resample(&mono, pcm.rate, 16_000.0);
    let x: Vec<f32> = x.iter().map(|&v| v as f32).collect();
    let started = std::time::Instant::now();
    let t = promo_whisper::Transcriber::installed(
        &std::env::var("PROMO_WHISPER_MODEL").unwrap_or_else(|_| "small.en".into()),
    )
    .unwrap();
    let loaded = started.elapsed();
    let heard = t
        .transcribe(
            &x,
            &promo_whisper::Options {
                prompt,
                sung,
                language: None,
            },
        )
        .unwrap();
    eprintln!(
        "loaded in {:.1}s, {} words in {:.1}s for {:.1}s of audio",
        loaded.as_secs_f64(),
        heard.len(),
        (started.elapsed() - loaded).as_secs_f64(),
        x.len() as f64 / 16_000.0
    );
    for w in heard {
        println!(
            "{:8.3} {:8.3} {:.2} {}",
            w.start, w.end, w.probability, w.text
        );
    }
}
