//! Word timing (docs/SPEECH-SYNC.md §1): one record for every take,
//! whatever timed it — a provider's own timing, a local voice's duration
//! predictor, offline alignment, a transcription or a syllable estimate —
//! and the one tokenizer every source, the resolver and the reveal mapping
//! cut a script into words and sentences with.
//!
//! Here, beside the wire types, so the timeline and the author tools read
//! the record without the media stack. The record lives in the project's
//! `Resources/.words/` cache (`crate::word_cache`), never in
//! `metadata.json`; the only timing data a document carries is a
//! resource's `speech.wordFixes`, the hand corrections.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::media_cache::MediaSource;

/// The record's format. A reader takes any version it knows; a newer one
/// is still a record (unknown keys are kept in `extra`).
/// sha256("provider|voiceID|text"), lowercase hex — the Swift
/// `SpeechSpec.fingerprint`, exactly. A receipt written by either side
/// holds on the other.
pub fn fingerprint(provider: &str, voice: &str, text: &str) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    hasher.update(format!("{provider}|{voice}|{text}").as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// English names for the language codes providers hand back, so a
/// person searching "russian" finds a voice whose roster says "ru" — the
/// Swift side asks Foundation; this table covers the codes the rosters
/// actually carry and falls back to the code itself.
pub fn language_name(code: &str) -> String {
    let lower = code.to_ascii_lowercase();
    let base = lower.split(['-', '_']).next().unwrap_or(&lower);
    let table: std::collections::BTreeMap<&str, &str> = [
        ("ar", "Arabic"),
        ("bg", "Bulgarian"),
        ("bn", "Bengali"),
        ("ca", "Catalan"),
        ("cs", "Czech"),
        ("da", "Danish"),
        ("de", "German"),
        ("el", "Greek"),
        ("en", "English"),
        ("es", "Spanish"),
        ("et", "Estonian"),
        ("fa", "Persian"),
        ("fi", "Finnish"),
        ("fil", "Filipino"),
        ("fr", "French"),
        ("gu", "Gujarati"),
        ("he", "Hebrew"),
        ("hi", "Hindi"),
        ("hr", "Croatian"),
        ("hu", "Hungarian"),
        ("id", "Indonesian"),
        ("is", "Icelandic"),
        ("it", "Italian"),
        ("ja", "Japanese"),
        ("kn", "Kannada"),
        ("ko", "Korean"),
        ("lt", "Lithuanian"),
        ("lv", "Latvian"),
        ("ml", "Malayalam"),
        ("mr", "Marathi"),
        ("ms", "Malay"),
        ("nb", "Norwegian"),
        ("nl", "Dutch"),
        ("no", "Norwegian"),
        ("pa", "Punjabi"),
        ("pl", "Polish"),
        ("pt", "Portuguese"),
        ("ro", "Romanian"),
        ("ru", "Russian"),
        ("sk", "Slovak"),
        ("sl", "Slovenian"),
        ("sr", "Serbian"),
        ("sv", "Swedish"),
        ("sw", "Swahili"),
        ("ta", "Tamil"),
        ("te", "Telugu"),
        ("th", "Thai"),
        ("tr", "Turkish"),
        ("uk", "Ukrainian"),
        ("ur", "Urdu"),
        ("vi", "Vietnamese"),
        ("yue", "Cantonese"),
        ("zh", "Chinese"),
        ("cmn", "Chinese"),
    ]
    .into_iter()
    .collect();
    table
        .get(base)
        .map(|s| s.to_string())
        .unwrap_or_else(|| code.to_string())
}

/// The song provider: Google's Lyria through the Gemini API, on the
/// person's Google key. A song is a narration whose `speech.text` is its
/// lyrics (empty: an instrumental), `speech.style` the music in words
/// (genre, mood, instruments, tempo, key, the voice) and `speech.seconds`
/// the length asked for; `voiceID` names the model.
pub const SONG_PROVIDER: &str = "lyria";
/// Full songs, a couple of minutes at most, length asked in words.
pub const SONG_MODEL: &str = "lyria-3.5";
/// Always thirty seconds: loops and previews.
pub const SONG_CLIP_MODEL: &str = "lyria-3-clip-preview";

pub fn is_song(provider: &str) -> bool {
    provider == SONG_PROVIDER
}

/// Everything a song asks Lyria for, as the one prompt it reads — and so
/// what its receipt is bought under: changing the lyrics, the style, the
/// length or the language buys a new song. Lyria has no fields for any of
/// it (docs: music generation), so they are sentences: the style, the
/// length (not for the clip model, which is always 30 s), the language the
/// lyrics are sung in, or that there are none, then the lyrics as written
/// — section tags (`[Verse]`, `[Chorus]`) and timed sections
/// (`[0:00 - 0:10] Intro: …`) pass through. `language` is the take's code;
/// the source's when the project says. None when it asks for nothing.
pub fn song_request(speech: &Value, model: &str, language: Option<&str>) -> Option<String> {
    let lyrics = speech
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let style = speech
        .get("style")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if lyrics.is_none() && style.is_none() {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    if let Some(style) = style {
        lines.push(style.to_string());
    }
    let seconds = speech
        .get("seconds")
        .and_then(Value::as_f64)
        .filter(|s| *s > 0.0);
    if let (Some(seconds), false) = (seconds, model == SONG_CLIP_MODEL) {
        lines.push(format!("Length: about {} seconds.", seconds.round() as i64));
    }
    match (lyrics, language) {
        (None, _) => lines.push("Instrumental only, no vocals.".to_string()),
        (Some(_), Some(code)) => {
            lines.push(format!("Vocals sung in {}.", language_name(code)));
        }
        (Some(_), None) => {}
    }
    if let Some(lyrics) = lyrics {
        lines.push(format!("\nLyrics:\n{lyrics}"));
    }
    Some(lines.join("\n"))
}

/// The language a take speaks, when anything says: the language a project
/// is being shown in (`flatten` writes it on the take it applies), else the
/// voice's own name.
pub fn take_language(speech: &serde_json::Value) -> Option<String> {
    speech
        .get("language")
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            speech
                .get("voiceID")
                .and_then(serde_json::Value::as_str)
                .and_then(crate::estimate::voice_language)
        })
}

pub const TIMING_VERSION: u32 = 1;

/// The offline aligner's version (`promo_media::words`): bumped whenever
/// the alignment of the same samples could change, so a record from an
/// older aligner is aligned again (§1.3). Here, beside the record, so a
/// reader that never aligns (the apps' cache check) knows it too.
/// 2: pauses belong at the script's punctuation (issue #10).
/// 3: a voice may pause at a word's inner hyphen, and capitals with no
/// vowel are spelled out (issue #16).
pub const ALIGNER_VERSION: u32 = 3;

/// The version of the syllable estimate (`source: "estimate"`), written as
/// an estimate record's `alignerVersion`: a record from an older estimate
/// is estimated again, as an older aligner's is re-aligned.
/// (Issue #16's spelled-out capitals changed the estimate only for words
/// like "GPT"; a record from before stands — an estimate is a guess.)
pub const ESTIMATE_VERSION: u32 = 1;

/// A measured timing (aligned, transcribed) this sure of itself, or more,
/// is trusted: under it nothing is placed on its words — a synced reveal
/// shows its caption whole, a take makes no captions, and a time on a word
/// keeps the seconds the file stores. Wrong is worse than plain: a song
/// over music aligns at a few hundredths, and karaoke lit on those times
/// lights the wrong words.
pub const TRUSTED_FROM: f64 = 0.6;

/// Where a take's word times came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimingSource {
    /// The provider's own timing: `provider:elevenlabs`, `provider:google`.
    Provider(String),
    /// A local voice's duration predictor: `local:<package>/<speaker>`.
    Local(String),
    /// Offline forced alignment.
    Aligned,
    /// An opt-in provider transcription: `transcribed:openai`.
    Transcribed(String),
    /// The syllable estimate (placeholders, takes not timed yet).
    Estimate,
    /// A source this build does not know, kept as written.
    Other(String),
}

impl TimingSource {
    pub fn as_text(&self) -> String {
        match self {
            TimingSource::Provider(p) => format!("provider:{p}"),
            TimingSource::Local(v) => format!("local:{v}"),
            TimingSource::Aligned => "aligned".into(),
            TimingSource::Transcribed(p) => format!("transcribed:{p}"),
            TimingSource::Estimate => "estimate".into(),
            TimingSource::Other(s) => s.clone(),
        }
    }

