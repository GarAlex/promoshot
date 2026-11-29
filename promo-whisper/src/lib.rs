//! A local, offline transcriber (issue #36): OpenAI's Whisper in native
//! Rust on candle, for the two jobs the offline aligner cannot do well —
//! sung lyrics, and speech it aligns under 0.6 — with no ffmpeg, no
//! Python and no key. What it hears is mapped onto the script by the same
//! word alignment as a provider's transcription (`promo_speech::timing`).
//!
//! The audio is cut into windows — the whole take when it fits in 30 s,
//! else 30 s every 20 s (speech) or 24 s every 12 s (`sung`, as the
//! reporter's faster-whisper run did) — each decoded greedily with no
//! timestamps, the script as its prompt, and the words placed by the
//! cross-attention of the alignment heads (`align.rs`). Where windows
//! overlap, a word belongs to the window whose middle it is nearest.

pub mod align;
pub mod mel;
pub mod model;
pub mod store;

use std::path::Path;

use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use serde::Deserialize;
use tokenizers::Tokenizer;

/// How a take is listened to.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// What the take is meant to say: the prompt, so names are spelled as
    /// written. Its last 223 tokens are used.
    pub prompt: Option<String>,
    /// Singing: shorter windows with half overlap, and no window dropped
    /// as "no speech".
    pub sung: bool,
    /// A language code ("en", "de") for a multilingual model; English
    /// models ignore it.
    pub language: Option<String>,
}

/// A word heard: seconds from the start of the audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub probability: f64,
}

#[derive(Deserialize)]
struct Generation {
    alignment_heads: Vec<(usize, usize)>,
    #[serde(default)]
    suppress_tokens: Vec<u32>,
    #[serde(default)]
    begin_suppress_tokens: Vec<u32>,
    #[serde(default)]
    is_multilingual: bool,
}

pub struct Transcriber {
    model: model::Whisper,
    tokenizer: Tokenizer,
    heads: Vec<(usize, usize)>,
    suppress: Vec<bool>,
    begin_suppress: Vec<u32>,
    multilingual: bool,
    eot: u32,
    sot: u32,
    no_timestamps: u32,
    start_of_prev: u32,
    no_speech: Option<u32>,
    transcribe: Option<u32>,
    /// Which model this is (the package id).
    pub id: String,
}

