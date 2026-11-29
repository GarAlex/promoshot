//! Narration, shared by the headless server and (over the FFI) the apps:
//! the providers spoken to, the receipt that keeps unchanged text from
//! being bought twice, the stress spellings converted at the wire, the
//! voice rosters — and where the PERSON'S OWN key comes from.
//!
//! Keys: the OS keyring first (macOS Keychain, the Secret Service on
//! Linux, the Credential Manager on Windows — service `promoshot`, one
//! entry per provider), then a secrets file (`OPENAI_API_KEY_FILE`, else
//! `/run/secrets/OPENAI_API_KEY`) for a container or a CI box that has
//! no keyring — never an environment variable holding the key. A key
//! travels in a request header, never a URL; nothing here stores or logs
//! one. Without a key a narration gets a silent placeholder of its
//! estimated length ([`placehold`], [`estimate`]): marked, receipt-less,
//! voiced by the next walk with a key; a recorded file dropped into
//! Resources/ is the other honest route.

use serde_json::{json, Value};
use std::path::Path;

pub mod estimate;
pub mod gemini;
pub mod keys;
#[cfg(feature = "local")]
pub mod local;
pub mod song;
pub mod stress;
pub mod timing;
pub mod transcribe;
pub mod translate;
pub mod voices;

pub use estimate::{
    calibration, estimate, estimate_words, silent_mp3, silent_mp3_seconds, voice_language,
    word_weights, Estimate, WordWeight,
};
pub use keys::{
    secrets_path, FixedKeys, KeySource, KeyStatus, KeyStore, SystemKeys, PROVIDERS, SECRETS,
    SERVICE,
};
pub use promo_model::speech::{
    is_song, language_name, song_request, SONG_CLIP_MODEL, SONG_MODEL, SONG_PROVIDER,
};
pub use stress::{google_input, marking_stress, marking_stress_mapped};
pub use timing::{google_ssml_marked, google_supports_marks, Spoken, Take};
pub use voices::{roster_needs_key, voices_with_key, Voice};

pub use promo_model::speech::fingerprint;

/// The keyless provider: voices synthesized on this machine by local-tts
/// (the `local` feature). Its takes are WAV.
pub const LOCAL: &str = "local";

/// The voice a `local` script gets when it names none.
pub const LOCAL_DEFAULT_VOICE: &str = "kokoro-en-q8/af_heart";

/// Does this provider need the person's key? Only `local` does not.
pub fn is_keyless(provider: &str) -> bool {
    provider == LOCAL
}

/// Why a `local` voice cannot be spoken by this build on this machine, or
/// None when it can.
pub fn local_unavailable(voice: &str) -> Option<String> {
    #[cfg(feature = "local")]
    {
        local::unavailable(voice)
    }
    #[cfg(not(feature = "local"))]
    {
        let _ = voice;
        Some(LOCAL_UNBUILT.into())
    }
}

#[cfg(not(feature = "local"))]
pub(crate) const LOCAL_UNBUILT: &str =
    "this build has no local voices (promo-speech was built without its `local` feature)";

/// One local take as WAV bytes, reading the project's extra pronunciations.
pub fn synthesize_local(
    voice: &str,
    text: &str,
    lexicon: Option<&Path>,
) -> Result<Vec<u8>, String> {
    #[cfg(feature = "local")]
    {
        local::synthesize(voice, text, lexicon)
    }
    #[cfg(not(feature = "local"))]
    {
        let _ = (voice, text, lexicon);
        Err(LOCAL_UNBUILT.into())
    }
}

/// One local take with the words its voice said and when (Kokoro, Kitten:
/// their own duration predictors), mapped onto the script later like any
/// source's (`timing::record`): source `local:<voice>`, confidence 0.97 —
/// the predictor's frames are 25 ms and coarticulation blurs the edges.
pub fn synthesize_local_timed(
    voice: &str,
    text: &str,
    lexicon: Option<&Path>,
) -> Result<Take, String> {
    #[cfg(feature = "local")]
    {
        let (audio, words) = local::synthesize_timed(voice, text, lexicon)?;
        Ok(Take {
            audio,
            spoken: words.filter(|w| !w.is_empty()).map(|words| Spoken {
                words: words
                    .into_iter()
                    .map(|w| promo_model::speech::SpokenWord {
                        text: w.text,
                        start: promo_model::speech::round_us(w.start),
                        end: Some(promo_model::speech::round_us(w.end)),
                        chars: None,
                    })
                    .collect(),
                source: promo_model::speech::TimingSource::Local(voice.to_string()),
                confidence: 0.97,
                against: text.to_string(),
            }),
            sung: None,
            note: None,
        })
    }
    #[cfg(not(feature = "local"))]
    {
        let _ = (voice, text, lexicon);
        Err(LOCAL_UNBUILT.into())
    }
}

/// A word a local take guessed: as written, its ARPAbet (a ready
/// pronunciations.dict line), how, and whether the guesser was unsure —
/// unsure guesses are wrong most of the time and worth checking by ear.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalGuess {
    pub word: String,
    pub arpabet: String,
    pub method: &'static str,
    pub unsure: bool,
}

/// Names the dictionary lacked that local takes guessed since the last
/// call: (word as written, ARPAbet, method). Empty without local voices.
pub fn take_local_guesses() -> Vec<LocalGuess> {
    #[cfg(feature = "local")]
    {
        local::take_guesses()
    }
    #[cfg(not(feature = "local"))]
    {
        Vec::new()
    }
}

/// Something that turns words into audio bytes for a provider and voice.
pub trait Synth {
    fn synthesize(&self, provider: &str, voice: &str, text: &str) -> Result<Vec<u8>, String>;

    /// The take with the words it said, when the provider says when
    /// (docs/SPEECH-SYNC.md §2). A synth that cannot tell answers the
    /// audio alone, and its take is aligned later.
    fn synthesize_timed(&self, provider: &str, voice: &str, text: &str) -> Result<Take, String> {
        self.synthesize(provider, voice, text).map(|audio| Take {
            audio,
            ..Take::default()
        })
    }

    /// One Gemini request: a run of dialogue lines in up to two voices,
    /// answered as one take ([`gemini::Request`]).
    fn speak_run(&self, request: &gemini::Request) -> Result<gemini::Pcm, String> {
        let _ = request;
        Err("this host does not voice Gemini dialogues".into())
    }
}

/// The live providers, spending the key a [`KeyStore`] answers with.
pub struct LiveSynth<K: KeyStore> {
    pub keys: K,
}

impl<K: KeyStore> Synth for LiveSynth<K> {
    fn synthesize(&self, provider: &str, voice: &str, text: &str) -> Result<Vec<u8>, String> {
        if is_keyless(provider) {
            return synthesize_local(voice, text, None);
        }
        let (key, _) = self
            .keys
            .key(provider)
            .ok_or_else(|| keys::missing_key_message(provider))?;
        synthesize_with_key(provider, voice, text, &key)
    }

    fn synthesize_timed(&self, provider: &str, voice: &str, text: &str) -> Result<Take, String> {
        if is_keyless(provider) {
            return synthesize_local_timed(voice, text, None);
        }
        let (key, _) = self
            .keys
            .key(provider)
            .ok_or_else(|| keys::missing_key_message(provider))?;
        synthesize_with_key_timed(provider, voice, text, &key)
    }

    fn speak_run(&self, request: &gemini::Request) -> Result<gemini::Pcm, String> {
        let (key, _) = self
            .keys
            .key(gemini::PROVIDER)
            .ok_or_else(|| keys::missing_key_message(gemini::PROVIDER))?;
        gemini::speak(request, &key)
    }
}

/// One synthesis with an explicit key — the client itself, for a host
/// that keeps its own key store (the apps, over the FFI). Stress
/// spellings are converted here, at the wire, so the script stays what
/// the author typed and the receipt with it. The bytes are
/// [`synthesize_with_key_timed`]'s: the same request.
pub fn synthesize_with_key(
    provider: &str,
    voice: &str,
    text: &str,
    key: &str,
) -> Result<Vec<u8>, String> {
    synthesize_with_key_timed(provider, voice, text, key).map(|take| take.audio)
}

/// One synthesis with an explicit key, and the words it said when the
/// provider reports them in the same answer (docs/SPEECH-SYNC.md §2):
/// ElevenLabs through `/with-timestamps` (per character); Google through
/// `v1beta1` with a `<mark>` before each word, for the voice families that
/// take marks ([`google_supports_marks`]) — Chirp, Journey and Gemini
/// voices are asked as before and their takes aligned later, as OpenAI's
/// are. Timing adds no request and no charge beyond the marks' characters.
pub fn synthesize_with_key_timed(
    provider: &str,
    voice: &str,
    text: &str,
    key: &str,
) -> Result<Take, String> {
    let sent = marking_stress(text);
    match provider {
        "openai" => post_bytes(
            "https://api.openai.com/v1/audio/speech",
            &[("Authorization", &format!("Bearer {key}"))],
            &json!({
                "model": "gpt-4o-mini-tts", "input": sent,
                "voice": voice, "response_format": "mp3",
            }),
        )
        .map(|audio| Take {
            audio,
            ..Take::default()
        }),
        "elevenlabs" => {
            let url = format!(
                "https://api.elevenlabs.io/v1/text-to-speech/{voice}/with-timestamps?output_format=mp3_44100_128"
            );
            let answer = post_bytes(
                &url,
                &[("xi-api-key", key)],
                &json!({ "text": sent, "model_id": "eleven_multilingual_v2" }),
            )?;
            let parsed: Value = serde_json::from_slice(&answer).map_err(|e| e.to_string())?;
            timing::elevenlabs_take(text, &parsed)
        }
        "google" => {
            let mut spoken = json!({
                "languageCode": google_locale(voice),
                "name": google_voice_name(voice),
            });
            if let Some(model) = google_model(voice) {
                spoken["modelName"] = json!(model);
            }
            if google_supports_marks(voice) {
                let (ssml, marks) = google_ssml_marked(text);
                // PCM, not MP3: the marks are on the synthesizer's sample
                // timeline, and Google's MP3 has no gapless header, so its
                // encoder delay (~46 ms at 24 kHz, 22 of it left in by
                // AVFoundation) would put the voice that much after them.
                let body = json!({
                    "input": { "ssml": ssml },
                    "voice": spoken,
                    "audioConfig": { "audioEncoding": GOOGLE_MARKED_ENCODING },
                    "enableTimePointing": ["SSML_MARK"],
                });
                match post_bytes(
                    "https://texttospeech.googleapis.com/v1beta1/text:synthesize",
                    &[("X-Goog-Api-Key", key)],
                    &body,
                ) {
                    Ok(answer) => {
                        let parsed: Value =
                            serde_json::from_slice(&answer).map_err(|e| e.to_string())?;
                        return timing::google_take(text, &parsed, &marks);
                    }
                    // A refusal that names the marks or the SSML: once more
                    // as the plain request (a refused request is not billed).
                    Err(e) if timing::google_refused_marks(&e) => {
                        // Still PCM: the take is named .wav before it is asked for.
                        let mut take = google_plain(text, &spoken, key, GOOGLE_MARKED_ENCODING)?;
                        take.note = Some(format!(
                            "Google refused the marked request ({}) — the take will be aligned",
                            e.chars().take(160).collect::<String>()
                        ));
                        return Ok(take);
                    }
                    Err(e) => return Err(e),
                }
            }
            google_plain(text, &spoken, key, "MP3")
        }
        SONG_PROVIDER => song::generate(voice, text, key),
        // One line alone (a host voicing line by line): a one-line request,
        // its silence trimmed like a dialogue's lines.
        gemini::PROVIDER => {
            let request = gemini::Request {
                model: gemini::MODEL.into(),
                style: None,
                lines: vec![gemini::Line {
                    speaker: voice.into(),
                    voice: voice.into(),
                    text: sent,
                }],
            };
            let pcm = gemini::speak(&request, key)?;
            let cut = gemini::split(&pcm, &[1.0])?;
            Ok(Take {
                audio: gemini::wav(&gemini::excerpt(&pcm, &cut[0])),
                ..Take::default()
            })
        }
        other => Err(format!(
            "provider `{other}` — openai, elevenlabs, google, gemini or lyria"
        )),
    }
}

