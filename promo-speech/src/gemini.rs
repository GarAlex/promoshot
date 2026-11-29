//! Gemini voices through the Gemini API (`generateContent`) on the
//! person's Google key — the same key and the same endpoint family as
//! Lyria songs, no Cloud TTS setup.
//!
//! A DIALOGUE is the unit Gemini is good at: a run of lines in up to two
//! voices asked in ONE request, so each answer sounds like an answer
//! (`multiSpeakerVoiceConfig`; Gemini takes at most two speakers). The
//! walk in `lib.rs` packs a dialogue's lines into such runs; this module
//! writes the request, reads the PCM it answers, and cuts the take back
//! into one take per line at the pauses between turns ([`split`]) — the
//! script says how many lines and roughly how long each is, the silences
//! say where.

use serde_json::{json, Value};

use crate::{base64_decode, post_bytes};

/// The provider name a project writes.
pub const PROVIDER: &str = "gemini";

/// The model a line is spoken by unless its `speech.model` names another.
pub const MODEL: &str = "gemini-2.5-flash-preview-tts";

/// The voice a Gemini line gets when it names none.
pub const DEFAULT_VOICE: &str = "Kore";

/// How many speakers one request may carry (Gemini's limit).
pub const MAX_SPEAKERS: usize = 2;

/// How many characters one request carries at most: a few minutes of
/// speech, well inside what one answer holds.
pub const MAX_CHARACTERS: usize = 3000;

/// The prebuilt voices and the one word Google describes each by.
pub const VOICES: [(&str, &str); 30] = [
    ("Zephyr", "Bright"),
    ("Puck", "Upbeat"),
    ("Charon", "Informative"),
    ("Kore", "Firm"),
    ("Fenrir", "Excitable"),
    ("Leda", "Youthful"),
    ("Orus", "Firm"),
    ("Aoede", "Breezy"),
    ("Callirrhoe", "Easy-going"),
    ("Autonoe", "Bright"),
    ("Enceladus", "Breathy"),
    ("Iapetus", "Clear"),
    ("Umbriel", "Easy-going"),
    ("Algieba", "Smooth"),
    ("Despina", "Smooth"),
    ("Erinome", "Clear"),
    ("Algenib", "Gravelly"),
    ("Rasalgethi", "Informative"),
    ("Laomedeia", "Upbeat"),
    ("Achernar", "Soft"),
    ("Alnilam", "Firm"),
    ("Schedar", "Even"),
    ("Gacrux", "Mature"),
    ("Pulcherrima", "Forward"),
    ("Achird", "Friendly"),
    ("Zubenelgenubi", "Casual"),
    ("Vindemiatrix", "Gentle"),
    ("Sadachbia", "Lively"),
    ("Sadaltager", "Knowledgeable"),
    ("Sulafat", "Warm"),
];

/// The roster: fixed, compiled in — answered without a key.
pub fn roster() -> Vec<crate::Voice> {
    VOICES
        .iter()
        .map(|(id, word)| crate::Voice {
            id: id.to_string(),
            name: id.to_string(),
            language: None,
            detail: Some(format!(
                "{word} — any language; up to two in one dialogue request"
            )),
            attributes: Default::default(),
        })
        .collect()
}

/// One line of a request: who says it (the label the transcript uses),
/// in which prebuilt voice, and the words as they go on the wire.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub speaker: String,
    pub voice: String,
    pub text: String,
}

/// One request: the lines in order, the direction for all of them, the
/// model.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub model: String,
    pub style: Option<String>,
    pub lines: Vec<Line>,
}

impl Request {
    /// The distinct speakers in order of first line, with their voices.
    pub fn speakers(&self) -> Vec<(&str, &str)> {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for line in &self.lines {
            if !seen.iter().any(|(s, _)| *s == line.speaker) {
                seen.push((&line.speaker, &line.voice));
            }
        }
        seen
    }

    /// What the model is told: with two speakers, the conversation as a
    /// labelled transcript under one line of direction; with one, the
    /// lines as paragraphs, the direction (if any) before them.
    pub fn prompt(&self) -> String {
        let speakers = self.speakers();
        let style = self
            .style
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if speakers.len() >= 2 {
            let mut prompt = format!(
                "TTS the following conversation between {} and {}, with a short pause between turns",
                speakers[0].0, speakers[1].0
            );
            if let Some(style) = style {
                prompt.push_str(&format!(". Style: {style}"));
            }
            prompt.push_str(":\n");
            for line in &self.lines {
                prompt.push_str(&format!("{}: {}\n", line.speaker, one_line(&line.text)));
            }
            prompt.trim_end().to_string()
        } else {
            let body = self
                .lines
                .iter()
                .map(|l| one_line(&l.text))
                .collect::<Vec<_>>()
                .join("\n\n");
            match style {
                Some(style) => format!("Say in this style ({style}):\n{body}"),
                None => body,
            }
        }
    }