    pub fn parse(text: &str) -> TimingSource {
        if let Some(p) = text.strip_prefix("provider:") {
            return TimingSource::Provider(p.into());
        }
        if let Some(v) = text.strip_prefix("local:") {
            return TimingSource::Local(v.into());
        }
        if let Some(p) = text.strip_prefix("transcribed:") {
            return TimingSource::Transcribed(p.into());
        }
        match text {
            "aligned" => TimingSource::Aligned,
            "estimate" => TimingSource::Estimate,
            other => TimingSource::Other(other.into()),
        }
    }

    /// A source whose times cannot be recomputed and are never replaced
    /// except by a new take (§1.3, "Authority").
    pub fn is_authoritative(&self) -> bool {
        matches!(
            self,
            TimingSource::Provider(_) | TimingSource::Local(_) | TimingSource::Transcribed(_)
        )
    }
}

impl Serialize for TimingSource {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.as_text())
    }
}

impl<'de> Deserialize<'de> for TimingSource {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(TimingSource::parse(&String::deserialize(d)?))
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One script word's place in the take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Word {
    /// The script's token with its outer punctuation removed.
    pub text: String,
    /// Source seconds of the take, rounded to 1 µs.
    pub start: f64,
    pub end: f64,
    /// `[start, end)` in Unicode scalar indices into the record's `script`.
    pub chars: [u32; 2],
    /// Written only where it differs from the take's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    /// The source never voiced this word on its own; its times are shared
    /// out within its neighbours' gap.
    #[serde(default, skip_serializing_if = "is_false")]
    pub interpolated: bool,
    /// 0–1, from the audio (S8): a cue for generators, never a timing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prominence: Option<f64>,
    /// The source's own tokens this word was folded from, when it voiced
    /// the word in several (an aligner's `twenty` + `five` for the
    /// script's "twenty-five"). A speech position may name a piece
    /// (`{"word": "twenty"}`) and lands on its seconds (issue #26).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pieces: Option<Vec<WordPiece>>,
}

/// One source token inside a script word.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordPiece {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

impl Word {
    /// The piece of this word that `folded` (a [`fold_word`] spelling)
    /// names.
    pub fn piece_named(&self, folded: &str) -> Option<&WordPiece> {
        self.pieces
            .iter()
            .flatten()
            .find(|p| fold_word(&p.text) == folded)
    }
}

/// One sentence of the take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sentence {
    pub start: f64,
    pub end: f64,
    /// `[first, last]` word indices, inclusive, 0-based.
    pub words: [u32; 2],
    /// `[start, end)` scalar indices into `script`, punctuation included.
    pub chars: [u32; 2],
}

/// A take's word timing — the cache file, CLI `--json` and MCP alike.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeTiming {
    pub timing_version: u32,
    /// The audio file the times are of (filled in when stored).
    pub audio: MediaSource,
    /// The script exactly as written (`speech.text`, else `transcript`).
    pub script: String,
    /// 8 hex digits of the SHA-256 of `script` ([`script_hash`]).
    pub script_hash: String,
    /// The take's length, seconds.
    pub duration: f64,
    pub source: TimingSource,
    /// True only for `source: "estimate"` — so a reader never parses the
    /// source to learn whether it may trust the times.
    pub estimated: bool,

    /// 0–1 for the take as a whole.
    pub confidence: f64,
    pub words: Vec<Word>,
    pub sentences: Vec<Sentence>,
    /// The aligner (or estimate) that made an `aligned` or `estimate`
    /// record: an older one is made again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aligner_version: Option<u32>,
    /// Keys a newer writer added, kept.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// What a source hands back before it is mapped onto the script's words
/// (§2.5): a word as the source said it, its times, and — when the source
/// reports characters — the span of the text it was given.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpokenWord {
    pub text: String,
    pub start: f64,
    /// None when the source names only where a word starts (a Google
    /// mark): the end is the next word's start, or the take's end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chars: Option<[u32; 2]>,
}

/// A hand correction of one word's time, over whatever record the take
/// has: `speech.wordFixes` on the resource.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordFix {
    /// 1-based, as every word index on the wire.
    pub word: u32,
    /// Source seconds of the take.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<f64>,
    /// The script the fix was made for ([`script_hash`]); a fix for
    /// another script is ignored, and said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_hash: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// 8 hex digits of the SHA-256 of `script` exactly as written — the
/// script half of a record's cache key.
pub fn script_hash(script: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(script.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// A time as the record writes it: rounded to 1 µs.
pub fn round_us(t: f64) -> f64 {
    (t * 1e6).round() / 1e6
}

// ---------------------------------------------------------------------------
// The tokenizer (§1.2).

/// One word of a script.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptWord {
    /// The token with its outer punctuation removed (SSML entities
    /// decoded).
    pub text: String,
    /// `[start, end)` scalar indices of the word in the script.
    pub chars: [u32; 2],
    /// The word with its punctuation margins — what a sentence spans.
    pub token: [u32; 2],
    /// The whitespace-separated run it is in: the caption reveal's word
    /// unit (`promo-text`, `RevealBy::Word`), an index into
    /// [`Script::units`].
    pub unit: u32,
    /// In an SSML script, the scalar index of the `<` of the outermost
    /// `<say-as>`, `<sub>` or `<phoneme>` the word sits in — a provider
    /// mark may not go inside one.
    pub atomic: Option<u32>,
}

/// One sentence of a script.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptSentence {
    /// `[first, last]` word indices, inclusive.
    pub words: [u32; 2],
    /// `[start, end)` scalar indices, punctuation included.
    pub chars: [u32; 2],
}

/// A script cut into reveal units, words and sentences.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Script {
    /// Every maximal run of non-whitespace (outside tags, in SSML) —
    /// `[start, end)` scalar indices. A caption reveals by these.
    pub units: Vec<[u32; 2]>,
    pub words: Vec<ScriptWord>,
    pub sentences: Vec<ScriptSentence>,
    /// The script is SSML (it begins with `<speak`).
    pub ssml: bool,
}

/// Punctuation a word's margins lose.
const MARGIN: &str =
    "\"“”‘’«»()[]{}.,;:!?…—–-。、！？，；：「」『』（）【】〈〉《》〔〕｡؟،؛۔।॥။၊។៕";

/// Ends a sentence when whitespace (or the end) follows.
const TERMINATORS: &str = ".!?…";

/// Ends a sentence wherever it stands: scripts written without spaces.
const CJK_TERMINATORS: &str = "。！？｡؟۔।॥။។";

/// Closing marks that may stand between a terminator and the whitespace.
const CLOSERS: &str = "\"”’»)]}'";

/// Words whose final period ends no sentence.
const ABBREVIATIONS: &[&str] = &["dr.", "mr.", "mrs.", "ms.", "e.g.", "i.e.", "vs.", "etc."];

fn is_margin(c: char) -> bool {
    MARGIN.contains(c)
}

/// A character of a script written without spaces between words: Han, kana,
/// Thai, Lao, Burmese, Khmer. Its words come from [`SEGMENTER`].
pub fn is_unspaced(c: char) -> bool {
    let u = c as u32;
    matches!(u,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F
        | 0x3005..=0x3007 | 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F
        | 0x0E00..=0x0E7F | 0x0E80..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF)
}