/// What a marked Google request asks for: `LINEAR16`, a WAV.
const GOOGLE_MARKED_ENCODING: &str = "LINEAR16";

/// The file extension a take from `provider` in `voice` is written under:
/// what the provider sends. WAV from a local voice and from Google's
/// marked voices (their word marks need the PCM, [`timing::google_take`]),
/// MP3 from the others.
pub fn take_extension(provider: &str, voice: &str) -> &'static str {
    if is_keyless(provider)
        || provider == gemini::PROVIDER
        || (provider == "google" && google_supports_marks(voice))
    {
        "wav"
    } else {
        "mp3"
    }
}

/// Google's untimed request: `v1`, the text (or the script's own SSML),
/// in `encoding` (`MP3`, or `LINEAR16` for a voice whose take is a WAV).
fn google_plain(text: &str, voice: &Value, key: &str, encoding: &str) -> Result<Take, String> {
    let body = json!({
        "input": google_input(text),
        "voice": voice,
        "audioConfig": { "audioEncoding": encoding },
    });
    let answer = post_bytes(
        "https://texttospeech.googleapis.com/v1/text:synthesize",
        &[("X-Goog-Api-Key", key)],
        &body,
    )?;
    let parsed: Value = serde_json::from_slice(&answer).map_err(|e| e.to_string())?;
    let base64 = parsed
        .get("audioContent")
        .and_then(Value::as_str)
        .ok_or("Google returned no audio content")?;
    Ok(Take {
        audio: base64_decode(base64)?,
        ..Take::default()
    })
}

/// The `languageCode` a Google voice is asked for in.
///
/// Google's classic voices carry their locale in the name —
/// `en-US-Neural2-A`, `fr-FR-Wavenet-B` — and the first two segments are
/// it. Its Gemini voices are named alone (`Achernar`, `Kore`): they
/// speak any language, and the request still has to name one. Taking
/// "the first two segments" of a bare name handed the voice name over
/// as the language, which Google refuses ("Requested language code
/// 'Achernar' is not supported for Gemini voices"). A name with no
/// locale prefix is asked for in `en-US`, the roster's own default. A
/// voice may also state its locale explicitly as `Achernar@de-DE`.
pub fn google_locale(voice: &str) -> String {
    if let Some((_, locale)) = voice.split_once('@') {
        return locale.to_string();
    }
    let parts: Vec<&str> = voice.split('-').collect();
    let looks_like_locale = parts.len() >= 3
        && (2..=3).contains(&parts[0].len())
        && parts[0].chars().all(|c| c.is_ascii_lowercase())
        && (2..=3).contains(&parts[1].len())
        && parts[1]
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if looks_like_locale {
        format!("{}-{}", parts[0], parts[1])
    } else {
        "en-US".to_string()
    }
}

/// The model a Google voice is spoken by, where one has to be named.
///
/// A Gemini voice — one named alone, with no locale prefix — is served
/// by a Gemini TTS model and Google refuses the request without one
/// ("This voice requires a model name to be specified"). The classic
/// voices carry their model in the name (`Neural2`, `Wavenet`) and take
/// none. Flash is the one named here: the same voices as Pro, a fraction
/// of the price, and the difference is not what a narration track shows.
pub fn google_model(voice: &str) -> Option<&'static str> {
    let name = google_voice_name(voice);
    (google_locale(name) == "en-US" && !name.contains('-')).then_some("gemini-2.5-flash-tts")
}

/// The voice NAME Google is sent: the id with any explicit locale
/// suffix removed.
pub fn google_voice_name(voice: &str) -> &str {
    voice.split_once('@').map_or(voice, |(name, _)| name)
}

/// POSTs JSON, answers the body bytes. The error names the endpoint and
/// the provider's answer — never the request, which carried the key.
pub(crate) fn post_bytes(
    url: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> Result<Vec<u8>, String> {
    let mut request = promo_net::agent().post(url);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    let response = request
        .set("Content-Type", "application/json")
        .send_string(&body.to_string())
        .map_err(|e| match e {
            ureq::Error::Status(code, response) => format!(
                "{url} answered {code}: {}",
                response.into_string().unwrap_or_default()
            ),
            other => other.to_string(),
        })?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut response.into_reader(), &mut bytes)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}

/// GETs JSON with headers, answers the parsed body.
pub(crate) fn get_json(url: &str, headers: &[(&str, &str)]) -> Result<Value, String> {
    let mut request = promo_net::agent().get(url);
    for (name, value) in headers {
        request = request.set(name, value);
    }
    let response = request.call().map_err(|e| match e {
        ureq::Error::Status(code, response) => format!(
            "{url} answered {code}: {}",
            response.into_string().unwrap_or_default()
        ),
        other => other.to_string(),
    })?;
    let text = response.into_string().map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("{url}: {e}"))
}

fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    // Standard alphabet, padding tolerated — small enough to own rather
    // than pull a crate for.
    let table: Vec<i16> = {
        let mut t = vec![-1i16; 256];
        for (i, c) in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
            .bytes()
            .enumerate()
        {
            t[c as usize] = i as i16;
        }
        t
    };
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut accumulator = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        if byte == b'=' || byte == b'\n' || byte == b'\r' {
            continue;
        }
        let value = table[byte as usize];
        if value < 0 {
            return Err("audio content is not base64".into());
        }
        accumulator = (accumulator << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((accumulator >> bits) as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Google's wire conversions, ported from the Swift and held to the same
// vectors: the SSML door, and the friendly stress spellings.

/// One narration the walk would still have to buy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub id: String,
    pub provider: String,
    pub voice: String,
    /// The language this take is in; None is the source.
    pub language: Option<String>,
    /// What a provider bills by.
    pub characters: usize,
}

/// What a walk over `doc` would find: how many narrations are already
/// settled (receipt holds and the file is there) and which are pending,
/// with their providers — so keys can be checked BEFORE anything is
/// bought, and a person can be told what a call would spend.
pub struct Plan {
    pub settled: usize,
    pub pending: Vec<Pending>,
    /// Scripts in a language with no voice chosen, as `(id, language)`:
    /// nothing is voiced by accident, and these are named.
    pub no_voice: Vec<(String, String)>,
    /// How many Gemini requests the pending Gemini lines take: a dialogue's
    /// lines share them, two voices to a request.
    pub gemini_requests: usize,
}

impl Plan {
    /// The providers the pending narrations need, each once, in order.
    pub fn providers(&self) -> Vec<String> {
        let mut seen = Vec::new();
        for p in &self.pending {
            if !seen.contains(&p.provider) {
                seen.push(p.provider.clone());
            }
        }
        seen
    }
}

/// A narration's words, provider, voice, receipt, id and file — or None
/// when it has nothing to say. In a language, these are its entry's: a take
/// of its own, under a file of its own.
struct Script {
    id: String,
    language: Option<String>,
    words: String,
    provider: String,
    voice: String,
    receipt: Option<String>,
    filename: String,
    /// The name the resource has now, when it has one: a take settled
    /// under it stays there though a new take would be named otherwise
    /// (a Google take from before marked takes became WAV).
    existing: Option<String>,
    /// The receipt of the Gemini request this line is bought in, when it
    /// shares one with other lines ([`gemini_runs`]) — kept beside the
    /// line's own receipt as `speech.runHash`, so a host that knows only
    /// `renderedHash` still sees an edited line as stale, and the walk
    /// re-voices a run when any of its lines changes.
    run: Option<String>,
    /// The run receipt the line was bought under (`speech.runHash`).
    run_paid: Option<String>,
}

/// Where a take keeps its receipt and its file: the resource, or the
/// language's entry on it.
fn take_mut<'a>(resource: &'a mut Value, language: Option<&str>) -> &'a mut Value {
    match language {
        Some(code) => &mut resource["localized"][code],
        None => resource,
    }
}

/// The name a language's take gets from the resource's: `r1.mp3` makes
/// `r1.de.mp3`. Never the source's own file.
fn language_filename(resource: &Value, id: &str, code: &str, extension: &str) -> String {
    let stem = resource
        .get("filename")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(|name| {
            name.rsplit_once('.')
                .map_or(name, |(stem, _)| stem)
                .to_string()
        })
        .unwrap_or_else(|| format!("narration-{id}"));
    format!("{stem}.{code}.{extension}")
}

/// The takes `languages` have on one resource, in order. None is the source.
fn scripts(
    index: usize,
    resource: &Value,
    languages: &[Option<String>],
    source: Option<&str>,
    runs: &[Run],
) -> Vec<Script> {
    languages
        .iter()
        .filter_map(|language| {
            let mut script = script(index, resource, language.as_deref(), source)?;
            let member = (index, language.clone());
            script.run = runs
                .iter()
                .find(|run| run.members.contains(&member))
                .and_then(|run| run.receipt.clone());
            Some(script)
        })
        .collect()
}

/// One Gemini request a walk makes: which takes it voices, in order, what
/// it asks, how long each line is expected to run (where the cuts go), and
/// the receipt every line of it carries.
struct Run {
    members: Vec<(usize, Option<String>)>,
    request: gemini::Request,
    weights: Vec<f64>,
    /// None for a lone line: its own receipt is the whole request.
    receipt: Option<String>,
    /// The dialogue it is part of; None for a narration on its own.
    dialogue: Option<String>,
}