    /// The `generateContent` body: audio only back, one voice or two.
    pub fn body(&self) -> Value {
        let speakers = self.speakers();
        let voice = |name: &str| json!({ "prebuiltVoiceConfig": { "voiceName": name } });
        let speech = if speakers.len() >= 2 {
            json!({ "multiSpeakerVoiceConfig": { "speakerVoiceConfigs":
                speakers.iter().map(|(speaker, name)| json!({
                    "speaker": speaker, "voiceConfig": voice(name),
                })).collect::<Vec<_>>() } })
        } else {
            json!({ "voiceConfig": voice(speakers.first().map_or(DEFAULT_VOICE, |s| s.1)) })
        };
        json!({
            "contents": [{ "parts": [{ "text": self.prompt() }] }],
            "generationConfig": { "responseModalities": ["AUDIO"], "speechConfig": speech },
        })
    }
}

/// A line's words on one line: a newline inside a turn would read as a
/// new speaker label to the model.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A speaker label the transcript can carry: no colon, no newline.
pub fn label(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c == ':' || c.is_control() { ' ' } else { c })
        .collect();
    one_line(&cleaned)
}

/// Mono 16-bit PCM and its rate: what Gemini answers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pcm {
    pub samples: Vec<i16>,
    pub rate: u32,
}

impl Pcm {
    pub fn seconds(&self) -> f64 {
        if self.rate == 0 {
            0.0
        } else {
            self.samples.len() as f64 / self.rate as f64
        }
    }
}