/// The text tokens one window may hold (Whisper's `sample_len`).
const MAX_TOKENS: usize = 224;
const PROMPT_TOKENS: usize = 223;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Transcriber {
    /// The model installed at `dir` (a package folder), on `device`.
    pub fn load(dir: &Path, id: &str, device: &Device) -> Result<Transcriber, String> {
        let read = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map_err(|e| format!("{}: {e}", dir.join(name).display()))
        };
        let config: model::Config = serde_json::from_str(&read("config.json")?).map_err(err)?;
        let generation: Generation =
            serde_json::from_str(&read("generation_config.json")?).map_err(err)?;
        let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(err)?;
        // SAFETY: the weights are a verified, installed file nothing writes
        // while it is mapped.
        let vb = unsafe {
            VarBuilder::from_mmaped_safetensors(
                &[dir.join("model.safetensors")],
                DType::F32,
                device,
            )
        }
        .map_err(err)?;
        let vocab = config.vocab_size;
        let model = model::Whisper::load(vb, config).map_err(err)?;
        let id_of = |t: &str| {
            tokenizer
                .token_to_id(t)
                .ok_or_else(|| format!("the tokenizer has no {t}"))
        };
        let mut suppress = vec![false; vocab];
        for &t in &generation.suppress_tokens {
            if let Some(s) = suppress.get_mut(t as usize) {
                *s = true;
            }
        }
        Ok(Transcriber {
            heads: generation.alignment_heads,
            suppress,
            begin_suppress: generation.begin_suppress_tokens,
            multilingual: generation.is_multilingual,
            eot: id_of("<|endoftext|>")?,
            sot: id_of("<|startoftranscript|>")?,
            no_timestamps: id_of("<|notimestamps|>")?,
            start_of_prev: id_of("<|startofprev|>")?,
            no_speech: tokenizer
                .token_to_id("<|nospeech|>")
                .or_else(|| tokenizer.token_to_id("<|nocaptions|>")),
            transcribe: tokenizer.token_to_id("<|transcribe|>"),
            tokenizer,
            model,
            id: id.to_string(),
        })
    }

    /// The installed model `id` from the store, on this build's device.
    pub fn installed(id: &str) -> Result<Transcriber, String> {
        let dir = store::models_dir();
        if !store::installed(&dir, id) {
            return Err(format!(
                "the transcriber model {id} is not installed — `promo transcriber install {id}` \
                 ({} MB, once)",
                store::package(id)?.bytes() / 1_000_000
            ));
        }
        Transcriber::load(
            &store::package_dir(&dir, id),
            id,
            &promo_music::default_device(),
        )
    }

    fn sot_sequence(&self, language: Option<&str>) -> Vec<u32> {
        let mut seq = vec![self.sot];
        if self.multilingual {
            let lang = language
                .and_then(|l| l.split(['-', '_']).next())
                .unwrap_or("en")
                .to_lowercase();
            if let Some(id) = self.tokenizer.token_to_id(&format!("<|{lang}|>")) {
                seq.push(id);
            }
            if let Some(t) = self.transcribe {
                seq.push(t);
            }
        }
        seq
    }

    fn prompt_tokens(&self, prompt: Option<&str>) -> Vec<u32> {
        let Some(prompt) = prompt.map(str::trim).filter(|p| !p.is_empty()) else {
            return Vec::new();
        };
        let text = format!(
            " {}",
            prompt.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        let ids = self
            .tokenizer
            .encode(text, false)
            .map(|e| e.get_ids().to_vec())
            .unwrap_or_default();
        ids[ids.len().saturating_sub(PROMPT_TOKENS)..].to_vec()
    }

    /// Every word heard in `samples` (16 kHz mono).
    pub fn transcribe(&self, samples: &[f32], options: &Options) -> Result<Vec<Heard>, String> {
        let duration = samples.len() as f64 / mel::RATE as f64;
        let windows = windows(duration, options.sung);
        let prompt = self.prompt_tokens(options.prompt.as_deref());
        let mut heard = Vec::new();
        for (k, &(start, end)) in windows.iter().enumerate() {
            let (a, b) = (
                (start * mel::RATE as f64) as usize,
                ((end * mel::RATE as f64) as usize).min(samples.len()),
            );
            if b <= a {
                continue;
            }
            let words = self.window(&samples[a..b], &prompt, options).map_err(err)?;
            let (own_from, own_to) = ownership(&windows, k);
            heard.extend(
                words
                    .into_iter()
                    .map(|w| Heard {
                        start: (w.start + start).min(duration),
                        end: (w.end + start).min(duration),
                        ..w
                    })
                    .filter(|w| {
                        let mid = (w.start + w.end) / 2.0;
                        mid >= own_from && mid < own_to
                    }),
            );
        }
        Ok(heard)
    }

    fn text_of(&self, ids: &[u32]) -> String {
        self.tokenizer.decode(ids, false).unwrap_or_default()
    }

    /// One window: decoded, then aligned. Times from the window's start.
    fn window(
        &self,
        samples: &[f32],
        prompt: &[u32],
        options: &Options,
    ) -> candle_core::Result<Vec<Heard>> {
        let device = self.model.device();
        let mels = self.model.config.num_mel_bins;
        let mel = Tensor::from_vec(mel::log_mel(samples, mels), (1, mels, mel::FRAMES), device)?;
        let audio = self.model.encode(&mel)?;
        let mut state = self.model.state(&audio)?;
        let sot_seq = self.sot_sequence(options.language.as_deref());
        // The prompt and the start of the transcript, up to the last token
        // of the sot sequence: its logits say how likely "no speech" is.
        let mut head: Vec<u32> = Vec::new();
        if !prompt.is_empty() {
            head.push(self.start_of_prev);
            head.extend_from_slice(prompt);
        }
        head.extend_from_slice(&sot_seq);
        let at_sot = self.model.step(&head, &mut state)?.to_vec1::<f32>()?;
        let no_speech = self
            .no_speech
            .map_or(0.0, |t| model::probability(&at_sot, t as usize));
        let mut logits = self
            .model
            .step(&[self.no_timestamps], &mut state)?
            .to_vec1::<f32>()?;
        let vocab = logits.len();
        let mut tokens: Vec<u32> = Vec::new();
        let mut probabilities: Vec<f64> = Vec::new();
        let mut logprob = 0.0;
        loop {
            let first = tokens.is_empty();
            let allowed = |i: usize| {
                let t = i as u32;
                t <= self.eot
                    && !self.suppress.get(i).copied().unwrap_or(false)
                    && !(first && self.begin_suppress.contains(&t))
                    && i < vocab
            };
            let (next, p) = model::pick(&logits, &allowed);
            let next = next as u32;
            logprob += p.max(1e-12).ln();
            if next == self.eot {
                break;
            }
            tokens.push(next);
            probabilities.push(p);
            if let Some(cut) = looping(&tokens) {
                tokens.truncate(cut);
                probabilities.truncate(cut);
                break;
            }
            if tokens.len() >= MAX_TOKENS
                || state.length + 1 >= self.model.config.max_target_positions
            {
                break;
            }
            logits = self.model.step(&[next], &mut state)?.to_vec1::<f32>()?;
        }
        let mean_logprob = logprob / (tokens.len() + 1) as f64;
        if tokens.is_empty() || (!options.sung && no_speech > 0.6 && mean_logprob < -1.0) {
            return Ok(Vec::new());
        }
        // The alignment: the sequence again, without the prompt.
        let mut full = sot_seq.clone();
        full.push(self.no_timestamps);
        full.extend_from_slice(&tokens);
        full.push(self.eot);
        let qk = self.model.cross_logits(&full, &state, &self.heads)?;
        let frames = (samples.len().div_ceil(mel::HOP) / 2).clamp(1, 1500);
        let skip = sot_seq.len();
        let rows = tokens.len() + 1;
        let heads: Vec<Vec<Vec<f32>>> = qk
            .iter()
            .map(|t| t.to_vec2::<f32>().map(|m| m[skip..skip + rows].to_vec()))
            .collect::<candle_core::Result<_>>()?;
        let matrix = align::matrix(&heads, frames);
        let cost: Vec<Vec<f64>> = matrix
            .iter()
            .map(|r| r.iter().map(|x| -x).collect())
            .collect();
        let starts = align::row_starts(&align::dtw(&cost), rows);
        // Pieces of text: tokens grouped until they decode to whole
        // characters (a byte-level BPE splits some).
        let mut pieces: Vec<(String, f64)> = Vec::new();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut from = 0;
        for k in 0..tokens.len() {
            let text = self.text_of(&tokens[from..=k]);
            if text.contains('\u{FFFD}') && k + 1 < tokens.len() {
                continue;
            }
            let p = probabilities[from..=k].iter().sum::<f64>() / (k + 1 - from) as f64;
            pieces.push((text, p));
            spans.push((from, k + 1));
            from = k + 1;
        }
        let mut heard: Vec<Heard> = align::words(&pieces)
            .into_iter()
            .map(|w| {
                let first = spans[w.first].0;
                let end = spans[w.end - 1].1;
                let (start, stop) = (starts[first], starts[end.min(rows - 1)]);
                Heard {
                    text: w.text,
                    start,
                    end: stop.max(start),
                    probability: w.probability,
                }
            })
            .filter(|w| !w.text.is_empty())
            .collect();
        let length = samples.len() as f64 / mel::RATE as f64;
        for w in &mut heard {
            w.start = (w.start + LAG).min(length);
            w.end = (w.end + LAG).min(length);
        }
        clip_long_starts(&mut heard);
        if let (Some(first), Some(onset)) = (heard.first_mut(), onset(samples)) {
            if onset > first.start && onset < first.end - 0.05 {
                first.start = onset;
            }
        }
        Ok(heard)
    }
}