/// A mark that belongs to the character before it.
fn is_combining(c: char) -> bool {
    let u = c as u32;
    matches!(u, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Opens what comes next, so it travels with the next word when a run with
/// no spaces is cut into units.
const OPENERS: &str = "「『（【〈《〔“‘([{";

/// One segmenter for the process: its data is compiled in, and a caption's
/// words are asked for many times a frame's worth of times.
static SEGMENTER: std::sync::LazyLock<icu_segmenter::WordSegmenterBorrowed<'static>> =
    std::sync::LazyLock::new(|| {
        icu_segmenter::WordSegmenter::new_auto(
            icu_segmenter::options::WordBreakInvariantOptions::default(),
        )
    });

/// The words of a run with no spaces, as visible-index ends, in order.
fn unspaced_cuts(vis: &[Visible], start: usize, end: usize) -> Vec<usize> {
    let text: String = vis[start..end].iter().filter_map(|v| v.c).collect();
    let mut chars = 0usize;
    let mut bytes = 0usize;
    let mut scalars = text.chars();
    SEGMENTER
        .segment_str(&text)
        .filter(|&cut| cut > 0)
        .map(|cut| {
            while bytes < cut {
                bytes += scalars.next().map_or(1, char::len_utf8);
                chars += 1;
            }
            start + chars
        })
        .collect()
}

/// One visible character of the script: the character, the raw scalar span
/// it came from (an SSML entity is one character over several), and the
/// atomic SSML element it sits in. `None` as the character is a boundary
/// a tag left — it separates words as whitespace does.
#[derive(Clone, Copy)]
struct Visible {
    c: Option<char>,
    start: u32,
    end: u32,
    atomic: Option<u32>,
}

fn visible(script: &str, ssml: bool) -> Vec<Visible> {
    let raw: Vec<char> = script.chars().collect();
    if !ssml {
        return raw
            .iter()
            .enumerate()
            .map(|(i, &c)| Visible {
                c: Some(c),
                start: i as u32,
                end: i as u32 + 1,
                atomic: None,
            })
            .collect();
    }
    let mut out = Vec::with_capacity(raw.len());
    // Open elements: (name, the `<` of their start tag).
    let mut stack: Vec<(String, u32)> = Vec::new();
    let atomic_of = |stack: &[(String, u32)]| {
        stack
            .iter()
            .find(|(name, _)| matches!(name.as_str(), "say-as" | "sub" | "phoneme"))
            .map(|(_, at)| *at)
    };
    let mut i = 0usize;
    while i < raw.len() {
        let c = raw[i];
        if c == '<' {
            let close = raw[i..].iter().position(|&c| c == '>').map(|p| i + p);
            let end = close.unwrap_or(raw.len() - 1);
            let inner: String = raw[i + 1..end.max(i + 1)].iter().collect();
            let comment = inner.starts_with('!') || inner.starts_with('?');
            if !comment {
                let closing = inner.starts_with('/');
                let body = inner.trim_start_matches('/');
                let name: String = body
                    .chars()
                    .take_while(|c| !c.is_whitespace() && *c != '/' && *c != '>')
                    .collect::<String>()
                    .to_ascii_lowercase();
                let self_closing = inner.trim_end().ends_with('/');
                if closing {
                    if let Some(at) = stack.iter().rposition(|(n, _)| *n == name) {
                        stack.truncate(at);
                    }
                } else if !self_closing {
                    stack.push((name, i as u32));
                }
            }
            out.push(Visible {
                c: None,
                start: i as u32,
                end: end as u32 + 1,
                atomic: None,
            });
            i = end + 1;
            continue;
        }
        if c == '&' {
            if let Some(semi) = raw[i..].iter().take(10).position(|&c| c == ';') {
                let name: String = raw[i + 1..i + semi].iter().collect();
                let decoded = match name.as_str() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => name
                        .strip_prefix("#x")
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                        .and_then(char::from_u32),
                };
                if let Some(decoded) = decoded {
                    out.push(Visible {
                        c: Some(decoded),
                        start: i as u32,
                        end: (i + semi + 1) as u32,
                        atomic: atomic_of(&stack),
                    });
                    i += semi + 1;
                    continue;
                }
            }
        }
        out.push(Visible {
            c: Some(c),
            start: i as u32,
            end: i as u32 + 1,
            atomic: atomic_of(&stack),
        });
        i += 1;
    }
    out
}

fn is_gap(v: &Visible) -> bool {
    v.c.is_none_or(char::is_whitespace)
}

/// Cuts `script` into reveal units, words and sentences — the only
/// tokenizer: providers, the aligner, the estimate, the resolver and the
/// caption mapping all go through it.
///
/// - A unit is what a caption reveals by word: a maximal run of
///   non-whitespace (tags count as whitespace in SSML), cut again between
///   the words of a script written without spaces. Punctuation stays with
///   the word it closes, and an opening mark goes with the word it opens.
/// - A word is a unit with its outer punctuation stripped; inner
///   apostrophes and hyphens stay. A unit with no letter or digit left
///   ("—", "&") is no word. Scripts written without spaces get their words
///   from a dictionary, the same on every host.
/// - A sentence ends at `.`, `!`, `?` or `…` followed by whitespace or the
///   end (closing quotes allowed between), at a mark of a script's own that
///   ends one wherever it stands (`。`, `！`, `？`, `؟`, `।` …), or at a
///   blank line — never after a listed abbreviation, never inside a decimal.
pub fn tokenize(script: &str) -> Script {
    let ssml = script.trim_start().to_lowercase().starts_with("<speak");
    let vis = visible(script, ssml);
    let mut units: Vec<[u32; 2]> = Vec::new();
    // Words as visible-index spans: (stripped start, stripped end, token
    // start, token end, unit).
    let mut spans: Vec<(usize, usize, usize, usize, u32)> = Vec::new();
    let mut i = 0usize;
    while i < vis.len() {
        if is_gap(&vis[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < vis.len() && !is_gap(&vis[i]) {
            i += 1;
        }
        let mut unit_start = start;
        let mut unit_has_word = false;
        // Segments: each word of a script without spaces alone, every other
        // run together.
        let mut s = start;
        while s < i {
            let c = vis[s].c.unwrap_or(' ');
            let ends: Vec<usize> = if is_unspaced(c) {
                let mut e = s + 1;
                while e < i && vis[e].c.is_some_and(|n| is_unspaced(n) || is_combining(n)) {
                    e += 1;
                }
                unspaced_cuts(&vis, s, e)
            } else {
                let mut e = s + 1;
                while e < i && !vis[e].c.is_some_and(is_unspaced) {
                    e += 1;
                }
                vec![e]
            };
            for e in ends {
                let (mut a, mut b) = (s, e);
                while a < b && vis[a].c.is_some_and(is_margin) {
                    a += 1;
                }
                while b > a && vis[b - 1].c.is_some_and(is_margin) {
                    b -= 1;
                }
                if vis[a..b]
                    .iter()
                    .any(|v| v.c.is_some_and(char::is_alphanumeric))
                {
                    if unit_has_word {
                        let mut cut = s;
                        while cut > unit_start + 1
                            && vis[cut - 1].c.is_some_and(|o| OPENERS.contains(o))
                        {
                            cut -= 1;
                        }
                        units.push([vis[unit_start].start, vis[cut - 1].end]);
                        unit_start = cut;
                    }
                    unit_has_word = true;
                    spans.push((a, b, s, e, units.len() as u32));
                }
                s = e;
            }
        }
        units.push([vis[unit_start].start, vis[i - 1].end]);
    }

    let words: Vec<ScriptWord> = spans
        .iter()
        .map(|&(a, b, s, e, unit)| ScriptWord {
            text: vis[a..b].iter().filter_map(|v| v.c).collect(),
            chars: [vis[a].start, vis[b - 1].end],
            token: [vis[s].start, vis[e - 1].end],
            unit,
            atomic: vis[a].atomic,
        })
        .collect();

    // Sentence ends: after word k, in the stretch up to the next word.
    let mut sentences = Vec::new();
    let mut first = 0usize;
    for k in 0..spans.len() {
        let (_, b, _, _, _) = spans[k];
        let next = spans.get(k + 1).map(|w| w.0).unwrap_or(vis.len());
        let gap = &vis[b..next];
        let ends = k + 1 == spans.len() || sentence_ends(gap, &words[k].text);
        if ends {
            sentences.push(ScriptSentence {
                words: [first as u32, k as u32],
                chars: [words[first].token[0], words[k].token[1]],
            });
            first = k + 1;
        }
    }
    Script {
        units,
        words,
        sentences,
        ssml,
    }
}

/// Does the stretch after a word (`gap`, up to the next word's first
/// character) end its sentence? A terminator must be followed by
/// whitespace inside the gap: one the next word leans on (".5") ends
/// nothing.
fn sentence_ends(gap: &[Visible], word: &str) -> bool {
    let newlines = gap.iter().filter(|v| v.c == Some('\n')).count();
    if newlines >= 2 {
        return true;
    }
    for (i, v) in gap.iter().enumerate() {
        let Some(c) = v.c else { continue };
        if CJK_TERMINATORS.contains(c) {
            return true;
        }
        if !TERMINATORS.contains(c) {
            continue;
        }
        // A period right after an abbreviation ends nothing.
        if i == 0 && c == '.' {
            let spelled = format!("{}.", word.to_lowercase());
            if ABBREVIATIONS.contains(&spelled.as_str()) {
                continue;
            }
        }
        let mut j = i + 1;
        while j < gap.len()
            && gap[j]
                .c
                .is_some_and(|n| CLOSERS.contains(n) || TERMINATORS.contains(n))
        {
            j += 1;
        }
        if j < gap.len() && is_gap(&gap[j]) {
            return true;
        }
    }
    false
}

/// The text of each unit of `text`, as [`tokenize`] cuts it: what a caption
/// reveals by word.
pub fn unit_texts(text: &str) -> Vec<&str> {
    let units = tokenize(text).units;
    let offsets: Vec<usize> = text
        .char_indices()
        .map(|(at, _)| at)
        .chain(std::iter::once(text.len()))
        .collect();
    units
        .iter()
        .filter_map(|u| text.get(offsets[u[0] as usize]..offsets[u[1] as usize]))
        .collect()
}

/// A record made when the words of its script were cut otherwise, on the
/// words the script has now: each takes the first start and the last end
/// of the old words it covers, so what a provider sold stays and nothing is
/// bought or aligned again. A record already on these words is untouched.
pub fn regrouped(timing: TakeTiming) -> TakeTiming {
    let script = tokenize(&timing.script);
    let same = timing.words.len() == script.words.len()
        && timing
            .words
            .iter()
            .zip(&script.words)
            .all(|(old, new)| old.chars == new.chars);
    if same {
        return timing;
    }
    let mut words = Vec::with_capacity(script.words.len());
    for new in &script.words {
        let covered: Vec<&Word> = timing
            .words
            .iter()
            .filter(|old| old.chars[0] < new.chars[1] && new.chars[0] < old.chars[1])
            .collect();
        let (Some(first), Some(last)) = (covered.first(), covered.last()) else {
            // A word no old word touched has nothing to say about time.
            return timing;
        };
        words.push(Word {
            text: new.text.clone(),
            start: first.start,
            end: last.end,
            chars: new.chars,
            confidence: first.confidence,
            interpolated: covered.iter().all(|old| old.interpolated),
            prominence: covered
                .iter()
                .filter_map(|old| old.prominence)
                .max_by(f64::total_cmp),
            pieces: (covered.len() == 1).then(|| first.pieces.clone()).flatten(),
        });
    }
    let sentences = sentences_of(&script, &words);
    TakeTiming {
        words,
        sentences,
        ..timing
    }
}

/// The sentences of `words` (times filled in) on the script's sentence
/// spans.
pub fn sentences_of(script: &Script, words: &[Word]) -> Vec<Sentence> {
    script
        .sentences
        .iter()
        .filter_map(|s| {
            let first = words.get(s.words[0] as usize)?;
            let last = words.get(s.words[1] as usize)?;
            Some(Sentence {
                start: first.start,
                end: last.end,
                words: s.words,
                chars: s.chars,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Takes and hand corrections on a resource.

/// The lines a song provider stamped with their start (issue #32): Lyria's
/// text part says `[2.7:] Salt on the window…` per lyric line, section
/// markers (`[[A0]]`) between. The lines in order, with their start in
/// seconds — empty unless at least two lines carry a stamp and the stamps
/// rise. An empty stamp (`[:] …`, some takes) says nothing.
pub fn stamped_lines(sung: &str) -> Vec<(f64, String)> {
    let mut lines = Vec::new();
    for line in sung.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        let Some((stamp, text)) = rest.split_once(":]") else {
            continue;
        };
        let (Ok(at), text) = (stamp.trim().parse::<f64>(), text.trim()) else {
            continue;
        };
        if at.is_finite() && at >= 0.0 && !text.is_empty() {
            lines.push((at, text.to_string()));
        }
    }
    let rising = lines.windows(2).all(|w| w[1].0 > w[0].0);
    if lines.len() < 2 || !rising {
        return Vec::new();
    }
    lines
}

/// A take's stamped lines, when a song provider stamped them
/// ([`stamped_lines`] of `speech.sung`, on a song provider's take or on a
/// take with no provider that carries one).
pub fn take_lines(resource: &crate::ProjectResource) -> Vec<(f64, String)> {
    let speech = resource.extra.get("speech");
    let song = speech
        .and_then(|s| s.get("provider"))
        .and_then(Value::as_str)
        .is_some_and(is_song);
    // A bought song's text part, or one copied onto an imported take
    // with no provider at all (issue #32: an already-bought mp3); a take
    // another provider voiced does not sing.
    let provider_set = speech.and_then(|s| s.get("provider")).is_some();
    match speech.and_then(|s| s.get("sung")).and_then(Value::as_str) {
        Some(sung) if song || !provider_set => stamped_lines(sung),
        _ => Vec::new(),
    }
}

/// The script a take says: `speech.text` (what it was bought from), else
/// the recording's `transcript` — None when neither says anything.
pub fn take_script(resource: &crate::ProjectResource) -> Option<String> {
    let spoken = resource
        .extra
        .get("speech")
        .and_then(|s| s.get("text"))
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty());
    let song = resource
        .extra
        .get("speech")
        .and_then(|s| s.get("provider"))
        .and_then(Value::as_str)
        .is_some_and(is_song);
    match spoken {
        Some(text) if song => Some(sung_words(text)).filter(|t| !t.trim().is_empty()),
        Some(text) => Some(text.to_string()),
        None => resource.transcript.clone().filter(|t| !t.trim().is_empty()),
    }
}

/// The words a song's lyrics have someone sing: the lyrics without their
/// directions. A `[...]` span is a direction (`[Verse]`, `[Chorus 2]`,
/// `[0:00 - 0:10]`), and so is a short label ending in a colon that opens
/// a line one of them was on (`[0:00 - 0:10] Intro:`) or stands alone on
/// its line (`Verse 1:`). Everything else is sung, ad-libs in parentheses
/// included.
pub fn sung_words(lyrics: &str) -> String {
    let label = |text: &str| -> Option<usize> {
        let colon = text.find(':')?;
        let head = &text[..colon];
        (!head.trim().is_empty()
            && head.split_whitespace().count() <= 3
            && !head.contains(['.', ',', '!', '?']))
        .then_some(colon + 1)
    };
    lyrics
        .lines()
        .filter_map(|line| {
            let mut kept = String::new();
            let mut depth = 0usize;
            let mut directed = false;
            for c in line.chars() {
                match c {
                    '[' => {
                        depth += 1;
                        directed = true;
                    }
                    ']' if depth > 0 => depth -= 1,
                    _ if depth == 0 => kept.push(c),
                    _ => {}
                }
            }
            let mut rest = kept.trim();
            if let Some(end) = label(rest) {
                if directed || rest[end..].trim().is_empty() {
                    rest = rest[end..].trim();
                }
            }
            (!rest.is_empty()).then(|| rest.to_string())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A resource's `speech.wordFixes`, or a sentence saying what is wrong
/// with them.
pub fn word_fixes(resource: &crate::ProjectResource) -> Result<Vec<WordFix>, String> {
    match resource
        .extra
        .get("speech")
        .and_then(|s| s.get("wordFixes"))
    {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| format!("resource \"{}\": speech.wordFixes: {e}", resource.id)),
    }
}

/// Applies hand corrections over a record, in order: each fix moves the
/// edges it names. Answers a sentence for every fix it ignored — made for
/// another script, naming a word the take does not have, or leaving a word
/// that ends before it starts.
pub fn apply_fixes(timing: &mut TakeTiming, fixes: &[WordFix]) -> Vec<String> {
    let mut notes = Vec::new();
    let script = tokenize(&timing.script);
    let hash = script_hash(&timing.script);
    let mut moved = false;
    for fix in fixes {
        if let Some(made_for) = &fix.script_hash {
            if *made_for != hash {
                notes.push(format!(
                    "the fix for word {} was made for another script ({made_for}, the take's is \
                     {hash}) — ignored",
                    fix.word
                ));
                continue;
            }
        }
        let Some(word) = (fix.word as usize)
            .checked_sub(1)
            .and_then(|i| timing.words.get_mut(i))
        else {
            notes.push(format!(
                "a fix names word {} but the take has {} — ignored",
                fix.word,
                timing.words.len()
            ));
            continue;
        };
        let start = fix.start.unwrap_or(word.start);
        let end = fix.end.unwrap_or(word.end);
        if !start.is_finite() || !end.is_finite() || end < start || start < 0.0 {
            notes.push(format!(
                "the fix for word {} \"{}\" would run {start:.3}–{end:.3} s — ignored",
                fix.word, word.text
            ));
            continue;
        }
        word.start = round_us(start);
        word.end = round_us(end);
        // A fixed word's pieces were the source's seconds, not the fix's.
        word.pieces = None;
        word.interpolated = false;
        word.confidence = (timing.confidence != 1.0).then_some(1.0);
        moved = true;
    }
    if moved {
        timing.sentences = sentences_of(&script, &timing.words);
    }
    notes
}

/// Whether the project carries speech fields an older lossless reader may
/// simply ignore: a recording's `transcript`, a take's `speech.wordFixes`,
/// a Gemini dialogue line's `speech.dialogue`, `speaker` and `runHash`
/// (rung 48).
pub fn carries_ignorable_speech_fields(meta: &crate::ProjectMetadata) -> bool {
    meta.composition_settings.speech_clock.is_some()
        || crate::nesting::all_layers(meta)
            .iter()
            .any(|l| l.speech_clock.is_some())
        || meta.resources.iter().flatten().any(|r| {
            r.composition
                .as_ref()
                .is_some_and(|c| c.speech_clock.is_some())
                || r.transcript.is_some()
                || r.extra.get("speech").is_some_and(|s| {
                    ["wordFixes", "dialogue", "speaker", "runHash"]
                        .iter()
                        .any(|k| s.get(k).is_some())
                })
        })
}

// ---------------------------------------------------------------------------
// Speech values in time fields (§6).

/// The reader that understands speech values, `during` and the speech
/// generators: an older reader decodes `{"word": 12}` as a musical value,
/// refuses the unknown key, and cannot open the file.
pub const SPEECH_READER: i64 = 50;

/// What a speech value points at in its take.
#[derive(Debug, Clone, PartialEq)]
pub enum SpeechPoint {
    /// Word n, 1-based.
    Word(u32),
    /// The nth (1-based) word whose stripped, case-folded text is `text`.
    WordText { text: String, nth: u32 },
    /// Sentence n, 1-based.
    Sentence(u32),
    /// The word start (end, gap middle, sentence start) nearest `near`
    /// output seconds.
    Snap { to: SpeechSnap, near: f64 },
}

/// What a speech `snap` lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechSnap {
    Word,
    WordEnd,
    /// The middle of the nearest gap between two words: the safe cut.
    Gap,
    Sentence,
}

impl SpeechSnap {
    pub fn name(self) -> &'static str {
        match self {
            SpeechSnap::Word => "word",
            SpeechSnap::WordEnd => "wordEnd",
            SpeechSnap::Gap => "gap",
            SpeechSnap::Sentence => "sentence",
        }
    }

    pub fn parse(text: &str) -> Option<SpeechSnap> {
        Some(match text {
            "word" => SpeechSnap::Word,
            "wordEnd" => SpeechSnap::WordEnd,
            "gap" => SpeechSnap::Gap,
            "sentence" => SpeechSnap::Sentence,
            _ => return None,
        })
    }
}

/// Which edge of a word or sentence a value means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpeechEdge {
    Start,
    End,
}

/// What is added after the edge: seconds, or beats or bars on the scope's
/// beat clock — signed, so `{"beats": -0.5}` counts back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpeechOffset {
    Seconds(f64),
    Beats(f64),
    Bars(f64),
}

/// A time that points into a take: "word 12 of the intro".
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechTime {
    pub at: SpeechPoint,
    /// The take: a resource id, or the id of a layer that plays one. None:
    /// the scope's speech clock.
    pub of: Option<String>,
    pub edge: Option<SpeechEdge>,
    pub offset: Option<SpeechOffset>,
    /// Then onto the scope's beat grid.
    pub quantize: Option<crate::musical::SnapUnit>,
    /// The word an index is meant to be: followed (with a warning) when the
    /// index has moved.
    pub guard: Option<String>,
    /// Which play of a looping take, 1-based. None: the play the field's
    /// current number falls in, else the first — with a warning when the
    /// take plays more than once.
    pub play: Option<u32>,
}

const SPEECH_KEYS: &[&str] = &[
    "word", "sentence", "snap", "near", "of", "nth", "edge", "offset", "quantize", "text", "play",
];

/// Whether a time-field object is a speech value rather than a musical one.
pub fn is_speech_object(object: &Map<String, Value>) -> bool {
    object.contains_key("word")
        || object.contains_key("sentence")
        || object.contains_key("of")
        || object
            .get("snap")
            .and_then(Value::as_str)
            .is_some_and(|s| SpeechSnap::parse(s).is_some())
}

fn whole(value: &Value, key: &str) -> Result<u32, String> {
    match value.as_f64() {
        Some(n) if n.is_finite() && n >= 1.0 && n.fract() == 0.0 && n <= u32::MAX as f64 => {
            Ok(n as u32)
        }
        _ => Err(format!("\"{key}\" must be a whole number from 1")),
    }
}

impl SpeechTime {
    /// The strict decode: exactly one of `word` (a 1-based index or a word's
    /// text), `sentence`, or `snap` with `near`; `nth` only with a text
    /// `word`; `text` (the guard) only with an index; any other key refused
    /// by name.
    pub fn from_object(object: &Map<String, Value>) -> Result<SpeechTime, String> {
        if let Some(key) = object.keys().find(|k| !SPEECH_KEYS.contains(&k.as_str())) {
            return Err(format!("unknown key \"{key}\""));
        }
        let shape = "needs exactly one of \"word\", \"sentence\", or \"snap\" with \"near\"";
        let points = ["word", "sentence", "snap"]
            .iter()
            .filter(|k| object.contains_key(**k))
            .count();
        if points != 1 {
            return Err(shape.into());
        }
        let at = if let Some(word) = object.get("word") {
            if object.contains_key("near") {
                return Err(shape.into());
            }
            match word {
                Value::String(text) => {
                    if object.contains_key("text") {
                        return Err(
                            "\"text\" guards an index; a word given by its text needs none".into(),
                        );
                    }
                    let folded = fold_word(text);
                    if folded.is_empty() {
                        return Err("\"word\" names no word".into());
                    }
                    let nth = match object.get("nth") {
                        None => 1,
                        Some(n) => whole(n, "nth")?,
                    };
                    SpeechPoint::WordText {
                        text: text.clone(),
                        nth,
                    }
                }
                other => {
                    if object.contains_key("nth") {
                        return Err("\"nth\" goes with a word given by its text".into());
                    }
                    SpeechPoint::Word(whole(other, "word")?)
                }
            }
        } else if let Some(sentence) = object.get("sentence") {
            if object.contains_key("near")
                || object.contains_key("nth")
                || object.contains_key("text")
            {
                return Err(shape.into());
            }
            SpeechPoint::Sentence(whole(sentence, "sentence")?)
        } else {
            let to = object
                .get("snap")
                .and_then(Value::as_str)
                .and_then(SpeechSnap::parse)
                .ok_or("\"snap\" must be \"word\", \"wordEnd\", \"gap\" or \"sentence\"")?;
            let near = object
                .get("near")
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
                .ok_or(shape)?;
            if object.contains_key("nth") || object.contains_key("text") {
                return Err(shape.into());
            }
            SpeechPoint::Snap { to, near }
        };
        let of = match object.get("of") {
            None => None,
            Some(Value::String(id)) if !id.is_empty() => Some(id.clone()),
            Some(_) => return Err("\"of\" names a take: a resource or layer id".into()),
        };
        let edge = match object.get("edge").map(|e| e.as_str()) {
            None => None,
            Some(Some("start")) => Some(SpeechEdge::Start),
            Some(Some("end")) => Some(SpeechEdge::End),
            Some(_) => return Err("\"edge\" must be \"start\" or \"end\"".into()),
        };
        let offset = match object.get("offset") {
            None => None,
            Some(Value::Number(n)) => match n.as_f64() {
                Some(n) if n.is_finite() => Some(SpeechOffset::Seconds(n)),
                _ => return Err("\"offset\" must be a finite number".into()),
            },
            Some(Value::Object(o)) => {
                let finite = |v: &Value| v.as_f64().filter(|n| n.is_finite());
                match (o.len(), o.get("beats"), o.get("bars")) {
                    (1, Some(n), None) => Some(SpeechOffset::Beats(
                        finite(n).ok_or("offset: \"beats\" must be a finite number")?,
                    )),
                    (1, None, Some(n)) => Some(SpeechOffset::Bars(
                        finite(n).ok_or("offset: \"bars\" must be a finite number")?,
                    )),
                    _ => return Err("offset: {\"beats\": n} or {\"bars\": n}".into()),
                }
            }
            Some(_) => return Err("\"offset\" is seconds or {\"beats\": n}".into()),
        };
        let quantize = match object.get("quantize").map(|q| q.as_str()) {
            None => None,
            Some(Some(unit)) => Some(
                crate::musical::SnapUnit::parse(unit)
                    .ok_or("\"quantize\" must be \"beat\", \"downbeat\" or \"bar\"")?,
            ),
            Some(None) => {
                return Err("\"quantize\" must be \"beat\", \"downbeat\" or \"bar\"".into())
            }
        };
        let guard = match object.get("text") {
            None => None,
            Some(Value::String(t)) if matches!(at, SpeechPoint::Word(_)) => Some(t.clone()),
            Some(_) => {
                return Err(
                    "\"text\" guards a word index: {\"word\": 12, \"text\": \"Euclid\"}".into(),
                )
            }
        };
        let play = object.get("play").map(|v| whole(v, "play")).transpose()?;
        Ok(SpeechTime {
            at,
            of,
            edge,
            offset,
            quantize,
            guard,
            play,
        })
    }

    /// The canonical object (keys sorted, integers as integers).
    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        let number = |n: f64| -> Value {
            if n.fract() == 0.0 && n.abs() < 9.0e15 {
                Value::from(n as i64)
            } else {
                Value::from(n)
            }
        };
        match &self.at {
            SpeechPoint::Word(n) => {
                map.insert("word".into(), Value::from(*n));
            }
            SpeechPoint::WordText { text, nth } => {
                map.insert("word".into(), Value::from(text.clone()));
                if *nth != 1 {
                    map.insert("nth".into(), Value::from(*nth));
                }
            }
            SpeechPoint::Sentence(n) => {
                map.insert("sentence".into(), Value::from(*n));
            }
            SpeechPoint::Snap { to, near } => {
                map.insert("snap".into(), Value::from(to.name()));
                map.insert("near".into(), number(*near));
            }
        }
        if let Some(of) = &self.of {
            map.insert("of".into(), Value::from(of.clone()));
        }
        if let Some(edge) = self.edge {
            map.insert(
                "edge".into(),
                Value::from(match edge {
                    SpeechEdge::Start => "start",
                    SpeechEdge::End => "end",
                }),
            );
        }
        match self.offset {
            Some(SpeechOffset::Seconds(n)) => {
                map.insert("offset".into(), number(n));
            }
            Some(SpeechOffset::Beats(n)) => {
                map.insert("offset".into(), serde_json::json!({ "beats": number(n) }));
            }
            Some(SpeechOffset::Bars(n)) => {
                map.insert("offset".into(), serde_json::json!({ "bars": number(n) }));
            }
            None => {}
        }
        if let Some(q) = self.quantize {
            map.insert("quantize".into(), Value::from(q.name()));
        }
        if let Some(t) = &self.guard {
            map.insert("text".into(), Value::from(t.clone()));
        }
        if let Some(play) = self.play {
            map.insert("play".into(), Value::from(play));
        }
        Value::Object(map)
    }

    pub fn canonical_text(&self) -> String {
        self.to_value().to_string()
    }

    /// The core's own wording, before the take's words are known: "word 12
    /// of intro", "the end of sentence 2", "word “Euclid” (2nd)".
    pub fn label(&self) -> String {
        let point = match &self.at {
            SpeechPoint::Word(n) => format!("word {n}"),
            SpeechPoint::WordText { text, nth } if *nth == 1 => {
                format!("word \u{201C}{text}\u{201D}")
            }
            SpeechPoint::WordText { text, nth } => format!("word \u{201C}{text}\u{201D} ({nth}th)"),
            SpeechPoint::Sentence(n) => format!("sentence {n}"),
            SpeechPoint::Snap { to, near } => format!(
                "the {} nearest {near} s",
                match to {
                    SpeechSnap::Word => "word start",
                    SpeechSnap::WordEnd => "word end",
                    SpeechSnap::Gap => "gap",
                    SpeechSnap::Sentence => "sentence start",
                }
            ),
        };
        let mut out = match self.edge {
            Some(SpeechEdge::End) => format!("the end of {point}"),
            _ => point,
        };
        if let Some(of) = &self.of {
            out.push_str(&format!(" of {of}"));
        }
        if let Some(play) = self.play {
            out.push_str(&format!(" (play {play})"));
        }
        match self.offset {
            Some(SpeechOffset::Seconds(n)) if n != 0.0 => out.push_str(&format!(" {n:+} s")),
            Some(SpeechOffset::Beats(n)) => out.push_str(&format!(" {n:+} beats")),
            Some(SpeechOffset::Bars(n)) => out.push_str(&format!(" {n:+} bars")),
            _ => {}
        }
        if let Some(q) = self.quantize {
            out.push_str(&format!(", on the nearest {}", q.name()));
        }
        out
    }
}

impl schemars::JsonSchema for SpeechTime {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SpeechTime".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "properties": {
                "word": { "type": ["integer", "string"] },
                "nth": { "type": "integer", "minimum": 1 },
                "sentence": { "type": "integer", "minimum": 1 },
                "snap": { "type": "string", "enum": ["word", "wordEnd", "gap", "sentence"] },
                "near": { "type": "number" },
                "of": { "type": "string" },
                "edge": { "type": "string", "enum": ["start", "end"] },
                "offset": { "type": ["number", "object"] },
                "quantize": { "type": "string", "enum": ["beat", "downbeat", "bar"] },
                "text": { "type": "string" },
                "play": { "type": "integer", "minimum": 1 }
            },
            "additionalProperties": false
        })
    }
}

