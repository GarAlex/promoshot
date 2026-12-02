//! The local transcriber in the CLI (issue #36): Whisper, installed with
//! `promo transcriber install`, hearing a take the aligner is unsure of —
//! a song, a voice it cannot follow — and its words mapped onto the
//! script as a provider's transcription is (`transcribed:local`). Offline,
//! free, and asked once per take: the record is stored.

use std::path::Path;

use promo_model::speech::TakeTiming;
#[cfg(feature = "transcriber")]
use promo_model::speech::{SpokenWord, TimingSource};

/// How a take is heard.
#[derive(Debug, Clone, Default)]
pub struct Ask {
    /// Singing (or imported audio of any kind): no prompt, overlapping
    /// windows, no window dropped as silence.
    pub sung: bool,
    /// The language the take speaks.
    pub language: Option<String>,
    /// A model by id; else the best installed for the language.
    pub model: Option<String>,
}

/// The model a take in `language` is heard with: `small.en`, then
/// `base.en`, for English (or an unknown language); `small` for anything.
#[cfg(feature = "transcriber")]
pub fn model_for(language: Option<&str>) -> Option<&'static str> {
    let english = language.is_none_or(|l| l.to_lowercase().starts_with("en"));
    let dir = promo_whisper::store::models_dir();
    let order: &[&'static str] = if english {
        &["small.en", "base.en", "small"]
    } else {
        &["small"]
    };
    order
        .iter()
        .copied()
        .find(|id| promo_whisper::store::installed(&dir, id))
}

#[cfg(not(feature = "transcriber"))]
pub fn model_for(_: Option<&str>) -> Option<&'static str> {
    None
}

/// What to say when no model is there: the install line.
pub fn install_hint(language: Option<&str>) -> String {
    let english = language.is_none_or(|l| l.to_lowercase().starts_with("en"));
    let id = if english { "small.en" } else { "small" };
    format!("`promo transcriber install {id}` (969 MB, once) — offline and free")
}

/// The take's audio as Whisper hears it: 16 kHz mono.
pub fn read_16k(file: &Path) -> Result<Vec<f32>, String> {
    let pcm = promo_media::dsp::read_pcm(file)?;
    let mono: Vec<f32> = pcm
        .samples
        .chunks_exact(pcm.channels.max(1))
        .map(promo_media::dsp::mix)
        .collect();
    Ok(promo_media::dsp::resample(&mono, pcm.rate, 16_000.0)
        .into_iter()
        .map(|v| v as f32)
        .collect())
}

#[cfg(feature = "transcriber")]
fn loaded() -> &'static std::sync::Mutex<Option<promo_whisper::Transcriber>> {
    static MODEL: std::sync::OnceLock<std::sync::Mutex<Option<promo_whisper::Transcriber>>> =
        std::sync::OnceLock::new();
    MODEL.get_or_init(|| std::sync::Mutex::new(None))
}

/// The words heard in `file`, from its start, with the model that heard
/// them.
#[cfg(feature = "transcriber")]
pub fn hear(
    file: &Path,
    script: &str,
    ask: &Ask,
) -> Result<(Vec<SpokenWord>, f64, &'static str), String> {
    let id = match &ask.model {
        Some(id) => promo_whisper::store::package(id)?.id,
        None => model_for(ask.language.as_deref()).ok_or_else(|| {
            format!(
                "no transcriber model is installed: {}",
                install_hint(ask.language.as_deref())
            )
        })?,
    };
    let samples = read_16k(file)?;
    let seconds = samples.len() as f64 / 16_000.0;
    let mut slot = loaded().lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_none_or(|t| t.id != id) {
        *slot = Some(promo_whisper::Transcriber::installed(id)?);
    }
    let transcriber = slot.as_ref().expect("loaded");
    let options = promo_whisper::Options {
        prompt: (!ask.sung).then(|| script.to_string()),
        sung: ask.sung,
        language: ask.language.clone(),
    };
    let heard = transcriber.transcribe(&samples, &options)?;
    let english = id.ends_with(".en")
        || ask
            .language
            .as_deref()
            .is_none_or(|l| l.to_lowercase().starts_with("en"));
    let mut words = Vec::new();
    for w in heard {
        // Whisper writes "2.6" where the script says "two point six": spelled
        // out, the words meet the script's, each a share of the span.
        let spelled = if english { spell_number(&w.text) } else { None };
        match spelled {
            Some(parts) if parts.len() > 1 => {
                let total: usize = parts.iter().map(String::len).sum();
                let mut at = w.start;
                for part in parts {
                    let share = (w.end - w.start) * part.len() as f64 / total.max(1) as f64;
                    words.push(SpokenWord {
                        text: part,
                        start: at,
                        end: Some(at + share),
                        chars: None,
                    });
                    at += share;
                }
            }
            Some(mut parts) if parts.len() == 1 => words.push(SpokenWord {
                text: parts.remove(0),
                start: w.start,
                end: Some(w.end),
                chars: None,
            }),
            _ => words.push(SpokenWord {
                text: w.text,
                start: w.start,
                end: Some(w.end),
                chars: None,
            }),
        }
    }
    Ok((words, seconds, id))
}