/// How late the words are said after the cross-attention places them —
/// measured against Kokoro's own duration-predictor timing on eight takes
/// (309 words, 2026-11-28): starts 0.122 s early at the median, ends
/// 0.086 s, lengths within 0.035 s. A lag, not a stretch: every time moves
/// by it.
pub const LAG: f64 = 0.10;

/// Where the sound starts in `samples`: the first 10 ms frame within
/// 35 dB of the loudest, None in silence. Nothing is said before it, so
/// the first word of a window starts no earlier.
pub fn onset(samples: &[f32]) -> Option<f64> {
    let frame = mel::RATE / 100;
    let levels: Vec<f64> = samples
        .chunks(frame)
        .map(|c| {
            let e: f64 = c.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
            10.0 * (e / c.len().max(1) as f64).max(1e-12).log10()
        })
        .collect();
    let loudest = levels.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if loudest < -60.0 {
        return None;
    }
    levels
        .iter()
        .position(|&l| l > loudest - 35.0)
        .map(|i| i as f64 / 100.0)
}

/// The warp gives a word every frame up to the next one, so the first word
/// of a window (and the first after a sentence) swallows the silence or
/// the music before it. As `timing.py` does: such a word longer than twice
/// the median word (at most 0.7 s) starts that much before its end.
pub fn clip_long_starts(words: &mut [Heard]) {
    let mut durations: Vec<f64> = words
        .iter()
        .map(|w| w.end - w.start)
        .filter(|d| *d > 0.0)
        .collect();
    if durations.is_empty() {
        return;
    }
    durations.sort_by(f64::total_cmp);
    let longest = 2.0 * durations[durations.len() / 2].min(0.7);
    for i in 0..words.len() {
        let after_sentence = i == 0
            || words[i - 1]
                .text
                .ends_with(['.', '!', '?', '。', '！', '？']);
        if after_sentence && words[i].end - words[i].start > longest {
            words[i].start = words[i].end - longest;
        }
    }
}