/// A word as speech values compare it: case-folded, outer punctuation off.
pub fn fold_word(text: &str) -> String {
    tokenize(text)
        .words
        .first()
        .map(|w| w.text.to_lowercase())
        .unwrap_or_default()
}

/// A word a `during` names: by index or by text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum WordRef {
    Index(u32),
    Text(String),
}

/// A layer that lasts while a span of a take is said: the span's start −
/// `lead` to its end + `hold` — `startTime` and `duration` together. Or,
/// with `layers`, while other layers play: from the first of them to start
/// to the last to end — a scene's still over its lines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct During {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<WordRef>,
    /// `[first, last]`, 1-based, inclusive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    /// Layer ids (the same scope's): the span runs from the earliest
    /// start among them to the latest end. Takes no word, words, sentence
    /// or of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<String>>,
    /// Seconds before the span (default 0); negative starts inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<f64>,
    /// Seconds after it (default 0); negative ends inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The take a scope's speech values count on when they name none: a layer
/// that plays it, or a resource placed at `startTime`. On
/// `compositionSettings`, a composition, or a layer (an override).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeechClock {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "resourceID"
    )]
    pub resource_id: Option<String>,
    /// Where the take's source second 0 sits (with `resourceID`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A caption reveal on a take's words: `{"of": "intro"}`, optionally pinned