/// A take's speech field, the language's own first, else the source's —
/// a dialogue's id, a speaker's name and the model belong to the line in
/// every language.
fn speech_field<'a>(resource: &'a Value, language: Option<&str>, field: &str) -> Option<&'a str> {
    take_of(resource, language)["speech"]
        .get(field)
        .and_then(Value::as_str)
        .or_else(|| resource.pointer(&format!("/speech/{field}"))?.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// The Gemini requests a walk over `languages` makes. The lines of one
/// dialogue (`speech.dialogue`, the same id), in the order the resources
/// list them, are packed into runs of at most two speakers and
/// [`gemini::MAX_CHARACTERS`]: a conversation between two people is one
/// request, a third voice starts the next. A Gemini narration with no
/// dialogue is a run of its own. The receipt covers the whole request —
/// every line's words, speaker and voice, the style, the model — so
/// editing one line re-voices its run, which is what keeps the run
/// sounding like one conversation; a lone line with no style keeps the
/// plain receipt the apps write.
fn gemini_runs(doc: &Value, languages: &[Option<String>]) -> Vec<Run> {
    struct Entry {
        member: (usize, Option<String>),
        line: gemini::Line,
        style: Option<String>,
        model: String,
        dialogue: Option<String>,
        weight: f64,
    }
    let resources = doc
        .get("resources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let source = source_language(doc);
    // Grouped by (dialogue, language), in resource order.
    let mut groups: Vec<(Option<String>, Option<String>, Vec<Entry>)> = Vec::new();
    for (index, resource) in resources.iter().enumerate() {
        for language in languages {
            let Some(script) = script(index, resource, language.as_deref(), source) else {
                continue;
            };
            if script.provider != gemini::PROVIDER {
                continue;
            }
            let lang = language.as_deref();
            let dialogue = speech_field(resource, lang, "dialogue").map(str::to_string);
            let speaker = speech_field(resource, lang, "speaker")
                .map(gemini::label)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| script.voice.clone());
            let spoken_in = lang
                .map(str::to_string)
                .or_else(|| source.map(str::to_string))
                .or_else(|| estimate::voice_language(&script.voice));
            let entry = Entry {
                member: (index, language.clone()),
                weight: estimate::estimate(&script.words, spoken_in.as_deref(), 1.0).seconds,
                line: gemini::Line {
                    speaker,
                    voice: script.voice.clone(),
                    text: marking_stress(&script.words),
                },
                style: speech_field(resource, lang, "style").map(str::to_string),
                model: speech_field(resource, lang, "model")
                    .unwrap_or(gemini::MODEL)
                    .to_string(),
                dialogue: dialogue.clone(),
            };
            match dialogue.as_ref().and_then(|d| {
                groups
                    .iter_mut()
                    .find(|(g, l, _)| g.as_ref() == Some(d) && l == language)
            }) {
                Some((_, _, entries)) => entries.push(entry),
                None => groups.push((dialogue, language.clone(), vec![entry])),
            }
        }
    }
    let mut runs = Vec::new();
    for (_, _, entries) in groups {
        let mut current: Vec<Entry> = Vec::new();
        let close = |current: &mut Vec<Entry>, runs: &mut Vec<Run>| {
            if current.is_empty() {
                return;
            }
            let entries = std::mem::take(current);
            let mut styles: Vec<String> = Vec::new();
            for e in &entries {
                if let Some(s) = &e.style {
                    if !styles.contains(s) {
                        styles.push(s.clone());
                    }
                }
            }
            let request = gemini::Request {
                model: entries[0].model.clone(),
                style: (!styles.is_empty()).then(|| styles.join("; ")),
                lines: entries.iter().map(|e| e.line.clone()).collect(),
            };
            let lone = entries.len() == 1
                && entries[0].dialogue.is_none()
                && request.style.is_none()
                && request.model == gemini::MODEL;
            let receipt = if lone {
                None
            } else {
                let voices: Vec<String> = request
                    .speakers()
                    .iter()
                    .map(|(speaker, voice)| format!("{speaker}={voice}"))
                    .collect();
                Some(fingerprint(
                    gemini::PROVIDER,
                    &format!("{}|{}", request.model, voices.join(",")),
                    &request.prompt(),
                ))
            };
            runs.push(Run {
                members: entries.iter().map(|e| e.member.clone()).collect(),
                weights: entries.iter().map(|e| e.weight).collect(),
                dialogue: entries[0].dialogue.clone(),
                request,
                receipt,
            });
        };
        for entry in entries {
            let mut speakers: Vec<&str> = current.iter().map(|e| e.line.speaker.as_str()).collect();
            speakers.dedup();
            let mut distinct: Vec<&str> = Vec::new();
            for s in speakers {
                if !distinct.contains(&s) {
                    distinct.push(s);
                }
            }
            let new_speaker = !distinct.contains(&entry.line.speaker.as_str());
            let characters: usize = current.iter().map(|e| e.line.text.chars().count()).sum();
            let full = (new_speaker && distinct.len() >= gemini::MAX_SPEAKERS)
                || characters + entry.line.text.chars().count() > gemini::MAX_CHARACTERS
                || current.first().is_some_and(|f| f.model != entry.model);
            if full {
                close(&mut current, &mut runs);
            }
            current.push(entry);
        }
        close(&mut current, &mut runs);
    }
    runs
}

/// Voices one run and cuts it into its lines: the WAV of each, in order,
/// with a note when its cut was unsure. A take that cannot be cut — the
/// lines ran together — is asked again line by line, and says so.
/// A take a walk owes: a resource and the language (None: the source).
type Member = (usize, Option<String>);

/// One line cut from a run: its WAV, and a note when its cut was unsure.
type VoicedLine = (Vec<u8>, Option<String>);

fn voice_run(synth: &dyn Synth, run: &Run) -> Result<Vec<VoicedLine>, String> {
    let pcm = synth.speak_run(&run.request)?;
    match gemini::split(&pcm, &run.weights) {
        Ok(cuts) => Ok(cuts
            .iter()
            .map(|cut| {
                let note = (!cut.sure).then(|| {
                    "the pause before this line was short or far from where the script put it — \
                     listen to its start"
                        .to_string()
                });
                (gemini::wav(&gemini::excerpt(&pcm, cut)), note)
            })
            .collect()),
        Err(why) if run.request.lines.len() > 1 => {
            let mut lines = Vec::new();
            for line in &run.request.lines {
                let alone = gemini::Request {
                    model: run.request.model.clone(),
                    style: run.request.style.clone(),
                    lines: vec![line.clone()],
                };
                let pcm = synth.speak_run(&alone)?;
                let cut = gemini::split(&pcm, &[1.0])?;
                lines.push((
                    gemini::wav(&gemini::excerpt(&pcm, &cut[0])),
                    Some(format!(
                        "voiced alone: the dialogue's take could not be cut ({why})"
                    )),
                ));
            }
            Ok(lines)
        }
        Err(why) => Err(why),
    }
}

/// The language the project's own text is in, when it says.
fn source_language(doc: &Value) -> Option<&str> {
    doc.pointer("/languages/source").and_then(Value::as_str)
}

/// A language with words of its own, a file of its own and nothing that made
/// it: a person's recording. Not owed, and never voiced over.
fn recorded(resource: &Value, language: &str) -> bool {
    let Some(entry) = resource.pointer(&format!("/localized/{language}")) else {
        return false;
    };
    let speech = &entry["speech"];
    let own_file = entry["filename"]
        .as_str()
        .is_some_and(|name| !name.is_empty() && Some(name) != resource["filename"].as_str());
    own_file
        && speech["placeholder"] != json!(true)
        && speech.get("renderedHash").is_none()
        && voice_of(speech).is_none()
}

fn voice_of(speech: &Value) -> Option<&str> {
    speech
        .get("voiceID")
        .and_then(Value::as_str)
        .filter(|voice| !voice.is_empty())
}

/// A language's voice is chosen, never the source's by default: the resource
/// whose script `language` has, with no voice and no recording.
fn no_voice(index: usize, resource: &Value, language: &str) -> Option<String> {
    let speech = resource.pointer(&format!("/localized/{language}/speech"))?;
    let says = speech
        .get("text")
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty());
    (says && voice_of(speech).is_none() && !recorded(resource, language)).then(|| {
        resource
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("R{index}"))
    })
}

fn script(
    index: usize,
    resource: &Value,
    language: Option<&str>,
    source: Option<&str>,
) -> Option<Script> {
    let entry = match language {
        Some(code) => {
            let entry = resource.get("localized")?.get(code)?;
            voice_of(entry.get("speech")?)?;
            entry
        }
        None => resource,
    };
    let speech = entry.get("speech")?;
    let provider = speech
        .get("provider")
        .and_then(Value::as_str)
        .or_else(|| resource.pointer("/speech/provider")?.as_str())
        .unwrap_or("openai")
        .to_string();
    let default_voice = if is_keyless(&provider) {
        LOCAL_DEFAULT_VOICE
    } else if is_song(&provider) {
        SONG_MODEL
    } else if provider == gemini::PROVIDER {
        gemini::DEFAULT_VOICE
    } else {
        "alloy"
    };
    let voice = speech
        .get("voiceID")
        .and_then(Value::as_str)
        .unwrap_or(default_voice)
        .to_string();
    // A song is bought under its whole request — lyrics, style, length,
    // language — and may have no lyrics at all.
    let words = if is_song(&provider) {
        song_request(speech, &voice, language.or(source))?
    } else {
        speech
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    if words.trim().is_empty() {
        return None;
    }
    let id = resource
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| format!("R{index}"));
    // The extension follows what the provider sends (`take_extension`) —
    // a take never sits under the wrong name.
    let extension = take_extension(&provider, &voice);
    let source_file = resource.get("filename").and_then(Value::as_str);
    let existing = entry
        .get("filename")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .filter(|name| language.is_none() || Some(*name) != source_file)
        .map(str::to_string);
    let filename = match (&existing, language) {
        (Some(name), _) => with_audio_extension(name, extension),
        (None, Some(code)) => language_filename(resource, &id, code, extension),
        (None, None) => format!("narration-{id}.{extension}"),
    };
    Some(Script {
        id,
        language: language.map(str::to_string),
        words,
        voice,
        provider,
        receipt: speech
            .get("renderedHash")
            .and_then(Value::as_str)
            .map(str::to_string),
        filename,
        existing,
        run: None,
        run_paid: speech
            .get("runHash")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// `name` with a `.mp3`/`.wav` extension swapped for `extension`; any
/// other name (a recorded `.m4a`) is the person's and is left alone.
fn with_audio_extension(name: &str, extension: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext))
            if (ext.eq_ignore_ascii_case("mp3") || ext.eq_ignore_ascii_case("wav"))
                && !ext.eq_ignore_ascii_case(extension) =>
        {
            format!("{stem}.{extension}")
        }
        _ => name.to_string(),
    }
}

/// The receipt a take is bought under: the shared fingerprint of
/// provider|voice|text — and, for a local voice in a project that spells
/// words in `Resources/pronunciations.dict`, that file's hash too, so
/// editing a pronunciation re-voices the project's local takes (they cost
/// nothing). Cloud receipts are exactly the apps' fingerprint.
fn receipt(script: &Script, resources_dir: &Path) -> String {
    receipt_in(
        &script.provider,
        &script.voice,
        &script.words,
        resources_dir,
    )
}

/// The receipt a take of `text` in `provider`/`voice` is bought under in
/// the project whose resources are `resources_dir` — [`fingerprint`],
/// with the project's pronunciations folded in for a local voice. The
/// apps keep the same receipt through the FFI, so a take either side
/// wrote is settled for the other.
pub fn receipt_in(provider: &str, voice: &str, text: &str, resources_dir: &Path) -> String {
    if is_keyless(provider) {
        if let Ok(lexicon) = std::fs::read(resources_dir.join("pronunciations.dict")) {
            use sha2::Digest;
            let hash = sha2::Sha256::digest(&lexicon);
            let short: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
            return fingerprint(provider, &format!("{voice}#lexicon:{short}"), text);
        }
    }
    fingerprint(provider, voice, text)
}

/// Whether the take's receipts hold: its own, and its run's when it is
/// bought in one.
fn receipts_hold(script: &Script, resources_dir: &Path) -> bool {
    script.receipt.as_deref() == Some(receipt(script, resources_dir).as_str())
        && (script.run.is_none() || script.run == script.run_paid)
}

fn is_settled(
    script: &Script,
    resources_dir: &Path,
    measure: &dyn Fn(&Path) -> Result<f64, String>,
) -> Option<f64> {
    if !receipts_hold(script, resources_dir) {
        return None;
    }
    // Under the name a new take would get, else the one it has.
    [Some(script.filename.as_str()), script.existing.as_deref()]
        .into_iter()
        .flatten()
        .filter(|name| plain_name(name))
        .map(|name| resources_dir.join(name))
        .find(|destination| destination.exists())
        .and_then(|destination| measure(&destination).ok())
}

/// The plan for `doc`'s source without touching anything.
pub fn plan(
    doc: &Value,
    resources_dir: &Path,
    measure: &dyn Fn(&Path) -> Result<f64, String>,
) -> Plan {
    plan_languages(doc, resources_dir, measure, &[None])
}