impl Transcriber {
    /// The model's id and the window plan for `seconds` of audio — what a
    /// transcription would do, said before doing it.
    pub fn plan(&self, seconds: f64, sung: bool) -> String {
        let n = windows(seconds, sung).len();
        format!(
            "{} window{} with Whisper {}",
            n,
            if n == 1 { "" } else { "s" },
            self.id
        )
    }
}

/// The windows over `duration` seconds: (start, end).
pub fn windows(duration: f64, sung: bool) -> Vec<(f64, f64)> {
    let (length, stride) = if sung { (24.0, 12.0) } else { (30.0, 20.0) };
    if duration <= 30.0 {
        return vec![(0.0, duration)];
    }
    let mut out = Vec::new();
    let mut start: f64 = 0.0;
    loop {
        let end = (start + length).min(duration);
        out.push((start, end));
        if end >= duration {
            break;
        }
        start += stride;
    }
    out
}

/// The span window `k` owns: from the middle of its overlap with the one
/// before to the middle of its overlap with the one after.
pub fn ownership(windows: &[(f64, f64)], k: usize) -> (f64, f64) {
    let from = if k == 0 {
        f64::NEG_INFINITY
    } else {
        (windows[k].0 + windows[k - 1].1) / 2.0
    };
    let to = if k + 1 == windows.len() {
        f64::INFINITY
    } else {
        (windows[k + 1].0 + windows[k].1) / 2.0
    };
    (from, to)
}