/// A heard number as the words that say it, in English — `2.6` → two
/// point six, `42` → forty two, `1,500` → one thousand five hundred,
/// `10%` → ten percent; any punctuation around it kept on the last word.
/// None for anything that is not a plain number under a billion (a year,
/// a time, an ordinal stay as heard).
pub fn spell_number(word: &str) -> Option<Vec<String>> {
    let lead = word.len()
        - word
            .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
            .len();
    let core = word[lead..].trim_end_matches(|c: char| !c.is_ascii_alphanumeric() && c != '%');
    let tail = &word[lead + core.len()..];
    let (core, percent) = match core.strip_suffix('%') {
        Some(c) => (c, true),
        None => (core, false),
    };
    if core.is_empty()
        || !core
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',')
    {
        return None;
    }
    if !core.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let (whole, fraction) = match core.split_once('.') {
        Some((w, f)) if !f.is_empty() && f.chars().all(|c| c.is_ascii_digit()) => (w, Some(f)),
        Some(_) => return None,
        None => (core, None),
    };
    let digits: String = whole.chars().filter(|c| *c != ',').collect();
    let n: u64 = digits.parse().ok()?;
    // A four-digit number alone is likely a year: said otherwise.
    if fraction.is_none() && !percent && digits.len() == 4 && !whole.contains(',') {
        return None;
    }
    if n >= 1_000_000_000 {
        return None;
    }
    let mut out = cardinal(n);
    if let Some(f) = fraction {
        out.push("point".into());
        out.extend(
            f.chars()
                .map(|d| ONES[d as usize - '0' as usize].to_string()),
        );
    }
    if percent {
        out.push("percent".into());
    }
    if let Some(last) = out.last_mut() {
        last.push_str(tail);
    }
    if lead > 0 {
        out[0].insert_str(0, &word[..lead]);
    }
    Some(out)
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

fn cardinal(n: u64) -> Vec<String> {
    fn under_thousand(n: u64, out: &mut Vec<String>) {
        if n >= 100 {
            out.push(ONES[(n / 100) as usize].into());
            out.push("hundred".into());
        }
        let rest = n % 100;
        if rest >= 20 {
            out.push(TENS[(rest / 10) as usize].into());
            if !rest.is_multiple_of(10) {
                out.push(ONES[(rest % 10) as usize].into());
            }
        } else if rest > 0 || n == 0 {
            out.push(ONES[rest as usize].into());
        }
    }
    let mut out = Vec::new();
    if n == 0 {
        out.push("zero".into());
        return out;
    }
    for (scale, name) in [(1_000_000, "million"), (1_000, "thousand")] {
        if !(n / scale).is_multiple_of(1000) {
            under_thousand(n / scale % 1000, &mut out);
            out.push(name.into());
        }
    }
    if !n.is_multiple_of(1000) {
        under_thousand(n % 1000, &mut out);
    }
    out
}

/// The take's record from what the local model heard, mapped onto
/// `script` — `transcribed:local`, authoritative, the model named.
#[cfg(feature = "transcriber")]
pub fn timing(file: &Path, script: &str, ask: &Ask) -> Result<TakeTiming, String> {
    let (words, seconds, id) = hear(file, script, ask)?;
    let spoken = promo_speech::timing::Spoken {
        words,
        source: TimingSource::Transcribed("local".into()),
        confidence: 0.9,
        against: script.to_string(),
    };
    let mut timing = promo_speech::timing::record(script, &spoken, seconds);
    timing
        .extra
        .insert("model".into(), serde_json::json!(format!("whisper {id}")));
    if ask.sung {
        timing.extra.insert("sung".into(), serde_json::json!(true));
    }
    timing.audio = promo_model::media_cache::source_of(file)?;
    Ok(timing)
}

#[cfg(not(feature = "transcriber"))]
pub fn timing(_: &Path, _: &str, _: &Ask) -> Result<TakeTiming, String> {
    Err("this build of promo has no local transcriber".into())
}

/// Whether a take is heard as singing: a song provider's take, or audio
/// that came in with only a transcript (a song or a recording — no
/// script promo synthesized to prompt with).
pub fn sung(resource: &promo_model::ProjectResource) -> bool {
    let speech = resource.extra.get("speech");
    let provider = speech
        .and_then(|s| s.get("provider"))
        .and_then(serde_json::Value::as_str);
    let spoken = speech
        .and_then(|s| s.get("text"))
        .and_then(serde_json::Value::as_str)
        .is_some_and(|t| !t.trim().is_empty());
    provider.is_some_and(promo_model::speech::is_song) || !spoken
}

/// The listener `timing_with` asks for an unsure take of `meta`: the local
/// model when one is installed for its language.
pub fn listener(
    meta: &promo_model::ProjectMetadata,
) -> impl Fn(&promo_model::word_cache::Take) -> Result<TakeTiming, String> + '_ {
    move |take| {
        let resource = meta
            .resources
            .iter()
            .flatten()
            .find(|r| r.id == take.id)
            .ok_or("no such take")?;
        let language = crate::project::Project::take_language(meta, &take.id);
        let ask = Ask {
            sung: sung(resource),
            model: None,
            language,
        };
        if model_for(ask.language.as_deref()).is_none() {
            return Err("no transcriber model installed".into());
        }
        timing(&take.file, &take.script, &ask)
    }
}

#[cfg(test)]
mod tests {
    use super::spell_number;

    fn said(w: &str) -> Option<String> {
        spell_number(w).map(|v| v.join(" "))
    }

    #[test]
    fn numbers_are_said_as_the_script_says_them() {
        assert_eq!(said("2.6").as_deref(), Some("two point six"));
        assert_eq!(said("42,").as_deref(), Some("forty two,"));
        assert_eq!(said("1,500").as_deref(), Some("one thousand five hundred"));
        assert_eq!(said("10%").as_deref(), Some("ten percent"));
        assert_eq!(said("7").as_deref(), Some("seven"));
        assert_eq!(said("115").as_deref(), Some("one hundred fifteen"));
        // A year, a time, an ordinal, a word: as heard.
        assert_eq!(said("1999"), None);
        assert_eq!(said("3:30"), None);
        assert_eq!(said("2nd"), None);
        assert_eq!(said("light"), None);
    }
}