/// to `words` (1-based, inclusive) or a `sentence`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RevealSync {
    /// The take: a resource id, or a layer that plays one. None: the
    /// scope's speech clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<[u32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A caption's word arrivals and ends in layer-local seconds, held on the
/// layer when the synced reveal it shows is shared (§7.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RevealTimes {
    pub times: Vec<f64>,
    pub ends: Vec<f64>,
}

/// Captions made from a narration (docs/SPEECH-SYNC.md §7.2), on the
/// layer that plays the take: one caption layer per sentence (or phrase),
/// split when longer than `maxWords` or `maxSeconds`, each revealed on its
/// words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpeechCaptions {
    /// `sentence` (default) or `phrase` (split at every comma first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_words: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_seconds: Option<f64>,
    /// Seconds a caption appears before its first word (default 0.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<f64>,
    /// Seconds it stays after its last word (default 0.25), never past the
    /// next caption's start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<f64>,
    /// The reveal each caption carries; its `sync` is filled in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reveal: Option<crate::TextReveal>,
    /// The caption style each carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<crate::SubtitleStyle>,
    /// Pieces a person deleted: not made again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<Vec<u32>>,
    /// How many pieces the last expansion made — the app form only, so a
    /// save can tell a deleted caption from one never made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<u32>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Whether the project needs the speech reader (rung 50): a speech value a