/// The project's languages as a tool's `language` chooses them: one code, a
/// comma-separated list or `all`, as a string or a list. Nothing chosen is
/// the source, so nothing is bought in ten languages by accident. None is
/// the source; a code off the project's list is refused before anything is
/// spent.
pub fn choose_languages(
    doc: &Value,
    choice: Option<&Value>,
) -> Result<Vec<Option<String>>, String> {
    let list = doc.get("languages");
    let source = list.and_then(|l| l.get("source")).and_then(Value::as_str);
    let targets: Vec<&str> = list
        .and_then(|l| l.get("targets"))
        .and_then(Value::as_array)
        .map(|all| all.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let codes: Vec<String> = match choice {
        None | Some(Value::Null) => return Ok(vec![None]),
        Some(Value::String(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|code| !code.is_empty())
            .map(str::to_string)
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "`language`: a list holds language codes".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("`language`: one code, a list of them, or \"all\"".to_string()),
    };
    if codes.iter().any(|code| code == "all") {
        let mut all = vec![None];
        all.extend(targets.iter().map(|code| Some(code.to_string())));
        return Ok(all);
    }
    let mut chosen: Vec<Option<String>> = Vec::new();
    for code in codes {
        let language = if Some(code.as_str()) == source {
            None
        } else if targets.contains(&code.as_str()) {
            Some(code)
        } else {
            let known: Vec<&str> = source.into_iter().chain(targets.iter().copied()).collect();
            return Err(if known.is_empty() {
                format!("\"{code}\": this project lists no languages")
            } else {
                format!(
                    "\"{code}\" is not one of this project's languages ({})",
                    known.join(", ")
                )
            });
        };
        if !chosen.contains(&language) {
            chosen.push(language);
        }
    }
    Ok(if chosen.is_empty() {
        vec![None]
    } else {
        chosen
    })
}

/// [`plan`], over the takes of `languages`.
pub fn plan_languages(
    doc: &Value,
    resources_dir: &Path,
    measure: &dyn Fn(&Path) -> Result<f64, String>,
    languages: &[Option<String>],
) -> Plan {
    let runs = gemini_runs(doc, languages);
    let mut asked: Vec<usize> = Vec::new();
    let mut settled = 0;
    let mut pending = Vec::new();
    let mut unvoiced = Vec::new();
    for (index, resource) in doc
        .get("resources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        for code in languages.iter().flatten() {
            if let Some(id) = no_voice(index, resource, code) {
                unvoiced.push((id, code.clone()));
            }
        }
        for script in scripts(index, resource, languages, source_language(doc), &runs) {
            if is_settled(&script, resources_dir, measure).is_some() {
                settled += 1;
            } else {
                let member = (index, script.language.clone());
                if let Some(run) = runs.iter().position(|run| run.members.contains(&member)) {
                    if !asked.contains(&run) {
                        asked.push(run);
                    }
                }
                // A song is billed by the song, not its words.
                let characters = if is_song(&script.provider) {
                    0
                } else {
                    script.words.chars().count()
                };
                pending.push(Pending {
                    id: script.id,
                    provider: script.provider,
                    voice: script.voice,
                    language: script.language,
                    characters,
                });
            }
        }
    }
    Plan {
        settled,
        pending,
        no_voice: unvoiced,
        gemini_requests: asked.len(),
    }
}

fn take_of<'a>(resource: &'a Value, language: Option<&str>) -> &'a Value {
    match language {
        Some(code) => &resource["localized"][code],
        None => resource,
    }
}

/// One take of a project, as an app that buys its own takes reads it: the
/// words, the voice, and the file it goes in. The rule that names a take's
/// file and refuses to voice a language by accident stays here.
pub fn takes_json(doc: &Value, resources_dir: &Path, languages: &[Option<String>]) -> Value {
    let runs = gemini_runs(doc, languages);
    let mut rows = Vec::new();
    for (index, resource) in doc
        .get("resources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        for code in languages.iter().flatten() {
            if recorded(resource, code) {
                let id = resource["id"].as_str().map(str::to_string);
                rows.push(json!({
                    "resource": id.unwrap_or_else(|| format!("R{index}")), "language": code,
                    "noVoice": false, "recorded": true, "settled": true,
                    "text": resource.pointer(&format!("/localized/{code}/speech/text")),
                    "filename": resource.pointer(&format!("/localized/{code}/filename")),
                    "sentences": sentences(resource, Some(code)),
                    "sourceSentences": sentences(resource, None),
                }));
            }
            if let Some(id) = no_voice(index, resource, code) {
                let extension = take_extension("openai", "");
                rows.push(json!({
                    "resource": id, "language": code, "noVoice": true,
                    "text": resource.pointer(&format!("/localized/{code}/speech/text")),
                    "provider": resource.pointer(&format!("/localized/{code}/speech/provider"))
                        .or_else(|| resource.pointer("/speech/provider")),
                    "filename": language_filename(resource, &id, code, extension),
                    "sentences": sentences(resource, Some(code)),
                    "sourceSentences": sentences(resource, None),
                }));
            }
        }
        for script in scripts(index, resource, languages, source_language(doc), &runs) {
            // A settled take stays under the name it has, though a new one
            // would be named otherwise.
            let holds = receipts_hold(&script, resources_dir);
            let found = [Some(script.filename.as_str()), script.existing.as_deref()]
                .into_iter()
                .flatten()
                .filter(|name| plain_name(name))
                .find(|name| holds && resources_dir.join(name).exists());
            rows.push(json!({
                "resource": script.id, "language": script.language, "noVoice": false,
                "text": script.words, "provider": script.provider, "voiceID": script.voice,
                "filename": found.unwrap_or(&script.filename), "settled": found.is_some(),
                "placeholder": take_of(resource, script.language.as_deref())["speech"]["placeholder"]
                    == json!(true),
                "sentences": sentences(resource, script.language.as_deref()),
                "sourceSentences": sentences(resource, None),
            }));
        }
    }
    Value::Array(rows)
}

/// How many sentences a language's script says (None: the source's).
fn sentences(resource: &Value, language: Option<&str>) -> usize {
    let words = match language {
        Some(code) => resource.pointer(&format!("/localized/{code}/speech/text")),
        None => resource.pointer("/speech/text"),
    };
    words.and_then(Value::as_str).map_or(0, |text| {
        promo_model::speech::tokenize(text).sentences.len()
    })
}

/// The providers a plan needs that `keys` has no key for — checked BEFORE
/// a single request goes out, so a walk never buys two narrations and
/// then stops at a third for want of a key.
///
/// `local` needs no key; it is "missing" when a pending local voice's
/// package is not installed (or this build has no local voices), and
/// [`local_blockers`] says which.
pub fn missing_keys(plan: &Plan, keys: &dyn KeyStore) -> Vec<String> {
    plan.providers()
        .into_iter()
        .filter(|provider| {
            if is_keyless(provider) {
                !local_blockers(plan).is_empty()
            } else {
                keys.key(provider).is_none()
            }
        })
        .collect()
}

/// Why the plan's pending local narrations cannot be spoken yet, each
/// reason once — empty when all of them can.
pub fn local_blockers(plan: &Plan) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    for pending in plan.pending.iter().filter(|p| is_keyless(&p.provider)) {
        if let Some(reason) = local_unavailable(&pending.voice) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
    }
    reasons
}

/// The receipt walk, the app's rule mirrored field for field: every
/// resource whose `speech.text` says something is settled — reused when
/// the receipt (`renderedHash`) still matches the fingerprint of
/// provider|voice|text and the file is there (reopening costs nothing,
/// editing the words spends again); a filename that is not one plain
/// component is refused BEFORE paying; a fresh take voids old trims; the
/// receipt is written back beside what it paid for. `measure` answers a
/// written file's duration in seconds (ffprobe in the server, a literal
/// in tests). `persist` is called with the document after EVERY newly
/// bought narration — a receipt is worth money the moment it exists, and
/// a later failure must not lose it. Answers the report lines; on an
/// error, everything settled before it has already been persisted.
pub fn settle(
    doc: &mut Value,
    resources_dir: &Path,
    synth: &dyn Synth,
    measure: &dyn Fn(&Path) -> Result<f64, String>,
    persist: &mut dyn FnMut(&Value) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    settle_except(doc, resources_dir, synth, measure, persist, &[])
}

/// [`settle`], leaving the narrations of the providers in `skip` alone —
/// the ones a walk had no key for, which [`placehold`] stood in for.
pub fn settle_except(
    doc: &mut Value,
    resources_dir: &Path,
    synth: &dyn Synth,
    measure: &dyn Fn(&Path) -> Result<f64, String>,
    persist: &mut dyn FnMut(&Value) -> Result<(), String>,
    skip: &[String],
) -> Result<Vec<String>, String> {
    settle_languages(doc, resources_dir, synth, measure, persist, skip, &[None])
}

/// `r1`, or `r1 (de)`: which take a report line is about.
fn take_label(id: &str, language: Option<&str>) -> String {
    match language {
        Some(code) => format!("{id} ({code})"),
        None => id.to_string(),
    }
}