/// The audio in an answer: base64 little-endian PCM whose rate the
/// mimeType says (`audio/L16;codec=pcm;rate=24000`), 24 kHz when it does
/// not. A refused prompt names its reason.
pub fn parse(answer: &Value) -> Result<Pcm, String> {
    if let Some(reason) = answer
        .pointer("/promptFeedback/blockReason")
        .and_then(Value::as_str)
    {
        return Err(format!("Gemini refused the request ({reason})"));
    }
    let parts = answer
        .pointer("/candidates/0/content/parts")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    for part in parts {
        let Some(inline) = part.get("inlineData").or_else(|| part.get("inline_data")) else {
            continue;
        };
        let Some(data) = inline.get("data").and_then(Value::as_str) else {
            continue;
        };
        let mime = inline
            .get("mimeType")
            .or_else(|| inline.get("mime_type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let rate = mime
            .split(';')
            .find_map(|p| p.trim().strip_prefix("rate="))
            .and_then(|r| r.parse().ok())
            .unwrap_or(24_000);
        let bytes = base64_decode(data)?;
        let samples = bytes
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        return Ok(Pcm { samples, rate });
    }
    let finish = answer
        .pointer("/candidates/0/finishReason")
        .and_then(Value::as_str)
        .map(|r| format!(" (finish reason {r})"))
        .unwrap_or_default();
    Err(format!("Gemini answered without audio{finish}"))
}

/// A refusal of the key, said in what to change (Lyria's, without the
/// song's billing note).
fn explain(error: &str) -> String {
    let hint = if error.contains("SERVICE_DISABLED") || error.contains("has not been used") {
        Some("enable the Generative Language API in this key's Google Cloud project")
    } else if error.contains("API_KEY_SERVICE_BLOCKED") || error.contains("are blocked") {
        Some("this key is restricted to other APIs; allow the Generative Language API on it")
    } else if error.contains("API_KEY_INVALID") {
        Some("Google does not accept this key")
    } else if error.contains("answered 429") {
        Some("over quota (the free tier allows few requests a day)")
    } else if error.contains("answered 404") {
        Some("this key's project does not offer that TTS model; name another in speech.model")
    } else {
        None
    };
    match hint {
        Some(hint) => format!("{hint}: {error}"),
        None => error.to_string(),
    }
}

/// One request on `key`.
pub fn speak(request: &Request, key: &str) -> Result<Pcm, String> {
    let bytes = post_bytes(
        &crate::song::endpoint(&request.model),
        &[("x-goog-api-key", key)],
        &request.body(),
    )
    .map_err(|e| explain(&e))?;
    let answer: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    parse(&answer)
}

/// The PCM as a WAV file.
pub fn wav(pcm: &Pcm) -> Vec<u8> {
    let data = (pcm.samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&pcm.rate.to_le_bytes());
    out.extend_from_slice(&(pcm.rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in &pcm.samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Where one line was cut from the take, in seconds, and whether the cut
/// before it was clear: a long pause near where the script put it. An
/// unsure cut is reported, never hidden.
#[derive(Debug, Clone, PartialEq)]
pub struct Cut {
    pub start: f64,
    pub end: f64,
    pub sure: bool,
}

/// Analysis frame: 10 ms.
const FRAME: f64 = 0.01;
/// The shortest pause a turn may end on.
const MIN_GAP: f64 = 0.08;
/// Silence kept around each line.
const PAD: f64 = 0.12;
/// A turn pause at least this long is unambiguous.
const SURE_GAP: f64 = 0.18;

/// Cuts a take of `weights.len()` lines into one span per line. `weights`
/// is each line's expected share (its estimated length): the cut between
/// two lines goes in the pause that is long and near where the shares put
/// it, chosen for all lines at once so a long line cannot shift the rest.
/// Each span keeps [`PAD`] of its pause on either side.
pub fn split(pcm: &Pcm, weights: &[f64]) -> Result<Vec<Cut>, String> {
    let n = weights.len();
    if n == 0 {
        return Ok(Vec::new());
    }
    let hop = ((pcm.rate as f64 * FRAME) as usize).max(1);
    let frames: Vec<f64> = pcm
        .samples
        .chunks(hop)
        .map(|chunk| {
            let energy: f64 = chunk
                .iter()
                .map(|&s| (s as f64 / 32768.0).powi(2))
                .sum::<f64>()
                / chunk.len() as f64;
            10.0 * (energy + 1e-12).log10()
        })
        .collect();
    if frames.is_empty() {
        return Err("the take is empty".into());
    }
    let mut sorted = frames.clone();
    sorted.sort_by(f64::total_cmp);
    let loud = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
    let threshold = (loud - 30.0).max(-70.0);
    let silent: Vec<bool> = frames.iter().map(|&f| f < threshold).collect();
    let Some(first) = silent.iter().position(|s| !s) else {
        return Err("the take is silent".into());
    };
    let last = silent.iter().rposition(|s| !s).unwrap_or(first);
    let t = |frame: usize| frame as f64 * FRAME;
    let (s0, s1) = (t(first), t(last + 1));
    if n == 1 {
        return Ok(vec![Cut {
            start: (s0 - PAD).max(0.0),
            end: (s1 + PAD).min(pcm.seconds()),
            sure: true,
        }]);
    }
    // Pauses strictly inside the speech: (start, end) seconds.
    let mut gaps: Vec<(f64, f64)> = Vec::new();
    let mut i = first;
    while i <= last {
        if silent[i] {
            let begin = i;
            while i <= last && silent[i] {
                i += 1;
            }
            if t(i) - t(begin) >= MIN_GAP {
                gaps.push((t(begin), t(i)));
            }
        } else {
            i += 1;
        }
    }
    if gaps.len() < n - 1 {
        return Err(format!(
            "the take has {} pause(s) for {n} lines — the lines run together",
            gaps.len()
        ));
    }
    let total: f64 = weights.iter().map(|w| w.max(1e-6)).sum();
    let span = s1 - s0;
    let mut expected = Vec::with_capacity(n - 1);
    let mut acc = 0.0;
    for w in &weights[..n - 1] {
        acc += w.max(1e-6);
        expected.push(s0 + span * acc / total);
    }
    let sigma = (0.5 * span / n as f64).max(0.25);
    let score = |k: usize, g: usize| {
        let (a, b) = gaps[g];
        let mid = (a + b) / 2.0;
        ((b - a) / MIN_GAP).ln() - ((mid - expected[k]) / sigma).powi(2)
    };
    // best[k][g]: the best score with cut k in gap g; from[k][g] the gap of cut k−1.
    let cuts = n - 1;
    let gcount = gaps.len();
    let mut best = vec![vec![f64::NEG_INFINITY; gcount]; cuts];
    let mut from = vec![vec![usize::MAX; gcount]; cuts];
    for (g, cell) in best[0].iter_mut().enumerate() {
        *cell = score(0, g);
    }
    for k in 1..cuts {
        let mut running = f64::NEG_INFINITY;
        let mut arg = usize::MAX;
        for g in 0..gcount {
            if g >= 1 && best[k - 1][g - 1] > running {
                running = best[k - 1][g - 1];
                arg = g - 1;
            }
            if arg != usize::MAX {
                best[k][g] = running + score(k, g);
                from[k][g] = arg;
            }
        }
    }
    let mut chosen = vec![0usize; cuts];
    let mut g = (0..gcount)
        .max_by(|a, b| best[cuts - 1][*a].total_cmp(&best[cuts - 1][*b]))
        .unwrap_or(0);
    for k in (0..cuts).rev() {
        chosen[k] = g;
        if k > 0 {
            g = from[k][g];
        }
    }
    let sure: Vec<bool> = (0..cuts)
        .map(|k| {
            let (a, b) = gaps[chosen[k]];
            let near = ((a + b) / 2.0 - expected[k]).abs() <= sigma;
            // A longer pause the cut passed over, in its own neighbourhood.
            let rival = gaps.iter().enumerate().any(|(h, &(c, d))| {
                h != chosen[k]
                    && !chosen.contains(&h)
                    && d - c > b - a
                    && ((c + d) / 2.0 - expected[k]).abs() <= sigma
            });
            b - a >= SURE_GAP && near && !rival
        })
        .collect();
    let mut out = Vec::with_capacity(n);
    for line in 0..n {
        let start = if line == 0 {
            (s0 - PAD).max(0.0)
        } else {
            let (a, b) = gaps[chosen[line - 1]];
            (b - PAD).max((a + b) / 2.0)
        };
        let end = if line == n - 1 {
            (s1 + PAD).min(pcm.seconds())
        } else {
            let (a, b) = gaps[chosen[line]];
            (a + PAD).min((a + b) / 2.0)
        };
        out.push(Cut {
            start,
            end,
            sure: line == 0 || sure[line - 1],
        });
    }
    Ok(out)
}

/// The samples of one cut, with 3 ms fades so a cut never clicks.
pub fn excerpt(pcm: &Pcm, cut: &Cut) -> Pcm {
    let at = |s: f64| ((s * pcm.rate as f64).round() as usize).min(pcm.samples.len());
    let (a, b) = (at(cut.start), at(cut.end).max(at(cut.start)));
    let mut samples = pcm.samples[a..b].to_vec();
    let fade = ((pcm.rate as f64 * 0.003) as usize).min(samples.len() / 2);
    for i in 0..fade {
        let g = i as f64 / fade as f64;
        samples[i] = (samples[i] as f64 * g) as i16;
        let j = samples.len() - 1 - i;
        samples[j] = (samples[j] as f64 * g) as i16;
    }
    Pcm {
        samples,
        rate: pcm.rate,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn line(speaker: &str, voice: &str, text: &str) -> Line {
        Line {
            speaker: speaker.into(),
            voice: voice.into(),
            text: text.into(),
        }
    }

    #[test]
    fn two_speakers_are_one_labelled_transcript_with_both_voices() {
        let request = Request {
            model: MODEL.into(),
            style: Some("warm, brisk".into()),
            lines: vec![
                line("Milo", "Puck", "So what's a\nblack hole?"),
                line("Dot", "Kore", "Gravity so strong even light can't leave."),
                line("Milo", "Puck", "Whoa."),
            ],
        };
        let body = request.body();
        let prompt = body
            .pointer("/contents/0/parts/0/text")
            .unwrap()
            .as_str()
            .unwrap();
        assert!(prompt.starts_with("TTS the following conversation between Milo and Dot"));
        assert!(prompt.contains("Style: warm, brisk:\n"));
        assert!(
            prompt.contains("\nMilo: So what's a black hole?\nDot: Gravity"),
            "{prompt}"
        );
        assert!(prompt.ends_with("Milo: Whoa."));
        let configs = body
            .pointer("/generationConfig/speechConfig/multiSpeakerVoiceConfig/speakerVoiceConfigs")
            .unwrap();
        assert_eq!(
            configs,
            &json!([
                { "speaker": "Milo", "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": "Puck" } } },
                { "speaker": "Dot", "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": "Kore" } } },
            ])
        );
        assert_eq!(
            body["generationConfig"]["responseModalities"],
            json!(["AUDIO"])
        );
    }

    #[test]
    fn one_speaker_is_plain_paragraphs_in_one_voice() {
        let request = Request {
            model: MODEL.into(),
            style: None,
            lines: vec![
                line("Narrator", "Charon", "One."),
                line("Narrator", "Charon", "Two."),
            ],
        };
        let body = request.body();
        assert_eq!(
            body.pointer("/contents/0/parts/0/text").unwrap(),
            "One.\n\nTwo."
        );
        assert_eq!(
            body.pointer(
                "/generationConfig/speechConfig/voiceConfig/prebuiltVoiceConfig/voiceName"
            )
            .unwrap(),
            "Charon"
        );
        assert_eq!(label("Dr: Who\n"), "Dr Who");
    }

    #[test]
    fn the_answer_is_pcm_at_the_rate_its_mime_type_says() {
        // [1, -2] as little-endian bytes, base64.
        let answer = json!({ "candidates": [{ "content": { "parts": [
            { "inlineData": { "mimeType": "audio/L16;codec=pcm;rate=24000", "data": "AQD+/w==" } }
        ] } }] });
        let pcm = parse(&answer).unwrap();
        assert_eq!(
            pcm,
            Pcm {
                samples: vec![1, -2],
                rate: 24_000
            }
        );
        let refused = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
        assert!(parse(&refused).unwrap_err().contains("SAFETY"));
        let wav = wav(&pcm);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(wav.len(), 48);
    }

    /// A take as the model would say it: each line a few words of tone,
    /// short pauses between words, `turn` between lines.
    pub(crate) fn spoken(lines: &[usize], turn: f64) -> (Pcm, Vec<(f64, f64)>) {
        let rate = 24_000u32;
        let mut samples: Vec<i16> = vec![0; (0.3 * rate as f64) as usize];
        let mut spans = Vec::new();
        for (index, words) in lines.iter().enumerate() {
            let start = samples.len() as f64 / rate as f64;
            for w in 0..*words {
                let n = (0.28 * rate as f64) as usize;
                samples.extend((0..n).map(|i| {
                    let x = i as f64 / rate as f64;
                    (8000.0 * (2.0 * std::f64::consts::PI * 220.0 * x).sin()) as i16
                }));
                if w + 1 < *words {
                    // Between sentences now and then: a longer, still short, pause.
                    let pause = if w % 4 == 3 { 0.14 } else { 0.05 };
                    samples.extend(std::iter::repeat_n(0, (pause * rate as f64) as usize));
                }
            }
            spans.push((start, samples.len() as f64 / rate as f64));
            let tail = if index + 1 < lines.len() { turn } else { 0.4 };
            samples.extend(std::iter::repeat_n(0, (tail * rate as f64) as usize));
        }
        (Pcm { samples, rate }, spans)
    }

    #[test]
    fn a_take_is_cut_at_the_turns_not_inside_a_line() {
        let words = [6, 2, 9, 3, 5];
        let (pcm, spans) = spoken(&words, 0.45);
        // The script's own estimate is rough: every line weighted alike
        // would still put the cuts in the right pauses.
        let cuts = split(&pcm, &[1.0; 5]).unwrap();
        assert_eq!(cuts.len(), 5);
        for (cut, (a, b)) in cuts.iter().zip(&spans) {
            assert!(
                cut.start <= *a && cut.start >= a - PAD - 0.011,
                "{cut:?} vs {a}"
            );
            assert!(
                cut.end >= *b && cut.end <= b + PAD + 0.011,
                "{cut:?} vs {b}"
            );
        }
        // Weighted by length it is sure of every cut.
        let weighted: Vec<f64> = words.iter().map(|&w| w as f64).collect();
        assert!(split(&pcm, &weighted).unwrap().iter().all(|c| c.sure));
        let line = excerpt(&pcm, &cuts[1]);
        assert!((line.seconds() - (spans[1].1 - spans[1].0 + 2.0 * PAD)).abs() < 0.02);
    }

    #[test]
    fn lines_that_run_together_are_refused_or_called_unsure() {
        // Turns no longer than the pauses inside a line: cut, but unsure.
        let (pcm, _) = spoken(&[5, 5, 5], 0.1);
        let cuts = split(&pcm, &[1.0, 1.0, 1.0]).unwrap();
        assert!(cuts.iter().skip(1).any(|c| !c.sure), "{cuts:?}");
        let (pcm, _) = spoken(&[1, 1], 0.03);
        assert!(split(&pcm, &[1.0, 1.0])
            .unwrap_err()
            .contains("run together"));
    }
}