/// save keeps, a `during`, a reveal `sync` or `captions` — an older reader
/// would render a different film.
pub fn needs_speech_reader(meta: &crate::ProjectMetadata) -> bool {
    let holds_speech = |specs: &Option<crate::musical::TimeSpecs>,
                        number: &dyn Fn(&str) -> Option<f64>| {
        specs
            .iter()
            .flatten()
            .any(|(key, entry)| entry.speech().is_some() && entry.holds(number(key)))
    };
    let synced = |style: &Option<crate::SubtitleStyle>| {
        style
            .as_ref()
            .and_then(|s| s.reveal.as_ref())
            .is_some_and(|r| r.sync.is_some())
    };
    // A generator firing on words, a range of them, a sequence entry until
    // one or per sentence.
    let speech_value = |v: &Option<Value>| {
        v.as_ref().and_then(Value::as_object).is_some_and(|o| {
            o.contains_key("words") || o.contains_key("sentences") || o.contains_key("sentence")
        })
    };
    let fires = |on: &Option<Value>, every: &Option<Value>, range: &Option<Value>| {
        speech_value(on) || speech_value(every) || speech_value(range)
    };
    let list = |field: &Option<crate::musical::OneOrMany<crate::musical::Pulse>>| match field {
        None => Vec::new(),
        Some(crate::musical::OneOrMany::One(one)) => vec![one.clone()],
        Some(crate::musical::OneOrMany::Many(many)) => many.clone(),
    };
    let shakes = |field: &Option<crate::musical::OneOrMany<crate::musical::Shake>>| match field {
        None => Vec::new(),
        Some(crate::musical::OneOrMany::One(one)) => vec![one.clone()],
        Some(crate::musical::OneOrMany::Many(many)) => many.clone(),
    };
    let sequenced = |seq: &Option<Vec<crate::musical::SequenceEntry>>| {
        seq.iter()
            .flatten()
            .any(|e| e.until.is_some() || e.per.is_some())
    };
    let flashes = match &meta.composition_settings.flash {
        None => Vec::new(),
        Some(crate::musical::OneOrMany::One(one)) => vec![one.clone()],
        Some(crate::musical::OneOrMany::Many(many)) => many.clone(),
    };
    flashes.iter().any(|f| fires(&f.on, &f.every, &f.range))
        || sequenced(&meta.composition_settings.sequence)
        || meta
            .resources
            .iter()
            .flatten()
            .filter_map(|r| r.composition.as_ref())
            .any(|c| sequenced(&c.sequence))
        || crate::nesting::all_layers(meta).iter().any(|layer| {
            list(&layer.pulse)
                .iter()
                .any(|p| fires(&p.on, &p.every, &p.range))
                || shakes(&layer.shake)
                    .iter()
                    .any(|p| fires(&p.on, &p.every, &p.range))
        })
        || meta
            .composition_settings
            .subtitle_reveal
            .as_ref()
            .is_some_and(|r| r.sync.is_some())
        || meta
            .resources
            .iter()
            .flatten()
            .any(|r| synced(&r.caption_style))
        || crate::nesting::all_layers(meta).iter().any(|layer| {
            layer.during.is_some()
                || layer.captions.is_some()
                || synced(&layer.caption_style)
                || holds_speech(&layer.time_specs, &|k| {
                    crate::musical::layer_number(layer, k)
                })
                || layer.keyframes.iter().any(|k| {
                    holds_speech(&k.time_specs, &|key| {
                        crate::musical::keyframe_number(k, key)
                    })
                })
        })
}