/// [`settle_except`], over the takes of `languages`. A language's take goes
/// in its entry, under its own file; the source's is never touched by it.
pub fn settle_languages(
    doc: &mut Value,
    resources_dir: &Path,
    synth: &dyn Synth,
    measure: &dyn Fn(&Path) -> Result<f64, String>,
    persist: &mut dyn FnMut(&Value) -> Result<(), String>,
    skip: &[String],
    languages: &[Option<String>],
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(resources_dir).map_err(|e| e.to_string())?;
    let count = doc
        .get("resources")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let mut report: Vec<String> = Vec::new();
    let mut spent = 0usize;
    // Report lines that are a request's note, not a narration.
    let mut notes = 0usize;
    // Lines a Gemini request answered that the walk has not written yet.
    let mut voiced: std::collections::HashMap<Member, VoicedLine> = Default::default();
    let runs = gemini_runs(doc, languages);
    let takes: Vec<(usize, Script)> = (0..count)
        .flat_map(|index| {
            scripts(
                index,
                &doc["resources"][index],
                languages,
                source_language(doc),
                &runs,
            )
            .into_iter()
            .map(move |script| (index, script))
        })
        .collect();
    for (index, script) in takes {
        let id = take_label(&script.id, script.language.as_deref());
        let language = script.language.clone();
        if script.filename.contains('/')
            || script.filename.contains('\\')
            || script.filename.starts_with('.')
        {
            return Err(format!(
                "{id}: filename \"{}\" must be a plain file name inside Resources/",
                script.filename
            ));
        }
        if let Some(seconds) = is_settled(&script, resources_dir, measure) {
            report.push(format!("{id}: reused ({seconds:.2}s) — receipt holds"));
            continue;
        }
        if skip.contains(&script.provider) {
            continue;
        }
        let destination = resources_dir.join(&script.filename);
        let print = receipt(&script, resources_dir);
        let take = if script.provider == gemini::PROVIDER {
            let member = (index, language.clone());
            if !voiced.contains_key(&member) {
                let run = runs
                    .iter()
                    .find(|run| run.members.contains(&member))
                    .ok_or_else(|| format!("{id}: no Gemini request holds this line"))?;
                let lines = voice_run(synth, run).map_err(|e| format!("{id}: {e}"))?;
                if run.members.len() > 1 || run.dialogue.is_some() {
                    notes += 1;
                    report.push(format!(
                        "{}: one Gemini request, {} line(s) in {} voice(s)",
                        run.dialogue.as_deref().unwrap_or(&id),
                        run.members.len(),
                        run.request.speakers().len()
                    ));
                }
                voiced.extend(run.members.iter().cloned().zip(lines));
            }
            let (audio, note) = voiced
                .remove(&member)
                .ok_or_else(|| format!("{id}: the Gemini take has no line for it"))?;
            Take {
                audio,
                note,
                ..Take::default()
            }
        } else {
            synth.synthesize_timed(&script.provider, &script.voice, &script.words)?
        };
        let audio = take.audio;
        let sung = take.sung.clone().filter(|s| !s.trim().is_empty());
        // The bytes this take replaces — under its own name, or a stand-in
        // under another — and so the records that described them.
        let mut replaced: Vec<String> = bytes_key(&destination).into_iter().collect();
        if let Some(previous) = script.existing.as_deref() {
            if previous != script.filename && plain_name(previous) {
                replaced.extend(bytes_key(&resources_dir.join(previous)));
            }
        }
        std::fs::write(&destination, &audio).map_err(|e| format!("{id}: write: {e}"))?;
        // A silent stand-in this walk wrote under another name (an .mp3
        // before a local .wav take) is the walk's own file: it goes.
        {
            let take = take_mut(&mut doc["resources"][index], language.as_deref());
            if take["speech"]["placeholder"] == json!(true) {
                if let Some(previous) = script.existing.as_deref() {
                    if previous != script.filename
                        && !previous.contains('/')
                        && !previous.contains('\\')
                        && !previous.starts_with('.')
                    {
                        let _ = std::fs::remove_file(resources_dir.join(previous));
                    }
                }
            }
        }
        for old in &replaced {
            retire_records(resources_dir, old, doc, &script.filename);
        }
        let seconds = measure(&destination)?;
        spent += 1;
        // The provider's word times exist only in this answer: stored now,
        // beside the bytes they describe, before the receipt is.
        let timed = match &take.spoken {
            Some(spoken) => {
                let record = timing::record(&script.words, spoken, seconds);
                let words = record.words.len();
                match promo_model::word_cache::store_in(resources_dir, &destination, record) {
                    Ok(_) => format!(", timed by {} ({words} words)", spoken.source.as_text()),
                    Err(e) => format!(", its word timing could not be stored: {e}"),
                }
            }
            None => take
                .note
                .as_ref()
                .map(|note| format!(" — {note}"))
                .unwrap_or_default(),
        };
        {
            let resource = &mut doc["resources"][index];
            resource["kind"] = json!("audio");
            let take = take_mut(resource, language.as_deref());
            take["filename"] = json!(script.filename);
            take["duration"] = json!(seconds);
            if let Some(object) = take.as_object_mut() {
                object.remove("trimStart");
                object.remove("trimEnd");
                object.remove("trimKeyframes");
            }
            take["speech"]["renderedHash"] = json!(print);
            match &script.run {
                Some(run) => take["speech"]["runHash"] = json!(run),
                None => {
                    if let Some(speech) = take["speech"].as_object_mut() {
                        speech.remove("runHash");
                    }
                }
            }
            take["speech"]["provider"] = json!(script.provider);
            take["speech"]["voiceID"] = json!(script.voice);
            // A real take: whatever stood in for it is gone.
            if let Some(speech) = take["speech"].as_object_mut() {
                speech.remove("placeholder");
                // What a song provider says it sang, for this take only.
                match &sung {
                    Some(sung) => speech.insert("sung".into(), json!(sung)),
                    None => speech.remove("sung"),
                };
            }
        }
        persist(doc)?;
        report.push(format!("{id}: generated ({seconds:.2}s){timed}"));
    }
    if !report.is_empty() {
        report.push(format!(
            "{} narration(s), {spent} newly synthesized",
            report.len() - notes
        ));
    }
    Ok(report)
}

/// Silent stand-ins for the pending narrations of `providers` — the ones
/// with no key: each gets a silent MP3 of its estimated length (the
/// project's own takes in that voice calibrate it), `speech.placeholder:
/// true`, and NO receipt, so the walk still owes it and voices it the
/// moment a key exists. A narration whose real take is in hand (receipt
/// holds, file there) is never touched. The cut times against the right
/// length today; validate says what is silent.
pub fn placehold(
    doc: &mut Value,
    resources_dir: &Path,
    providers: &[String],
    persist: &mut dyn FnMut(&Value) -> Result<(), String>,
) -> Result<Vec<String>, String> {
    placehold_languages(doc, resources_dir, providers, persist, &[None])
}

/// [`placehold`], over the takes of `languages`.
pub fn placehold_languages(
    doc: &mut Value,
    resources_dir: &Path,
    providers: &[String],
    persist: &mut dyn FnMut(&Value) -> Result<(), String>,
    languages: &[Option<String>],
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(resources_dir).map_err(|e| e.to_string())?;
    let count = doc
        .get("resources")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let mut report = Vec::new();
    let runs = gemini_runs(doc, languages);
    let takes: Vec<(usize, Script)> = (0..count)
        .flat_map(|index| {
            scripts(
                index,
                &doc["resources"][index],
                languages,
                source_language(doc),
                &runs,
            )
            .into_iter()
            .map(move |script| (index, script))
        })
        .collect();
    for (index, script) in takes {
        if !providers.contains(&script.provider) {
            continue;
        }
        let label = take_label(&script.id, script.language.as_deref());
        let destination = resources_dir.join(&script.filename);
        if receipts_hold(&script, resources_dir) && destination.exists() {
            continue;
        }
        // A stand-in is estimated from words spoken; a song's length is
        // the music's, so it waits for its key with nothing in its place.
        if is_song(&script.provider) {
            report.push(format!(
                "{label}: a song — no stand-in, it waits for a Google key"
            ));
            continue;
        }
        if script.filename.contains('/')
            || script.filename.contains('\\')
            || script.filename.starts_with('.')
        {
            return Err(format!(
                "{label}: filename \"{}\" must be a plain file name inside Resources/",
                script.filename
            ));
        }
        // The stand-in is a silent MP3 whatever the provider will send, so
        // it is named as one; the real take renames it.
        let filename = with_audio_extension(&script.filename, "mp3");
        let calibration = estimate::calibration(doc, &script.provider, &script.voice);
        let (seconds, unstored) = placeholder_take(
            resources_dir,
            &filename,
            &script.provider,
            &script.voice,
            &script.words,
            script.language.as_deref(),
            Some(doc),
        )
        .map_err(|e| format!("{label}: {e}"))?;
        {
            let resource = &mut doc["resources"][index];
            resource["kind"] = json!("audio");
            let take = take_mut(resource, script.language.as_deref());
            take["filename"] = json!(filename);
            take["duration"] = json!(seconds);
            if let Some(object) = take.as_object_mut() {
                object.remove("trimStart");
                object.remove("trimEnd");
                object.remove("trimKeyframes");
            }
            take["speech"]["provider"] = json!(script.provider);
            take["speech"]["voiceID"] = json!(script.voice);
            take["speech"]["placeholder"] = json!(true);
            if let Some(speech) = take["speech"].as_object_mut() {
                speech.remove("renderedHash");
                speech.remove("runHash");
            }
        }
        let how = if calibration == 1.0 {
            "estimated".to_string()
        } else {
            format!("estimated, calibrated ×{calibration:.2} from this voice's takes")
        };
        let owed = if is_keyless(&script.provider) {
            "its local voice is not installed; it is voiced on the next promo_speak once it is"
                .to_string()
        } else {
            format!(
                "no {} key; it is voiced on the next promo_speak with one",
                script.provider
            )
        };
        report.push(format!(
            "{label}: silent placeholder ({seconds:.2}s, {how}) — {owed}{}",
            unstored
                .map(|e| format!("; its estimated word times were not stored: {e}"))
                .unwrap_or_default()
        ));
    }
    if !report.is_empty() {
        persist(doc)?;
    }
    Ok(report)
}

/// A silent stand-in for a narration with no take yet, and its word
/// times (docs/SPEECH-SYNC.md §5): a silent MP3 of the estimated length of
/// `text` in `provider`/`voice` at `resources_dir/filename`, and beside it,
/// in the `.words` cache, the estimate's word times for exactly that file's
/// length — the same format as a real take's, flagged `estimated`. `doc`
/// (the project, when known) calibrates the estimate by its own takes in
/// that voice, and keeps the records of another file with the replaced
/// bytes. `language` is what the take is in, when the voice's name does not
/// say. Answers the length, and why the word times could not be stored
/// (the stand-in is written either way). The headless walk and the apps'
/// placeholder door are this one function.
pub fn placeholder_take(
    resources_dir: &Path,
    filename: &str,
    provider: &str,
    voice: &str,
    text: &str,
    language: Option<&str>,
    doc: Option<&Value>,
) -> Result<(f64, Option<String>), String> {
    let destination = resources_dir.join(filename);
    let calibration = doc
        .map(|d| estimate::calibration(d, provider, voice))
        .unwrap_or(1.0);
    let language = language
        .map(str::to_string)
        .or_else(|| estimate::voice_language(voice));
    let guess = estimate::estimate(text, language.as_deref(), calibration);
    std::fs::create_dir_all(resources_dir).map_err(|e| format!("write: {e}"))?;
    let replaced = bytes_key(&destination);
    std::fs::write(&destination, estimate::silent_mp3(guess.seconds))
        .map_err(|e| format!("write: {e}"))?;
    let seconds = estimate::silent_mp3_seconds(guess.seconds);
    // Without the project, a replaced file's records stay (harmless: keyed
    // by bytes no file has) rather than risk a byte-identical sibling's.
    if let (Some(old), Some(doc)) = (replaced, doc) {
        retire_records(resources_dir, &old, doc, filename);
    }
    let timing = estimate::estimate_words(text, seconds, language.as_deref(), calibration);
    let unstored = promo_model::word_cache::store_in(resources_dir, &destination, timing).err();
    Ok((seconds, unstored))
}

/// The cache key of the bytes at `path`, when a file is there.
fn bytes_key(path: &Path) -> Option<String> {
    path.is_file()
        .then(|| promo_model::media_cache::source_of(path).ok())
        .flatten()
        .map(|s| s.sha256)
}

fn plain_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('/') && !name.contains('\\') && !name.starts_with('.')
}

/// The script a resource of `doc` says: `speech.text`, else `transcript`.
fn said(resource: &Value) -> Option<&str> {
    resource
        .pointer("/speech/text")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .or_else(|| {
            resource
                .get("transcript")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
        })
}