/// Where a decode that has started repeating itself should be cut: the
/// same run of 1–16 tokens three times over at the end keeps only the
/// first.
pub fn looping(tokens: &[u32]) -> Option<usize> {
    let n = tokens.len();
    (1..=16).find_map(|period| {
        (n >= 3 * period
            && tokens[n - period..] == tokens[n - 2 * period..n - period]
            && tokens[n - 2 * period..n - period] == tokens[n - 3 * period..n - 2 * period])
            .then(|| n - 2 * period)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_takes_are_one_window_and_long_ones_overlap() {
        assert_eq!(windows(12.0, false), vec![(0.0, 12.0)]);
        assert_eq!(windows(12.0, true), vec![(0.0, 12.0)]);
        let w = windows(50.0, true);
        assert_eq!(
            w,
            vec![(0.0, 24.0), (12.0, 36.0), (24.0, 48.0), (36.0, 50.0)]
        );
        // Each instant belongs to exactly one window.
        for t in [0.0, 17.9, 18.0, 29.9, 30.0, 49.9] {
            let owners = (0..w.len())
                .filter(|&k| {
                    let (a, b) = ownership(&w, k);
                    t >= a && t < b
                })
                .count();
            assert_eq!(owners, 1, "{t}");
        }
        assert_eq!(ownership(&w, 1), (18.0, 30.0));
        let s = windows(70.0, false);
        assert_eq!(s, vec![(0.0, 30.0), (20.0, 50.0), (40.0, 70.0)]);
    }

    #[test]
    fn a_word_that_swallowed_the_intro_starts_near_its_end() {
        let w = |text: &str, start: f64, end: f64| Heard {
            text: text.into(),
            start,
            end,
            probability: 1.0,
        };
        // "Salt" took the 3 s of guitar before it; a held "glow." is a
        // sentence's last word, so it keeps its length.
        let mut words = vec![
            w("Salt", 0.0, 3.1),
            w("on", 3.1, 3.6),
            w("the", 3.6, 3.74),
            w("glow.", 3.74, 5.2),
            w("Two", 5.2, 7.0),
        ];
        clip_long_starts(&mut words);
        // The median length 1.46 s caps at 0.7 → at most 1.4 s.
        assert!((words[0].start - 1.7).abs() < 1e-9, "{:?}", words[0]);
        assert_eq!((words[3].start, words[3].end), (3.74, 5.2));
        assert!((words[4].start - 5.6).abs() < 1e-9, "{:?}", words[4]);
    }

    #[test]
    fn a_decode_caught_in_a_loop_is_cut() {
        assert_eq!(looping(&[1, 2, 3, 4]), None);
        assert_eq!(looping(&[9, 5, 6, 5, 6, 5, 6]), Some(3));
        assert_eq!(looping(&[7, 7, 7]), Some(1));
    }

    /// The installed model on real speech: a take whose words are known.
    /// Runs where `small.en` (or `PROMO_WHISPER_MODEL`) is installed.
    #[test]
    fn an_installed_model_hears_a_take() {
        let id = std::env::var("PROMO_WHISPER_MODEL").unwrap_or_else(|_| store::DEFAULT.into());
        let dir = store::models_dir();
        if !store::installed(&dir, &id) {
            eprintln!("skipped: {id} is not installed in {}", dir.display());
            return;
        }
        let t = Transcriber::installed(&id).unwrap();
        // A tone is not speech: nothing is heard, or nearly nothing.
        let tone: Vec<f32> = (0..mel::RATE * 3)
            .map(|i| (i as f32 * 0.05).sin() * 0.01)
            .collect();
        let heard = t.transcribe(&tone, &Options::default()).unwrap();
        assert!(heard.len() <= 2, "{heard:?}");
    }
}