#[cfg(test)]
mod tests {
    /// The request in words: style, length (never for the 30 s clip), the
    /// language sung in or that there are no vocals, then the lyrics.
    #[test]
    fn lyria_line_stamps_are_read_and_empty_ones_ignored() {
        let sung = "[[A0]]\n[[B1]]\n[2.7:] Salt on the window,\n[5.5:] Out to the headland.\n[[C3]]\n[24.5:] Oh, Uranus";
        let lines = stamped_lines(sung);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], (2.7, "Salt on the window,".to_string()));
        assert_eq!(lines[2].0, 24.5);
        // The empty form a take sometimes has: no timing at all.
        assert!(stamped_lines("[:] Out in the hot sun\n[:] Two little feet").is_empty());
        // One stamp is not a timing; stamps that fall back are not either.
        assert!(stamped_lines("[2.0:] One line").is_empty());
        assert!(stamped_lines("[5.0:] a\n[3.0:] b").is_empty());
        assert!(stamped_lines("[Chorus]\nplain lyrics").is_empty());
    }

    #[test]
    fn a_song_is_timed_by_its_sung_words_not_its_directions() {
        let lyrics =
            "[Verse]\nShoot it once, post it everywhere\n\n[Chorus 2]\nPromoShot (oh-oh): go\n\
                      [0:20 - 0:30] Outro:\nVerse 1:\nLast line";
        assert_eq!(
            sung_words(lyrics),
            "Shoot it once, post it everywhere\nPromoShot (oh-oh): go\nLast line"
        );
    }

    #[test]
    fn a_song_request_is_sentences_lyria_reads() {
        let speech = serde_json::json!({ "text": " [Verse]\nla ", "style": "folk",
                                         "seconds": 29.6 });
        assert_eq!(
            song_request(&speech, SONG_MODEL, Some("fr")).unwrap(),
            "folk\nLength: about 30 seconds.\nVocals sung in French.\n\nLyrics:\n[Verse]\nla"
        );
        assert_eq!(
            song_request(&speech, SONG_CLIP_MODEL, None).unwrap(),
            "folk\n\nLyrics:\n[Verse]\nla"
        );
        let bare = serde_json::json!({ "style": "drone" });
        assert_eq!(
            song_request(&bare, SONG_MODEL, Some("fr")).unwrap(),
            "drone\nInstrumental only, no vocals."
        );
        assert_eq!(
            song_request(&serde_json::json!({ "text": " " }), SONG_MODEL, None),
            None
        );
        assert!(is_song("lyria") && !is_song("google"));
    }

    use super::*;

    fn words(script: &str) -> Vec<String> {
        tokenize(script).words.into_iter().map(|w| w.text).collect()
    }

    fn slice(script: &str, span: [u32; 2]) -> String {
        script
            .chars()
            .skip(span[0] as usize)
            .take((span[1] - span[0]) as usize)
            .collect()
    }

    #[test]
    fn the_designs_example_cuts_as_it_says() {
        let script = "Meet Euclid. Geometry, proved step by step.";
        let t = tokenize(script);
        assert_eq!(
            words(script),
            ["Meet", "Euclid", "Geometry", "proved", "step", "by", "step"]
        );
        assert_eq!(t.words[0].chars, [0, 4]);
        assert_eq!(t.words[1].chars, [5, 11]);
        assert_eq!(t.words[2].chars, [13, 21]);
        assert_eq!(t.sentences.len(), 2);
        assert_eq!(t.sentences[0].words, [0, 1]);
        assert_eq!(t.sentences[0].chars, [0, 12]);
        assert_eq!(t.sentences[1].words, [2, 6]);
        assert_eq!(t.sentences[1].chars, [13, 43]);
        assert_eq!(t.units.len(), 7);
    }

    /// Margins go, inner apostrophes and hyphens stay, a token of
    /// punctuation alone is a unit but no word.
    #[test]
    fn margins_strip_and_punctuation_alone_is_no_word() {
        assert_eq!(
            words("“Don't” — step-by-step (really)… & more!"),
            ["Don't", "step-by-step", "really", "more"]
        );
        let t = tokenize("Wait — what?");
        assert_eq!(t.units.len(), 3);
        assert_eq!(t.words.len(), 2);
        assert_eq!(t.words[1].unit, 2);
    }

    /// `chars` count Unicode scalars: what ElevenLabs' `characters` and
    /// Swift's `unicodeScalars` count — an emoji is one, a combining mark
    /// one more, a stressed Cyrillic vowel two.
    #[test]
    fn chars_are_scalar_offsets() {
        let script = "🎉 Café nai\u{0308}ve — стои\u{0301}т дёшево.";
        let t = tokenize(script);
        let texts: Vec<&str> = t.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, ["Café", "nai\u{0308}ve", "стои\u{0301}т", "дёшево"]);
        // The emoji is a unit (a caption reveals it) but has no letter.
        assert_eq!(t.units[0], [0, 1]);
        for w in &t.words {
            assert_eq!(slice(script, w.chars), w.text, "{w:?}");
        }
        assert_eq!(t.words[0].chars, [2, 6]);
        assert_eq!(t.words[1].chars, [7, 13]); // n a i ̈ v e: six scalars
        assert_eq!(t.words[2].chars, [16, 22]); // с т о и ́ т
    }

    #[test]
    fn sentences_skip_abbreviations_and_decimals() {
        let t = tokenize("Dr. Smith paid $3.50, e.g. less. Really?! \"Yes.\" Then\n\nnew para");
        let spans: Vec<[u32; 2]> = t.sentences.iter().map(|s| s.words).collect();
        let texts: Vec<String> = t.words.iter().map(|w| w.text.clone()).collect();
        assert_eq!(
            texts,
            [
                "Dr", "Smith", "paid", "$3.50", "e.g", "less", "Really", "Yes", "Then", "new",
                "para"
            ]
        );
        assert_eq!(spans, [[0, 5], [6, 6], [7, 7], [8, 8], [9, 10]]);
        // An ellipsis inside a word ends nothing; one before a space does.
        assert_eq!(tokenize("wait…what").sentences.len(), 1);
        assert_eq!(tokenize("wait… what").sentences.len(), 2);
        // A version number is no sentence end either, nor a point the next
        // word leans on.
        assert_eq!(tokenize("Version 3.2 ships.").sentences.len(), 1);
        assert_eq!(tokenize("It costs .5 dollars.").sentences.len(), 1);
    }

    #[test]
    fn ssml_words_come_from_text_nodes() {
        let script = r#"<speak>Hello <emphasis level="strong">world</emphasis>! It costs <say-as interpret-as="cardinal">12</say-as> &amp; more.<break time="1s"/>Done.</speak>"#;
        let t = tokenize(script);
        assert!(t.ssml);
        let texts: Vec<&str> = t.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(
            texts,
            ["Hello", "world", "It", "costs", "12", "more", "Done"]
        );
        for w in &t.words {
            assert_eq!(slice(script, w.chars), w.text, "chars index the raw SSML");
        }
        let twelve = &t.words[4];
        let say_as = script.find("<say-as").unwrap() as u32;
        assert_eq!(twelve.atomic, Some(say_as));
        assert!(t.words[1].atomic.is_none(), "emphasis is not atomic");
        assert_eq!(t.sentences.len(), 3);
        // An entity is one character of a word.
        let amp = tokenize("<speak>R&amp;D works</speak>");
        assert_eq!(amp.words[0].text, "R&D");
        assert_eq!(amp.words[0].chars, [7, 14]);
    }

    fn texts(script: &str) -> Vec<String> {
        tokenize(script).words.into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn scripts_without_spaces_have_words() {
        let t = tokenize("你好。世界！ OK");
        assert_eq!(texts("你好。世界！ OK"), ["你好", "世界", "OK"]);
        assert_eq!(t.sentences.len(), 3);
        assert_eq!(t.units.len(), 3, "a unit per word, with what closes it");
        assert_eq!(unit_texts("你好。世界！ OK"), ["你好。", "世界！", "OK"]);

        assert_eq!(texts("東京のチーム"), ["東京", "の", "チーム"]);
        // A loanword no dictionary has stays whole beside the word after it.
        assert_eq!(texts("แดชบอร์ดใหม่"), ["แดชบอร์ด", "ใหม่"]);
        // Other scripts in the run keep their own word, and an opening mark
        // goes with the word it opens.
        assert_eq!(texts("iPadで見る"), ["iPad", "で", "見る"]);
        assert_eq!(
            unit_texts("今日は「東京」へ"),
            ["今日", "は", "「東京」", "へ"]
        );
        // The repeat mark and the long vowel stay in their words.
        assert_eq!(texts("人々とコーヒー"), ["人々", "と", "コーヒー"]);
    }

    #[test]
    fn a_word_is_where_the_script_says_it_is() {
        let script = "東京のチーム";
        let t = tokenize(script);
        let chars: Vec<char> = script.chars().collect();
        for word in &t.words {
            let said: String = chars[word.chars[0] as usize..word.chars[1] as usize]
                .iter()
                .collect();
            assert_eq!(said, word.text);
        }
    }

    #[test]
    fn spaced_scripts_are_cut_as_they_were() {
        let t = tokenize("Well-known names, e.g. R&D: 3.5 percent.");
        assert_eq!(t.units.len(), 6);
        assert_eq!(t.words.len(), 6);
        assert_eq!(unit_texts("one, two (three)"), ["one,", "two", "(three)"]);
        assert_eq!(
            tokenize("안녕하세요 세계").words.len(),
            2,
            "Hangul has spaces"
        );
    }

    #[test]
    fn scripts_end_sentences_with_their_own_marks() {
        assert_eq!(tokenize("هل أنت هنا؟ نعم").sentences.len(), 2);
        assert_eq!(tokenize("नमस्ते। आप कैसे हैं").sentences.len(), 2);
    }

    /// A record from when a script's characters were its words: its times
    /// stay, on the words the script has now, with nothing bought or aligned.
    #[test]
    fn a_record_of_the_old_words_is_regrouped() {
        let script = "東京の。チーム";
        let chars: Vec<char> = script.chars().collect();
        let word = |at: usize, start: f64| Word {
            text: chars[at].to_string(),
            start,
            end: start + 0.5,
            chars: [at as u32, at as u32 + 1],
            confidence: None,
            interpolated: false,
            prominence: None,
            pieces: None,
        };
        let old = vec![
            word(0, 0.0),
            word(1, 0.5),
            word(2, 1.0),
            word(4, 2.0),
            word(5, 2.5),
            word(6, 3.0),
        ];
        let record = TakeTiming {
            timing_version: TIMING_VERSION,
            audio: Default::default(),
            script: script.into(),
            script_hash: script_hash(script),
            duration: 4.0,
            source: TimingSource::Provider("x".into()),
            estimated: false,
            confidence: 1.0,
            words: old,
            sentences: Vec::new(),
            aligner_version: None,
            extra: Default::default(),
        };
        let now = regrouped(record.clone());
        let got: Vec<(&str, f64, f64)> = now
            .words
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end))
            .collect();
        assert_eq!(
            got,
            [("東京", 0.0, 1.0), ("の", 1.0, 1.5), ("チーム", 2.0, 3.5)]
        );
        assert_eq!(now.sentences.len(), 2);
        assert_eq!(now.sentences[1].start, 2.0);
        assert_eq!(now.source, record.source, "still the provider's");
        assert_eq!(regrouped(now.clone()), now, "and only once");
    }

    #[test]
    fn the_script_hash_is_eight_hex_of_sha256() {
        assert_eq!(script_hash(""), "e3b0c442");
        assert_eq!(script_hash("abc"), "ba7816bf");
    }

    /// `play` picks a looping take's play: a whole number from 1, kept by
    /// the canonical form and named by the label.
    #[test]
    fn a_play_is_strict_and_canonical() {
        let parse = |v: serde_json::Value| SpeechTime::from_object(v.as_object().unwrap());
        let value = parse(serde_json::json!({"word": 4, "of": "intro", "play": 2})).unwrap();
        assert_eq!(value.play, Some(2));
        assert_eq!(
            value.canonical_text(),
            r#"{"of":"intro","play":2,"word":4}"#
        );
        assert_eq!(value.label(), "word 4 of intro (play 2)");
        for bad in [0.0, 2.5, -1.0] {
            assert!(
                parse(serde_json::json!({"word": 4, "play": bad})).is_err(),
                "{bad}"
            );
        }
        assert!(parse(serde_json::json!({"word": 4, "play": "2"})).is_err());
        assert_eq!(parse(serde_json::json!({"word": 4})).unwrap().play, None);
    }

    #[test]
    fn sources_round_trip_as_text() {
        for text in [
            "provider:elevenlabs",
            "local:kokoro-en-q8/af_heart",
            "aligned",
            "transcribed:openai",
            "estimate",
            "future:thing",
        ] {
            let source = TimingSource::parse(text);
            assert_eq!(source.as_text(), text);
            let json = serde_json::to_string(&source).unwrap();
            assert_eq!(serde_json::from_str::<TimingSource>(&json).unwrap(), source);
        }
        assert_eq!(TimingSource::parse("aligned"), TimingSource::Aligned);
        assert_eq!(TimingSource::parse("estimate"), TimingSource::Estimate);
        assert_eq!(
            TimingSource::parse("provider:google"),
            TimingSource::Provider("google".into())
        );
        assert!(TimingSource::parse("provider:google").is_authoritative());
        assert!(!TimingSource::Aligned.is_authoritative());
    }

    fn record(script: &str) -> TakeTiming {
        let t = tokenize(script);
        let words: Vec<Word> = t
            .words
            .iter()
            .enumerate()
            .map(|(i, w)| Word {
                text: w.text.clone(),
                start: i as f64,
                end: i as f64 + 0.5,
                chars: w.chars,
                confidence: None,
                interpolated: false,
                prominence: None,
                pieces: None,
            })
            .collect();
        TakeTiming {
            timing_version: TIMING_VERSION,
            audio: MediaSource::default(),
            script: script.into(),
            script_hash: script_hash(script),
            duration: 10.0,
            source: TimingSource::Aligned,
            estimated: false,
            confidence: 0.7,
            sentences: sentences_of(&t, &words),
            words,
            aligner_version: Some(1),
            extra: Map::new(),
        }
    }

    #[test]
    fn fixes_move_the_named_edges_and_say_what_they_ignore() {
        let mut timing = record("One two. Three four.");
        let fixes: Vec<WordFix> = serde_json::from_value(serde_json::json!([
            {"word": 2, "end": 1.8},
            {"word": 3, "start": 2.2, "scriptHash": script_hash("One two. Three four.")},
            {"word": 4, "start": 9.0, "scriptHash": "deadbeef"},
            {"word": 9, "start": 1.0},
            {"word": 1, "start": 2.0, "end": 1.0}
        ]))
        .unwrap();
        let notes = apply_fixes(&mut timing, &fixes);
        assert_eq!(timing.words[1].end, 1.8);
        assert_eq!(timing.words[2].start, 2.2);
        assert_eq!(timing.words[2].confidence, Some(1.0));
        assert_eq!(timing.words[3].start, 3.0, "a fix for another script");
        assert_eq!(timing.sentences[0].end, 1.8);
        assert_eq!(timing.sentences[1].start, 2.2);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].contains("another script"));
        assert!(notes[1].contains("the take has 4"));
    }

    /// The record round-trips, keeping what a newer writer added.
    #[test]
    fn the_record_round_trips_with_unknown_keys() {
        let mut timing = record("Hello there.");
        timing.words[0].interpolated = true;
        timing
            .extra
            .insert("audioOffset".into(), serde_json::json!(0.025));
        let text = serde_json::to_string(&timing).unwrap();
        assert!(text.contains("\"timingVersion\":1"));
        assert!(text.contains("\"interpolated\":true"));
        assert!(!text.contains("prominence"));
        let back: TakeTiming = serde_json::from_str(&text).unwrap();
        assert_eq!(back, timing);
    }
}