/// Retires the word records of bytes `old` that a write to `written` just
/// replaced — keeping those another resource's file (same bytes) still
/// says.
fn retire_records(resources_dir: &Path, old: &str, doc: &Value, written: &str) {
    let keep: Vec<String> = doc
        .get("resources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        // A language's take says its own words from its own file.
        .flat_map(|r| {
            let languages = r
                .get("localized")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|all| all.values());
            std::iter::once(r).chain(languages)
        })
        .filter_map(|r| {
            let name = r.get("filename")?.as_str()?;
            if name == written || !plain_name(name) {
                return None;
            }
            let script = said(r)?;
            (bytes_key(&resources_dir.join(name)).as_deref() == Some(old))
                .then(|| promo_model::speech::script_hash(script))
        })
        .collect();
    promo_model::word_cache::retire_in(resources_dir, old, &keep);
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_google_voice_is_asked_for_in_its_own_locale_or_english() {
        assert_eq!(google_locale("en-US-Neural2-A"), "en-US");
        assert_eq!(google_locale("fr-FR-Wavenet-B"), "fr-FR");
        assert_eq!(google_locale("cmn-CN-Standard-A"), "cmn-CN");
        // A Gemini voice is named alone and speaks any language: the
        // request names one rather than handing the voice name over.
        assert_eq!(google_locale("Achernar"), "en-US");
        assert_eq!(google_locale("Kore"), "en-US");
        assert_eq!(google_locale("Achernar@de-DE"), "de-DE");
        assert_eq!(google_voice_name("Achernar@de-DE"), "Achernar");
        assert_eq!(google_voice_name("en-US-Neural2-A"), "en-US-Neural2-A");
        // …and is served by a Gemini model, which the request must name;
        // a classic voice names its own in its name and takes none.
        assert_eq!(google_model("Achernar"), Some("gemini-2.5-flash-tts"));
        assert_eq!(google_model("Achernar@de-DE"), Some("gemini-2.5-flash-tts"));
        assert_eq!(google_model("en-US-Neural2-A"), None);
        assert_eq!(google_model("cmn-CN-Standard-A"), None);
    }

    /// Stubs Gemini: each request answers a take of tone words, one burst per
    /// word of each line, half a second between turns; every request is kept.
    struct Gemini(std::cell::RefCell<Vec<gemini::Request>>);
    impl Synth for Gemini {
        fn synthesize(&self, _: &str, _: &str, _: &str) -> Result<Vec<u8>, String> {
            Err("not a Gemini line".into())
        }
        fn speak_run(&self, request: &gemini::Request) -> Result<gemini::Pcm, String> {
            self.0.borrow_mut().push(request.clone());
            let words: Vec<usize> = request
                .lines
                .iter()
                .map(|l| l.text.split_whitespace().count())
                .collect();
            Ok(gemini::tests::spoken(&words, 0.5).0)
        }
    }

    fn wav_seconds(path: &Path) -> Result<f64, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as f64;
        Ok((bytes.len() - 44) as f64 / 2.0 / rate)
    }

    fn dialogue_doc() -> Value {
        let line = |id: &str, speaker: &str, voice: &str, text: &str| {
            json!({ "id": id, "kind": "audio", "speech": { "text": text, "provider": "gemini",
                    "voiceID": voice, "speaker": speaker, "dialogue": "scene1" } })
        };
        json!({ "resources": [
            line("l1", "Milo", "Puck", "So what is a black hole anyway?"),
            line("l2", "Dot", "Kore", "Gravity so strong that even light cannot leave it."),
            line("l3", "Milo", "Puck", "Whoa."),
            line("l4", "Narrator", "Charon", "Meanwhile, at the edge of the galaxy."),
            { "id": "solo", "kind": "audio", "speech": { "text": "One more thing.",
              "provider": "gemini", "voiceID": "Charon" } },
        ] })
    }

    /// A dialogue is asked in as few requests as two voices each allow, each
    /// line is cut back out into a take of its own, and a run is bought once:
    /// the second walk reuses everything, and editing one line re-voices its
    /// run alone.
    #[test]
    fn a_dialogue_is_one_request_per_two_voices_and_one_take_per_line() {
        let dir = std::env::temp_dir().join(format!("promo-speech-gemini-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = dialogue_doc();
        let synth = Gemini(Default::default());
        let report = settle(&mut doc, &dir, &synth, &wav_seconds, &mut |_| Ok(())).unwrap();
        let asked = synth.0.borrow().clone();
        assert_eq!(asked.len(), 3, "{report:?}");
        assert_eq!(asked[0].speakers(), vec![("Milo", "Puck"), ("Dot", "Kore")]);
        assert_eq!(asked[0].lines.len(), 3);
        assert_eq!(asked[1].speakers(), vec![("Narrator", "Charon")]);
        assert_eq!(asked[2].lines[0].text, "One more thing.");
        assert!(
            report
                .iter()
                .any(|l| l == "scene1: one Gemini request, 3 line(s) in 2 voice(s)"),
            "{report:?}"
        );
        // The request's note is not a narration: the tally counts takes.
        let generated = report.iter().filter(|l| l.contains(": generated")).count();
        assert_eq!(
            report.last().unwrap(),
            &format!("{generated} narration(s), {generated} newly synthesized"),
            "{report:?}"
        );
        // Each line its own take, as long as its own words plus the pads.
        for (id, words) in [("l1", 7), ("l2", 9), ("l3", 1), ("l4", 7)] {
            let resource = doc["resources"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .unwrap();
            assert_eq!(resource["filename"], format!("narration-{id}.wav"));
            let seconds = resource["duration"].as_f64().unwrap();
            let expected = words as f64 * 0.28
                + (words - 1) as f64 * 0.05
                + ((words - 1) / 4) as f64 * 0.09
                + 0.24;
            assert!(
                (seconds - expected).abs() < 0.03,
                "{id}: {seconds} vs {expected}"
            );
        }
        // Each line's own receipt is the plain one every host computes; the
        // request it was bought in is the run's, shared by the run.
        let run = |doc: &Value, i: usize| doc["resources"][i]["speech"]["runHash"].clone();
        assert_eq!(
            doc["resources"][1]["speech"]["renderedHash"],
            json!(fingerprint(
                "gemini",
                "Kore",
                "Gravity so strong that even light cannot leave it."
            ))
        );
        assert!(run(&doc, 0).is_string());
        assert_eq!(run(&doc, 0), run(&doc, 1));
        assert_eq!(run(&doc, 0), run(&doc, 2));
        assert_ne!(run(&doc, 0), run(&doc, 3));
        // A lone line has no run.
        assert_eq!(run(&doc, 4), Value::Null);
        assert_eq!(
            doc["resources"][4]["speech"]["renderedHash"],
            json!(fingerprint("gemini", "Charon", "One more thing."))
        );

        synth.0.borrow_mut().clear();
        let again = settle(&mut doc, &dir, &synth, &wav_seconds, &mut |_| Ok(())).unwrap();
        assert!(synth.0.borrow().is_empty(), "{again:?}");
        assert!(plan(&doc, &dir, &wav_seconds).pending.is_empty());

        doc["resources"][1]["speech"]["text"] = json!("Gravity so strong that light stays.");
        let p = plan(&doc, &dir, &wav_seconds);
        assert_eq!(
            p.pending.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["l1", "l2", "l3"]
        );
        assert_eq!(p.gemini_requests, 1);
        settle(&mut doc, &dir, &synth, &wav_seconds, &mut |_| Ok(())).unwrap();
        assert_eq!(synth.0.borrow().len(), 1);
        assert_eq!(
            synth.0.borrow()[0].lines[1].text,
            "Gravity so strong that light stays."
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stubs a provider: each voice answers its own bytes, and every call is
    /// counted.
    struct Voices(std::cell::RefCell<Vec<(String, String)>>);
    impl Synth for Voices {
        fn synthesize(&self, _: &str, voice: &str, text: &str) -> Result<Vec<u8>, String> {
            self.0
                .borrow_mut()
                .push((voice.to_string(), text.to_string()));
            Ok(format!("{voice}|{text}").into_bytes())
        }
    }

    fn multilingual() -> (std::path::PathBuf, Value) {
        let dir = std::env::temp_dir().join(format!(
            "promo-speech-languages-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let doc = json!({
            "languages": { "source": "en", "targets": ["de", "ja", "fr"] },
            "resources": [ {
                "id": "r1", "kind": "audio", "filename": "r1.mp3", "duration": 2.0,
                "trimStart": 0.5,
                "speech": { "text": "Hello there", "provider": "openai", "voiceID": "alloy" },
                "localized": {
                    "de": { "speech": { "text": "Hallo zusammen", "provider": "elevenlabs",
                                         "voiceID": "anna" }, "by": "person" },
                    "ja": { "speech": { "text": "こんにちは" } }
                } } ]
        });
        (dir, doc)
    }

    /// Each language's take is its own: its own bytes under its own name, in
    /// its own entry, its own receipt, and the source's file untouched. A
    /// language with words and no voice is named, never voiced with the
    /// source's, and one with no words is left alone.
    #[test]
    fn a_language_has_a_take_of_its_own() {
        let (dir, mut doc) = multilingual();
        std::fs::write(dir.join("r1.mp3"), b"english bytes").unwrap();
        let all = choose_languages(&doc, Some(&json!("de,ja"))).unwrap();
        let measure = |_: &Path| -> Result<f64, String> { Ok(3.5) };
        let plan = plan_languages(&doc, &dir, &measure, &all);
        assert_eq!(plan.pending.len(), 1);
        assert_eq!(plan.pending[0].language.as_deref(), Some("de"));
        assert_eq!(plan.pending[0].provider, "elevenlabs");
        assert_eq!(plan.pending[0].characters, 14);
        assert_eq!(plan.no_voice, vec![("r1".to_string(), "ja".to_string())]);

        let synth = Voices(Default::default());
        let lines =
            settle_languages(&mut doc, &dir, &synth, &measure, &mut |_| Ok(()), &[], &all).unwrap();
        assert!(
            lines[0].starts_with("r1 (de): generated (3.50s)"),
            "{lines:?}"
        );
        assert_eq!(
            synth.0.borrow().as_slice(),
            [("anna".to_string(), "Hallo zusammen".to_string())]
        );
        assert_eq!(
            std::fs::read(dir.join("r1.de.mp3")).unwrap(),
            b"anna|Hallo zusammen"
        );
        assert_eq!(std::fs::read(dir.join("r1.mp3")).unwrap(), b"english bytes");
        let entry = &doc["resources"][0]["localized"]["de"];
        assert_eq!(entry["filename"], "r1.de.mp3");
        assert_eq!(entry["duration"], 3.5);
        assert_eq!(
            entry["speech"]["renderedHash"],
            fingerprint("elevenlabs", "anna", "Hallo zusammen")
        );
        assert_eq!(
            entry["by"], "person",
            "a take does not say who wrote the words"
        );
        let source = &doc["resources"][0];
        assert_eq!(source["filename"], "r1.mp3");
        assert_eq!(source["duration"], 2.0);
        assert_eq!(source["trimStart"], 0.5);
        assert!(source["speech"].get("renderedHash").is_none());

        // Bought once: the receipt holds per language.
        settle_languages(&mut doc, &dir, &synth, &measure, &mut |_| Ok(()), &[], &all).unwrap();
        assert_eq!(synth.0.borrow().len(), 1);
        // Only the words of that language spend again.
        doc["resources"][0]["localized"]["de"]["speech"]["text"] = json!("Hallo allerseits");
        let plan = plan_languages(&doc, &dir, &measure, &all);
        assert_eq!(plan.pending.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Unasked, a walk is the source: nothing is bought in ten languages by
    /// accident. A code off the list is refused before anything is spent.
    #[test]
    fn a_walk_is_the_source_unless_asked() {
        let (dir, doc) = multilingual();
        let measure = |_: &Path| -> Result<f64, String> { Ok(1.0) };
        assert_eq!(choose_languages(&doc, None).unwrap(), vec![None]);
        let plan = plan(&doc, &dir, &measure);
        assert_eq!(plan.pending.len(), 1);
        assert_eq!(plan.pending[0].language, None);
        assert_eq!(
            choose_languages(&doc, Some(&json!("all"))).unwrap(),
            vec![
                None,
                Some("de".to_string()),
                Some("ja".to_string()),
                Some("fr".to_string())
            ]
        );
        assert_eq!(
            choose_languages(&doc, Some(&json!(["en", "de"]))).unwrap(),
            vec![None, Some("de".to_string())]
        );
        let refused = choose_languages(&doc, Some(&json!("it"))).unwrap_err();
        assert!(refused.contains("en, de, ja, fr"), "{refused}");
        let plan = plan_languages(
            &doc,
            &dir,
            &measure,
            &choose_languages(&doc, Some(&json!("fr"))).unwrap(),
        );
        assert!(plan.pending.is_empty() && plan.no_voice.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// No key: a language gets a silent stand-in of its own, estimated in its
    /// own language, and no receipt, so the next walk with a key voices it.
    #[test]
    fn a_language_stands_in_on_its_own_file() {
        let (dir, mut doc) = multilingual();
        let de = vec![Some("de".to_string())];
        let lines = placehold_languages(
            &mut doc,
            &dir,
            &["elevenlabs".to_string()],
            &mut |_| Ok(()),
            &de,
        )
        .unwrap();
        assert!(
            lines[0].starts_with("r1 (de): silent placeholder"),
            "{lines:?}"
        );
        let entry = doc["resources"][0]["localized"]["de"].clone();
        assert_eq!(entry["speech"]["placeholder"], true);
        assert!(entry["speech"].get("renderedHash").is_none());
        assert!(dir.join("r1.de.mp3").is_file());
        assert!(doc["resources"][0]["speech"].get("placeholder").is_none());

        let measure = |_: &Path| -> Result<f64, String> { Ok(2.5) };
        let plan = plan_languages(&doc, &dir, &measure, &de);
        assert_eq!(plan.pending.len(), 1, "still owed");
        let synth = Voices(Default::default());
        settle_languages(&mut doc, &dir, &synth, &measure, &mut |_| Ok(()), &[], &de).unwrap();
        assert!(doc["resources"][0]["localized"]["de"]["speech"]
            .get("placeholder")
            .is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A take's word record has its own key, from its own bytes and words:
    /// voicing German leaves the source's record alone.
    #[test]
    fn each_take_keeps_its_own_word_record() {
        struct Timed;
        impl Synth for Timed {
            fn synthesize(&self, _: &str, _: &str, _: &str) -> Result<Vec<u8>, String> {
                unreachable!()
            }
            fn synthesize_timed(&self, _: &str, voice: &str, text: &str) -> Result<Take, String> {
                Ok(Take {
                    audio: format!("{voice}|{text}").into_bytes(),
                    spoken: Some(timing::Spoken {
                        source: promo_model::speech::TimingSource::Provider("stub".into()),
                        confidence: 1.0,
                        against: text.to_string(),
                        words: text
                            .split(' ')
                            .enumerate()
                            .map(|(i, word)| promo_model::speech::SpokenWord {
                                text: word.to_string(),
                                start: i as f64 * 0.2,
                                end: Some((i + 1) as f64 * 0.2),
                                chars: None,
                            })
                            .collect(),
                    }),
                    sung: None,
                    note: None,
                })
            }
        }
        let (dir, mut doc) = multilingual();
        let both = vec![None, Some("de".to_string())];
        let measure = |_: &Path| -> Result<f64, String> { Ok(1.0) };
        settle_languages(
            &mut doc,
            &dir,
            &Timed,
            &measure,
            &mut |_| Ok(()),
            &[],
            &both,
        )
        .unwrap();
        let english = promo_model::word_cache::lookup_in(&dir, &dir.join("r1.mp3"), "Hello there");
        let german =
            promo_model::word_cache::lookup_in(&dir, &dir.join("r1.de.mp3"), "Hallo zusammen");
        assert_eq!(english.unwrap().timing.words[0].text, "Hello");
        assert_eq!(german.unwrap().timing.words[0].text, "Hallo");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// What an app's own walk reads: the same rules, one row per take.
    #[test]
    fn the_takes_report_names_files_and_no_voice() {
        let (dir, doc) = multilingual();
        let rows = takes_json(
            &doc,
            &dir,
            &[Some("de".to_string()), Some("ja".to_string())],
        );
        let rows = rows.as_array().unwrap();
        let japanese = rows.iter().find(|r| r["language"] == "ja").unwrap();
        assert_eq!(japanese["noVoice"], true);
        assert_eq!(japanese["provider"], "openai");
        let german = rows.iter().find(|r| r["language"] == "de").unwrap();
        assert_eq!(german["filename"], "r1.de.mp3");
        assert_eq!(german["settled"], false);
        assert_eq!(german["voiceID"], "anna");

        // A person's recording is not owed, and is never voiced over.
        let mut doc = doc;
        doc["resources"][0]["localized"]["ja"]["filename"] = json!("mine.m4a");
        let japanese = vec![Some("ja".to_string())];
        let rows = takes_json(&doc, &dir, &japanese);
        assert_eq!(rows[0]["recorded"], true, "{rows}");
        assert_eq!(rows[0]["settled"], true);
        let measure = |_: &Path| -> Result<f64, String> { Ok(1.0) };
        let plan = plan_languages(&doc, &dir, &measure, &japanese);
        assert!(plan.pending.is_empty() && plan.no_voice.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;

    /// The receipt hash must be the Swift one, byte for byte — receipts
    /// written by the app hold here and vice versa. The vector is
    /// sha256("openai|alloy|Built for large worksheets").
    #[test]
    fn the_fingerprint_matches_the_apps() {
        assert_eq!(
            fingerprint("openai", "alloy", "Built for large worksheets"),
            "4192c5b5627c4125a718a4c8dd644730a409166b28c045cc35c6f0cc073cca3b"
        );
    }

    #[test]
    fn language_names_cover_the_rosters_and_fall_back_to_the_code() {
        assert_eq!(language_name("ru"), "Russian");
        assert_eq!(language_name("ru-RU"), "Russian");
        assert_eq!(language_name("EN"), "English");
        assert_eq!(language_name("xx"), "xx");
    }

    struct Fake;
    impl Synth for Fake {
        fn synthesize(&self, _: &str, _: &str, _: &str) -> Result<Vec<u8>, String> {
            Ok(b"ID3fake".to_vec())
        }
    }

    fn script() -> Value {
        json!({ "resources": [
            { "id": "V1", "kind": "audio", "filename": "voice.mp3", "displayName": "V",
              "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
              "trimStart": 0.5, "trimEnd": 1.0,
              "speech": { "text": "Hello there", "provider": "openai", "voiceID": "alloy" } },
            { "id": "Q", "kind": "caption", "filename": "", "displayName": "quiet", "addedAt": 0,
              "speech": { "text": "   " } }
        ] })
    }

    #[test]
    fn a_local_take_is_wav_and_replaces_its_silent_stand_in() {
        let dir = std::env::temp_dir().join(format!("speech-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = json!({ "resources": [
            { "id": "L", "kind": "audio", "displayName": "L", "addedAt": 0,
              "speech": { "text": "Hello there", "provider": "local" } }
        ] });
        let mut persist = |_: &Value| Ok(());
        // No voice installed yet: the stand-in is a silent MP3, named as one.
        placehold(&mut doc, &dir, &["local".to_string()], &mut persist).unwrap();
        assert_eq!(doc["resources"][0]["filename"], "narration-L.mp3");
        assert!(dir.join("narration-L.mp3").is_file());
        assert_eq!(
            doc["resources"][0]["speech"]["voiceID"],
            LOCAL_DEFAULT_VOICE
        );
        // The real take is WAV under its own name, and the stand-in goes.
        settle(&mut doc, &dir, &Fake, &|_| Ok(1.5), &mut persist).unwrap();
        assert_eq!(doc["resources"][0]["filename"], "narration-L.wav");
        assert!(dir.join("narration-L.wav").is_file());
        assert!(!dir.join("narration-L.mp3").exists());
        assert!(doc["resources"][0]["speech"].get("placeholder").is_none());
        // A cloud provider's take goes back to .mp3; a recording stays as named.
        assert_eq!(
            with_audio_extension("narration-L.wav", "mp3"),
            "narration-L.mp3"
        );
        assert_eq!(with_audio_extension("take.m4a", "wav"), "take.m4a");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_receipt_holds_and_unchanged_text_never_spends_twice() {
        let dir = std::env::temp_dir().join(format!("promo-speech-settle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let resources = dir.join("Resources");
        let measure = |_: &Path| Ok(2.5);
        let mut doc = script();
        let mut nop = |_: &Value| Ok(());
        let first = settle(&mut doc, &resources, &Fake, &measure, &mut nop).unwrap();
        assert!(first[0].contains("generated"), "{first:?}");
        assert!(resources.join("voice.mp3").is_file());
        let v1 = &doc["resources"][0];
        assert_eq!(v1["duration"], json!(2.5));
        assert_eq!(v1["kind"], json!("audio"));
        assert!(
            v1.get("trimStart").is_none(),
            "a fresh take voids old trims"
        );
        assert_eq!(
            v1["speech"]["renderedHash"],
            json!(fingerprint("openai", "alloy", "Hello there"))
        );

        let second = settle(&mut doc, &resources, &Fake, &measure, &mut nop).unwrap();
        assert!(second[0].contains("reused"), "{second:?}");
        assert!(second.last().unwrap().contains("0 newly synthesized"));

        doc["resources"][0]["speech"]["text"] = json!("Hello again");
        let third = settle(&mut doc, &resources, &Fake, &measure, &mut nop).unwrap();
        assert!(
            third[0].contains("generated"),
            "editing the words spends again"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Google take from a marked voice is a WAV, named one; an older
    /// take of it settled under its .mp3 name is reused, not bought again.
    #[test]
    fn a_marked_google_take_is_wav_and_an_older_mp3_take_stands() {
        assert_eq!(take_extension("google", "en-US-Neural2-F"), "wav");
        assert_eq!(take_extension("google", "en-US-Chirp3-HD-Kore"), "mp3");
        assert_eq!(take_extension("local", LOCAL_DEFAULT_VOICE), "wav");
        assert_eq!(take_extension("elevenlabs", "v"), "mp3");
        let dir = std::env::temp_dir().join(format!("promo-speech-gwav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let resources = dir.join("Resources");
        std::fs::create_dir_all(&resources).unwrap();
        let measure = |_: &Path| Ok(2.0);
        let mut nop = |_: &Value| Ok(());
        let voice = "en-US-Neural2-F";
        std::fs::write(resources.join("n.mp3"), b"ID3old").unwrap();
        let mut doc = json!({ "resources": [
            { "id": "G", "kind": "audio", "filename": "n.mp3", "displayName": "g", "addedAt": 0,
              "speech": { "text": "Hello there", "provider": "google", "voiceID": voice,
                          "renderedHash": fingerprint("google", voice, "Hello there") } }
        ] });
        let reused = settle(&mut doc, &resources, &Fake, &measure, &mut nop).unwrap();
        assert!(reused[0].contains("reused"), "{reused:?}");
        assert_eq!(doc["resources"][0]["filename"], "n.mp3");
        doc["resources"][0]["speech"]["text"] = json!("Hello again");
        let fresh = settle(&mut doc, &resources, &Fake, &measure, &mut nop).unwrap();
        assert!(fresh[0].contains("generated"), "{fresh:?}");
        assert_eq!(doc["resources"][0]["filename"], "n.wav");
        assert!(resources.join("n.wav").is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The plan names what a walk would buy, keys are checked against it
    /// before anything is bought, and every bought receipt is persisted
    /// at once — so a failure on the third narration cannot make the next
    /// call pay for the first two again.
    #[test]
    fn keys_are_checked_first_and_receipts_survive_a_failure_mid_walk() {
        let dir = std::env::temp_dir().join(format!("promo-speech-midwalk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let resources = dir.join("Resources");
        let measure = |_: &Path| Ok(1.0);
        let mut doc = json!({ "resources": [
            { "id": "A", "kind": "audio", "filename": "a.mp3", "displayName": "a", "addedAt": 0,
              "speech": { "text": "first", "provider": "openai", "voiceID": "alloy" } },
            { "id": "B", "kind": "audio", "filename": "b.mp3", "displayName": "b", "addedAt": 0,
              "speech": { "text": "second", "provider": "elevenlabs", "voiceID": "v" } },
            { "id": "C", "kind": "audio", "filename": "c.mp3", "displayName": "c", "addedAt": 0,
              "speech": { "text": "third", "provider": "openai", "voiceID": "alloy" } }
        ] });
        let first = plan(&doc, &resources, &measure);
        assert_eq!(first.settled, 0);
        assert_eq!(
            first.providers(),
            vec!["openai".to_string(), "elevenlabs".to_string()]
        );
        let keys = FixedKeys(vec![("openai".into(), "k".into())]);
        assert_eq!(missing_keys(&first, &keys), vec!["elevenlabs".to_string()]);

        // A synth that refuses the second provider: the first receipt is
        // persisted before the refusal surfaces.
        struct Picky;
        impl Synth for Picky {
            fn synthesize(&self, provider: &str, _: &str, _: &str) -> Result<Vec<u8>, String> {
                if provider == "elevenlabs" {
                    Err("elevenlabs said no".into())
                } else {
                    Ok(b"ID3ok".to_vec())
                }
            }
        }
        let mut persisted: Vec<Value> = Vec::new();
        let err = settle(&mut doc, &resources, &Picky, &measure, &mut |d| {
            persisted.push(d.clone());
            Ok(())
        })
        .unwrap_err();
        assert!(err.contains("elevenlabs said no"), "{err}");
        assert_eq!(persisted.len(), 1, "the one bought narration was persisted");
        assert_eq!(
            persisted[0]["resources"][0]["speech"]["renderedHash"],
            json!(fingerprint("openai", "alloy", "first"))
        );
        // Re-planning finds A settled and only B and C pending.
        let again = plan(&doc, &resources, &measure);
        assert_eq!(again.settled, 1);
        assert_eq!(
            again
                .pending
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec!["B", "C"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A placeholder carries estimated word times in the take format,
    /// flagged — for exactly the file it wrote — and no receipt.
    #[test]
    fn placeholder_record_is_flagged_estimated() {
        let dir = std::env::temp_dir().join(format!("speech-ph-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = script();
        placehold(&mut doc, &dir, &["openai".to_string()], &mut |_| Ok(())).unwrap();
        let file = dir.join("voice.mp3");
        let found = promo_model::word_cache::lookup_in(&dir, &file, "Hello there").unwrap();
        assert!(!found.stale);
        let timing = found.timing;
        assert!(timing.estimated);
        assert_eq!(timing.source, promo_model::speech::TimingSource::Estimate);
        assert_eq!(timing.words.len(), 2);
        assert_eq!(
            timing.duration,
            doc["resources"][0]["duration"].as_f64().unwrap()
        );
        assert!((timing.words[1].end - (timing.duration - 0.2)).abs() < 2e-6);
        assert_eq!(timing.audio.filename, "voice.mp3");
        assert!(doc["resources"][0]["speech"].get("renderedHash").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real take is new bytes: the stand-in's record goes with the
    /// stand-in — but not a byte-identical sibling's.
    #[test]
    fn real_take_replaces_placeholder_record() {
        let dir = std::env::temp_dir().join(format!("speech-ph-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = script();
        // A second narration of the same length: byte-identical silence.
        doc["resources"][1] = json!({ "id": "W", "kind": "audio", "filename": "twin.mp3",
            "displayName": "W", "addedAt": 0,
            "speech": { "text": "Hello where", "provider": "elevenlabs", "voiceID": "v" } });
        let both = ["openai".to_string(), "elevenlabs".to_string()];
        placehold(&mut doc, &dir, &both, &mut |_| Ok(())).unwrap();
        let silent = promo_model::media_cache::source_of(&dir.join("voice.mp3")).unwrap();
        let twin = promo_model::media_cache::source_of(&dir.join("twin.mp3")).unwrap();
        assert_eq!(
            silent.sha256, twin.sha256,
            "the fixture needs identical silence"
        );
        assert_eq!(
            promo_model::word_cache::records_for_in(&dir, &silent.sha256).len(),
            2
        );
        // Only the openai narration is voiced; the twin stays a stand-in.
        let skip = ["elevenlabs".to_string()];
        settle_except(&mut doc, &dir, &Fake, &|_| Ok(1.0), &mut |_| Ok(()), &skip).unwrap();
        let left = promo_model::word_cache::records_for_in(&dir, &silent.sha256);
        assert_eq!(left.len(), 1, "only the voiced one's record went");
        assert_eq!(left[0].1.script, "Hello where");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A provider's word times are irreproducible: the walk stores them
    /// beside the take BEFORE the receipt that says the take is paid for.
    #[test]
    fn timing_is_stored_before_the_receipt() {
        struct Timed;
        impl Synth for Timed {
            fn synthesize(&self, _: &str, _: &str, _: &str) -> Result<Vec<u8>, String> {
                Ok(b"ID3timed".to_vec())
            }
            fn synthesize_timed(&self, _: &str, _: &str, text: &str) -> Result<Take, String> {
                let words = promo_model::speech::tokenize(text)
                    .words
                    .iter()
                    .enumerate()
                    .map(|(i, w)| promo_model::speech::SpokenWord {
                        text: w.text.clone(),
                        start: 0.1 + i as f64 * 0.5,
                        end: Some(0.5 + i as f64 * 0.5),
                        chars: Some(w.chars),
                    })
                    .collect();
                Ok(Take {
                    audio: b"ID3timed".to_vec(),
                    spoken: Some(Spoken {
                        words,
                        source: promo_model::speech::TimingSource::Provider("fake".into()),
                        confidence: 1.0,
                        against: text.to_string(),
                    }),
                    sung: None,
                    note: None,
                })
            }
        }
        let dir = std::env::temp_dir().join(format!("speech-timed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = script();
        let mut persisted = 0;
        let report = settle(&mut doc, &dir, &Timed, &|_| Ok(1.2), &mut |d| {
            let file = dir.join("voice.mp3");
            let found = promo_model::word_cache::lookup_in(&dir, &file, "Hello there")
                .expect("the record exists when the receipt is persisted");
            assert_eq!(found.timing.words[1].start, 0.6);
            assert!(d["resources"][0]["speech"]["renderedHash"].is_string());
            persisted += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(persisted, 1);
        assert!(
            report[0].contains("timed by provider:fake (2 words)"),
            "{report:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_traversal_filename_is_refused_before_spending() {
        struct Never;
        impl Synth for Never {
            fn synthesize(&self, _: &str, _: &str, _: &str) -> Result<Vec<u8>, String> {
                panic!("must not be asked")
            }
        }
        let dir = std::env::temp_dir().join(format!("promo-speech-refuse-{}", std::process::id()));
        let mut doc = script();
        doc["resources"][0]["filename"] = json!("../escape.mp3");
        let err = settle(
            &mut doc,
            &dir.join("Resources"),
            &Never,
            &|_| Ok(1.0),
            &mut |_| Ok(()),
        )
        .unwrap_err();
        assert!(err.contains("plain file name"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a song asked for, by provider|model|prompt.
    struct Songs(std::cell::RefCell<Vec<String>>);
    impl Synth for Songs {
        fn synthesize(&self, provider: &str, voice: &str, text: &str) -> Result<Vec<u8>, String> {
            self.0
                .borrow_mut()
                .push(format!("{provider}|{voice}|{text}"));
            Ok(b"ID3song".to_vec())
        }
        fn synthesize_timed(
            &self,
            provider: &str,
            voice: &str,
            text: &str,
        ) -> Result<Take, String> {
            Ok(Take {
                audio: self.synthesize(provider, voice, text)?,
                sung: Some("[Chorus]\nСвітло, світло".into()),
                ..Take::default()
            })
        }
    }

    fn song(speech: Value) -> Value {
        json!({ "languages": { "source": "uk", "targets": ["en"] }, "resources": [
            { "id": "S1", "kind": "audio", "filename": "", "displayName": "Song",
              "addedAt": 0, "speech": speech } ] })
    }

    /// A song is one prompt — style, length, the language it is sung in,
    /// the lyrics — and its receipt is bought under all of it, on the
    /// person's Google key.
    #[test]
    fn a_song_asks_lyria_in_words_and_its_receipt_covers_the_style() {
        let dir = std::env::temp_dir().join(format!("promo-speech-song-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = song(json!({ "provider": "lyria", "text": "[Chorus]\nСвітло",
                                   "style": "upbeat synth-pop, 118 BPM", "seconds": 45 }));
        let measure = |_: &Path| Ok(45.0);
        let keys = FixedKeys(vec![("google".into(), "g-test".into())]);
        let plan = plan(&doc, &dir, &measure);
        assert_eq!(plan.pending.len(), 1);
        assert_eq!(plan.pending[0].voice, SONG_MODEL, "lyria-3.5 unless chosen");
        assert!(
            missing_keys(&plan, &keys).is_empty(),
            "a song spends the Google key"
        );
        assert_eq!(
            missing_keys(&plan, &FixedKeys(vec![])),
            vec!["lyria".to_string()]
        );
        assert!(keys::missing_key_message("lyria").contains("key set google"));

        let synth = Songs(Default::default());
        let report = settle(&mut doc, &dir, &synth, &measure, &mut |_| Ok(())).unwrap();
        assert!(report[0].contains("generated (45.00s)"), "{report:?}");
        assert_eq!(
            synth.0.borrow().as_slice(),
            [
                "lyria|lyria-3.5|upbeat synth-pop, 118 BPM\nLength: about 45 seconds.\n\
              Vocals sung in Ukrainian.\n\nLyrics:\n[Chorus]\nСвітло"
            ]
        );
        let take = &doc["resources"][0];
        assert_eq!(take["filename"], "narration-S1.mp3");
        assert_eq!(take["speech"]["voiceID"], SONG_MODEL);
        assert_eq!(
            take["speech"]["sung"], "[Chorus]\nСвітло, світло",
            "what Lyria says it sang is kept beside the take"
        );

        // Settled: asked again, nothing is bought.
        settle(&mut doc, &dir, &synth, &measure, &mut |_| Ok(())).unwrap();
        assert_eq!(synth.0.borrow().len(), 1);
        // Another style is another song.
        doc["resources"][0]["speech"]["style"] = json!("slow piano ballad");
        settle(&mut doc, &dir, &synth, &measure, &mut |_| Ok(())).unwrap();
        assert_eq!(synth.0.borrow().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// No lyrics is an instrumental, not nothing; the clip model is always
    /// 30 s, so a length is not asked of it; a song never gets a silent
    /// stand-in, which is estimated from spoken words.
    #[test]
    fn an_instrumental_song_is_owed_and_never_stood_in_for() {
        let dir = std::env::temp_dir().join(format!("promo-speech-instr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut doc = song(json!({ "provider": "lyria", "voiceID": SONG_CLIP_MODEL,
                                   "style": "calm lo-fi", "seconds": 45 }));
        let measure = |_: &Path| Ok(30.0);
        assert_eq!(plan(&doc, &dir, &measure).pending.len(), 1);
        assert_eq!(
            song_request(&doc["resources"][0]["speech"], SONG_CLIP_MODEL, Some("uk")).unwrap(),
            "calm lo-fi\nInstrumental only, no vocals."
        );
        let report = placehold(&mut doc, &dir, &["lyria".to_string()], &mut |_| Ok(())).unwrap();
        assert!(report[0].contains("no stand-in"), "{report:?}");
        assert!(doc["resources"][0]["speech"].get("placeholder").is_none());
        // Neither lyrics nor style: nothing asked.
        let silent = song(json!({ "provider": "lyria" }));
        assert!(plan(&silent, &dir, &measure).pending.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
