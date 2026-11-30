//! `promo story` (issue #41): a dialogue show from one data file. An
//! episode is scenes of illustrated lines — a still per scene, voice lines
//! in order, a camera that lands on words, tags and stickers that pop on
//! words, particles — bookended by a title over a song hook and the song
//! itself, cut 16:9 or 9:16 from the same data. Everything it writes is
//! the ordinary format, timed by speech positions the project re-times
//! itself: lines chained with `after` and played out (`fitContent`), a
//! scene `during` its own lines, every pop and move at a word. No seconds
//! are written that a new take would leave wrong, so editing the result
//! by hand is editing a project, not a generated artefact.
//!
//! One file, both cuts: any object in the spec may carry `"tall": {…}`
//! (or `"wide": {…}`), whose fields replace its own in that cut — a scene's
//! picture, its lines, its camera; the title card's place; the hook's
//! words.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::{stage_into_resources, stickers, write_metadata, Probe};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorySpec {
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub title: Option<Card>,
    #[serde(default)]
    pub hook: Option<Song>,
    #[serde(default)]
    pub song: Option<Song>,
    pub scenes: Vec<Scene>,
    /// The scenes the tall cut keeps, by number; all when absent.
    #[serde(default)]
    pub reel: Option<Vec<u32>>,
    #[serde(default)]
    pub end: Option<Card>,
    /// Every line's playback speed, pitch kept (a line's own wins).
    #[serde(default)]
    pub voice_speed: Option<f64>,
    /// Music under the whole show, ducked under every line.
    #[serde(default)]
    pub bed: Option<Bed>,
    /// The fields the spec carries that promo story does not read, by
    /// path (`hook.fade`, `scenes[].lines[].who`): named in the build's
    /// answer rather than dropped in silence (issue #44).
    #[serde(skip)]
    pub ignored: Vec<String>,
}

/// The title or end card: words on an index card, at `pos` (a corner name,
/// default C) over its own picture `img` when it has one.
#[derive(Debug, Clone, Deserialize)]
pub struct Card {
    pub text: String,
    #[serde(default)]
    pub sub: Option<String>,
    #[serde(default)]
    pub img: Option<String>,
    #[serde(default)]
    pub pos: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    pub file: String,
    /// The stretch of the file to play, seconds (one file can be both the
    /// hook and the song).
    #[serde(default)]
    pub trim_start: Option<f64>,
    #[serde(default)]
    pub trim_end: Option<f64>,
    /// The hook's words.
    #[serde(default)]
    pub lyric: Option<String>,
    /// Seconds it fades out over at its end. On the hook this is the tail
    /// after the phrase: what follows comes in 0.6 s into it, and the
    /// title card comes down as the first scene comes up (issue #44).
    #[serde(default)]
    pub fade_out: Option<f64>,
    /// The song's lines, in order.
    #[serde(default)]
    pub lines: Vec<String>,
    /// What the song provider says it sang (Lyria's text part, `[2.1:]`
    /// line stamps and all), or the path of a file holding it: its stamps
    /// time the lines (issue #32).
    #[serde(default)]
    pub sung: Option<String>,
    /// Pictures shown over the song, one after another across its lines.
    #[serde(default)]
    pub stills: Vec<String>,
    /// Pops on the song's words.
    #[serde(default)]
    pub pops: Vec<Pop>,
    /// A `pulse` generator for every still (the format's own block).
    #[serde(default)]
    pub pulse: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Bed {
    pub file: String,
    /// 0–1, the format's squared taper (0.35 ≈ −18 dB).
    #[serde(default)]
    pub volume: Option<f64>,
    /// How far a line ducks it, dB (default −10).
    #[serde(default)]
    pub duck: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Scene {
    pub n: u32,
    pub img: String,
    pub lines: Vec<Line>,
    #[serde(default)]
    pub cam: Vec<Cam>,
    #[serde(default)]
    pub pops: Vec<Pop>,
    #[serde(default)]
    pub fx: Vec<Fx>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Line {
    pub id: String,
    pub file: String,
    pub text: String,
    #[serde(default)]
    pub speed: Option<f64>,
}

/// The camera: `from` is where it starts, `[centre x, centre y, height]`
/// of the picture (0–1); each later one moves to `vp` over `ramp` seconds
/// from the word `at`.
#[derive(Debug, Clone, Deserialize)]
pub struct Cam {
    #[serde(default)]
    pub from: Option<[f64; 3]>,
    #[serde(default)]
    pub at: Option<String>,
    #[serde(default)]
    pub vp: Option<[f64; 3]>,
    #[serde(default)]
    pub ramp: Option<f64>,
}

/// Something that pops in on the word `at`: a `tag` (the default when there
/// is text), a `card`, a `shout` (big bare words), or a `sticker` by name
/// (`"brain"`, or `"heart accent=B0522F"`), at a corner `pos` or `on` a
/// point of the scene's picture; `sfx` a sound played with it.
#[derive(Debug, Clone, Deserialize)]
pub struct Pop {
    pub at: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub sub: Option<String>,
    #[serde(default)]
    pub sticker: Option<String>,
    #[serde(default)]
    pub pos: Option<String>,
    #[serde(default)]
    pub on: Option<[f64; 2]>,
    #[serde(default)]
    pub hold: Option<f64>,
    #[serde(default)]
    pub sfx: Option<String>,
}

/// Particles from the word `at`: `recipe` a preset (stars, dust, embers…).
#[derive(Debug, Clone, Deserialize)]
pub struct Fx {
    pub at: String,
    #[serde(default)]
    pub recipe: Option<String>,
    #[serde(default, rename = "for")]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub on: Option<[f64; 2]>,
}

/// The look: paper, ink, accent, the caption font.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Theme {
    #[serde(default = "Theme::background")]
    pub background: String,
    #[serde(default = "Theme::ink")]
    pub ink: String,
    #[serde(default = "Theme::accent")]
    pub accent: String,
    #[serde(default)]
    pub font: Option<String>,
    /// Karaoke captions under every line. Default on.
    #[serde(default = "Theme::yes")]
    pub captions: bool,
}

impl Theme {
    fn background() -> String {
        "1E1A17".into()
    }
    fn ink() -> String {
        "2A1F1A".into()
    }
    fn accent() -> String {
        "B0522F".into()
    }
    fn yes() -> bool {
        true
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme {
            background: Theme::background(),
            ink: Theme::ink(),
            accent: Theme::accent(),
            font: None,
            captions: true,
        }
    }
}

/// Which way the show is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// 1920×1080.
    Wide,
    /// 1080×1920, the scenes `reel` names, every `tall` override applied.
    Tall,
}

impl Cut {
    pub fn parse(s: &str) -> Result<Cut, String> {
        match s {
            "wide" => Ok(Cut::Wide),
            "tall" => Ok(Cut::Tall),
            other => Err(format!("cut `{other}` — wide or tall")),
        }
    }
    fn canvas(self) -> (f64, f64) {
        match self {
            Cut::Wide => (1920.0, 1080.0),
            Cut::Tall => (1080.0, 1920.0),
        }
    }
    fn key(self) -> &'static str {
        match self {
            Cut::Wide => "wide",
            Cut::Tall => "tall",
        }
    }
}

/// The spec as one cut sees it: every object's `tall` (or `wide`) fields
/// laid over its own, the other cut's dropped. A scene's `"tall": {"img":
/// "v01", "lines": […]}` is that scene in the reel.
pub fn for_cut(mut spec: Value, cut: Cut) -> Value {
    fn walk(v: &mut Value, mine: &str, other: &str) {
        match v {
            Value::Object(map) => {
                map.remove(other);
                if let Some(Value::Object(over)) = map.remove(mine) {
                    for (k, val) in over {
                        map.insert(k, val);
                    }
                }
                for child in map.values_mut() {
                    walk(child, mine, other);
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(item, mine, other);
                }
            }
            _ => {}
        }
    }
    let other = match cut {
        Cut::Wide => "tall",
        Cut::Tall => "wide",
    };
    walk(&mut spec, cut.key(), other);
    spec
}

/// The spec as `cut` sees it, from its JSON text.
pub fn parse(text: &str, cut: Cut) -> Result<StorySpec, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut ignored: Vec<String> = Vec::new();
    let mut spec: StorySpec = serde_ignored::deserialize(for_cut(value, cut), |path| {
        // One entry per field, not per scene: list positions collapse,
        // and an optional field's `?` step goes.
        let named = path
            .to_string()
            .split('.')
            .filter(|part| *part != "?")
            .map(|part| {
                if part.chars().all(|c| c.is_ascii_digit()) {
                    "[]"
                } else {
                    part
                }
            })
            .collect::<Vec<_>>()
            .join(".")
            .replace(".[]", "[]");
        if !ignored.contains(&named) {
            ignored.push(named);
        }
    })
    .map_err(|e| e.to_string())?;
    spec.ignored = ignored;
    Ok(spec)
}

/// A file the spec names, relative to the spec's folder; an image may be
/// named by its stem (`s01`), found as png, jpg or jpeg there, or in
/// `img/` (`img_v/` first for the tall cut).
fn find(base: &Path, name: &str, image: bool, tall: bool) -> Result<PathBuf, String> {
    let direct = base.join(name);
    if direct.is_file() {
        return Ok(direct);
    }
    if image && Path::new(name).extension().is_none() {
        let dirs: Vec<PathBuf> = if tall {
            vec![base.join("img_v"), base.join("img"), base.to_path_buf()]
        } else {
            vec![base.join("img"), base.to_path_buf()]
        };
        for dir in dirs {
            for ext in ["png", "jpg", "jpeg", "webp"] {
                let path = dir.join(format!("{name}.{ext}"));
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
    }
    Err(format!("{}: not found", direct.display()))
}

/// The words a pop or a move may land on: the takes that say them, each by
/// the layer that plays it.
struct Words {
    takes: Vec<(String, String)>,
    what: String,
}

impl Words {
    fn bare(w: &str) -> String {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    }

    /// The first take that says `word`, as a speech position.
    fn at(&self, word: &str, offset: f64) -> Result<Value, String> {
        let wanted = Words::bare(word);
        let (layer, _) = self
            .takes
            .iter()
            .find(|(_, text)| text.split_whitespace().any(|w| Words::bare(w) == wanted))
            .ok_or_else(|| format!("{}: no line says \"{word}\"", self.what))?;
        let mut position = json!({ "word": word, "of": layer });
        if offset != 0.0 {
            position["offset"] = json!(offset);
        }
        Ok(position)
    }
}

/// `[centre x, centre y, height]` of a picture of `image` aspect, as the
/// viewport window that shows it on a canvas of `canvas` aspect.
pub fn window(view: [f64; 3], image: f64, canvas: f64) -> [f64; 4] {
    let mut h = view[2].clamp(0.05, 1.0);
    let mut w = h * canvas / image.max(1e-6);
    if w > 1.0 {
        h /= w;
        w = 1.0;
    }
    let x = (view[0] - w / 2.0).clamp(0.0, 1.0 - w);
    let y = (view[1] - h / 2.0).clamp(0.0, 1.0 - h);
    let r = |v: f64| (v * 10_000.0).round() / 10_000.0;
    [r(x), r(y), r(w), r(h)]
}

/// The anchor and inward offset of a corner name: TL, T (TC), TR, L (ML),
/// C, R (MR), BL, B (BC), BR.
fn corner(pos: Option<&str>, margin: f64) -> (&'static str, [f64; 2]) {
    match pos.unwrap_or("C").to_uppercase().as_str() {
        "TL" => ("topLeft", [margin, margin]),
        "T" | "TC" => ("top", [0.0, margin]),
        "TR" => ("topRight", [-margin, margin]),
        "L" | "ML" | "LC" => ("left", [margin, 0.0]),
        "R" | "MR" | "RC" => ("right", [-margin, 0.0]),
        "BL" => ("bottomLeft", [margin, -margin]),
        "B" | "BC" => ("bottom", [0.0, -margin]),
        "BR" => ("bottomRight", [-margin, -margin]),
        _ => ("center", [0.0, 0.0]),
    }
}

/// Whether a corner name sits on a side, where a card shares the frame
/// with the picture and must stay narrower.
fn on_a_side(pos: Option<&str>) -> bool {
    pos.is_some_and(|p| {
        let p = p.to_uppercase();
        p.contains('L') || p.contains('R')
    })
}

/// `text` in as few lines as keep each near `per_line` characters (three at
/// most), broken at words so the lines come out about equally long.
pub fn balanced_lines(text: &str, per_line: usize) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let total: usize = text.chars().count();
    let count = total
        .div_ceil(per_line.max(1))
        .clamp(1, 3)
        .min(words.len().max(1));
    if count <= 1 {
        return vec![words.join(" ")];
    }
    // Greedy against an even share: a line closes when adding the next word
    // would take it further past its share than stopping short of it.
    let share = total as f64 / count as f64;
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for (i, word) in words.iter().enumerate() {
        let left_after = words.len() - i;
        let lines_left = count - lines.len();
        let with =
            current.chars().count() + word.chars().count() + usize::from(!current.is_empty());
        let over = with as f64 - share;
        let under = share - current.chars().count() as f64;
        if !current.is_empty() && lines_left > 1 && (over > under || left_after < lines_left) {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    lines.push(current);
    lines
}

/// A lyric written as one text, its lines (a line per sentence).
fn lyric_lines(lyric: &str) -> Vec<String> {
    lyric
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

/// Whether the hook's stretch of the file lies inside the song's (an open
/// end runs to the file's end).
fn hook_inside(hook: &Song, song: &Song) -> bool {
    let end = |s: &Song| s.trim_end.unwrap_or(f64::INFINITY);
    song.trim_start.unwrap_or(0.0) <= hook.trim_start.unwrap_or(0.0) + 1e-9
        && end(hook) <= end(song) + 1e-9
}

/// A lyric's lines as one transcript, each a sentence.
fn as_sentences(lines: &[String]) -> String {
    lines
        .iter()
        .map(|l| {
            let l = l.trim();
            if l.ends_with(['.', '!', '?']) {
                l.to_string()
            } else {
                format!("{}.", l.trim_end_matches([',', ';', ':']))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Builds the show into `out` (a new `.promo` folder) from `spec`, its
/// files found beside `base`.
pub fn build(
    spec: &StorySpec,
    base: &Path,
    out: &Path,
    cut: Cut,
    theme: &Theme,
    probe: Probe,
    excerpt: Option<Excerpt>,
) -> Result<String, String> {
    build_within(spec, base, out, cut, theme, probe, excerpt, None)
}

/// Writes the stretch `start`..`end` (seconds, `None` to the end) of a
/// sound file as a WAV of its own (`promo_media::dsp::excerpt_wav`): the
/// host's, as the probe is.
pub type Excerpt<'a> = &'a dyn Fn(&Path, f64, Option<f64>, &Path) -> Result<(), String>;

/// What the recipe has staged so far: resources, and each source file's
/// resource so a file named twice is one resource.
struct Staged<'a> {
    out: &'a Path,
    probe: Probe<'a>,
    resources: Vec<Value>,
    by_file: HashMap<PathBuf, (String, Option<f64>)>,
}

impl Staged<'_> {
    /// `source` as resource `id` (or the resource it already is), with
    /// `extra` fields; its pixel size and length.
    fn add(
        &mut self,
        source: &Path,
        id: &str,
        extra: Value,
    ) -> Result<(String, f64, f64, Option<f64>), String> {
        self.add_as(source, id, extra, true)
    }

    /// [`Staged::add`]; `shared: false` stages a copy of its own, a
    /// resource another may not reuse (a take whose words are its own).
    fn add_as(
        &mut self,
        source: &Path,
        id: &str,
        extra: Value,
        shared: bool,
    ) -> Result<(String, f64, f64, Option<f64>), String> {
        let key = std::fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
        if let Some((known, duration)) = self.by_file.get(&key).filter(|_| shared) {
            let record = self
                .resources
                .iter_mut()
                .find(|r| r["id"] == known.as_str());
            if let (Some(record), Some(object)) = (record, extra.as_object()) {
                for (k, v) in object {
                    record[k] = v.clone();
                }
            }
            return Ok((known.clone(), 1.0, 1.0, *duration));
        }
        let info = (self.probe)(source, false);
        let filename = stage_into_resources(self.out, source, &info)?;
        let mut record = json!({
            "id": id, "kind": "image", "filename": filename,
            "displayName": source.file_stem().unwrap_or_default().to_string_lossy(),
            "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
        });
        if let Some((w, h)) = info.pixels {
            record["pixelWidth"] = json!(w);
            record["pixelHeight"] = json!(h);
        }
        if let Some(object) = extra.as_object() {
            for (k, v) in object {
                record[k] = v.clone();
            }
        }
        if let Some(d) = info.duration.filter(|_| record["kind"] == "audio") {
            record["duration"] = json!(d);
        }
        let size = info.pixels.unwrap_or((1.0, 1.0));
        self.resources.push(record);
        if shared {
            self.by_file.insert(key, (id.to_string(), info.duration));
        }
        Ok((id.to_string(), size.0, size.1, info.duration))
    }

    /// A named stretch of resource `id`'s file; the cut's id.
    fn cut(
        &mut self,
        id: &str,
        name: &str,
        start: Option<f64>,
        end: Option<f64>,
    ) -> Option<String> {
        if start.is_none() && end.is_none() {
            return None;
        }
        let record = self.resources.iter_mut().find(|r| r["id"] == id)?;
        let length = record["duration"].as_f64();
        let cut_id = format!("{id}-{name}");
        let cut = json!({
            "id": cut_id, "name": name,
            "trimStart": start.unwrap_or(0.0),
            "trimEnd": end.or(length).unwrap_or(f64::MAX),
        });
        match record["mediaCuts"].as_array_mut() {
            Some(cuts) => cuts.push(cut),
            None => record["mediaCuts"] = json!([cut]),
        }
        Some(cut_id)
    }
}

/// [`build`], every file the spec names refused unless it lies under
/// `root` (the server's served folder) when one is given.
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub fn build_within(
    spec: &StorySpec,
    base: &Path,
    out: &Path,
    cut: Cut,
    theme: &Theme,
    probe: Probe,
    excerpt: Option<Excerpt>,
    root: Option<&Path>,
) -> Result<String, String> {
    let root = root
        .map(|r| std::fs::canonicalize(r).map_err(|e| format!("--root: {e}")))
        .transpose()?;
    let find = |name: &str, image: bool, tall: bool| -> Result<PathBuf, String> {
        let found = find(base, name, image, tall)?;
        if let Some(root) = &root {
            let real = std::fs::canonicalize(&found).map_err(|e| format!("{name}: {e}"))?;
            if !real.starts_with(root) {
                return Err(format!(
                    "{} is outside the served root {}",
                    found.display(),
                    root.display()
                ));
            }
        }
        Ok(found)
    };
    if out.join("metadata.json").exists() {
        return Err(format!("{} already holds a project", out.display()));
    }
    std::fs::create_dir_all(out.join("Resources"))
        .map_err(|e| format!("{}: {e}", out.display()))?;
    let (cw, ch) = cut.canvas();
    let short = cw.min(ch);
    let tall = cut == Cut::Tall;
    let scenes: Vec<&Scene> = spec
        .scenes
        .iter()
        .filter(|s| !tall || spec.reel.as_ref().is_none_or(|r| r.contains(&s.n)))
        .collect();
    if scenes.is_empty() {
        return Err("no scenes to cut".into());
    }
    let mut staged = Staged {
        out,
        probe,
        resources: Vec::new(),
        by_file: HashMap::new(),
    };
    let mut layers: Vec<Value> = Vec::new();
    let accent = theme.accent.clone();
    let ink = theme.ink.clone();
    let caption_size = (short * 0.05).round();
    let inset = (short * 0.06).round();
    let canvas_aspect = cw / ch;
    // A picture filling the frame, the whole of it showing.
    let picture_layer = |id: &str, resource: &str, aspect: f64, during: Value| -> Value {
        json!({
            "id": id, "name": id, "kind": "image", "isEnabled": true,
            "startTime": 0, "duration": 3, "resourceID": resource, "during": during,
            "transitionIn": { "kind": "fade", "duration": 0.4 },
            "keyframes": [{ "id": format!("{id}-k"), "time": 0, "placement": { "mode": "fill" },
                            "viewport": window([0.5, 0.5, 1.0], aspect, canvas_aspect) }],
        })
    };
    // A title or end card: at its corner with a safe inset, narrower on a
    // side so the paper, its shadow and its tilt stay in the frame.
    let card = |id: &str, card: &Card, during: Value| -> Value {
        // A long title breaks into balanced lines before it is fitted, so
        // it fills the card instead of shrinking to one tiny line.
        let mut runs: Vec<Value> = balanced_lines(&card.text.to_uppercase(), 16)
            .into_iter()
            .map(|line| json!({ "text": line }))
            .collect();
        if let Some(sub) = &card.sub {
            runs.push(
                json!({ "text": sub, "fontSize": caption_size * 0.85, "weight": "medium",
                              "colorHex": accent }),
            );
        }
        let side = on_a_side(card.pos.as_deref());
        let fit = match (tall, side) {
            (false, true) => 0.40,
            (false, false) => 0.62,
            (true, true) => 0.70,
            (true, false) => 0.78,
        };
        let (anchor, offset) = corner(card.pos.as_deref(), inset);
        let mut layer = json!({
            "id": id, "name": id, "kind": "caption", "isEnabled": true,
            "startTime": 0, "duration": 3,
            "captionStyle": {
                "fontSize": caption_size * 2.2, "weight": "heavy", "textColorHex": ink,
                "alignment": "leading", "plate": "indexCard", "padding": caption_size * 0.7,
                "lineHeight": 1.12, "fitWidth": fit,
                "placement": { "anchor": anchor, "offset": offset }, "runs": runs,
            },
            "transitionIn": { "kind": "scale", "duration": 0.45, "easing": "easeOutBack" },
            "transitionOut": { "kind": "fade", "duration": 0.3 },
            "keyframes": [{ "id": format!("{id}-k"), "time": 0, "rotation": -2.0 }],
        });
        if !during.is_null() {
            layer["during"] = during;
        }
        layer
    };
    let caption_style = json!({
        "fontSize": caption_size, "weight": "bold", "textColorHex": "FFFFFF",
        "strokeColorHex": "1A1410", "strokeWidth": (caption_size * 0.09).round(),
        "backgroundOpacity": 0, "alignment": "center",
        "placement": { "anchor": "bottom", "offset": [0, -(ch * 0.07).round()] },
    });
    let karaoke = |by: &str, max_words: Option<u32>| -> Value {
        let mut c = json!({
            "by": by, "style": caption_style,
            "reveal": { "by": "word", "mode": "highlight", "highlightColorHex": accent },
        });
        if let Some(n) = max_words {
            c["maxWords"] = json!(n);
        }
        c
    };

    // The song's file, when there is a song: the hook may be a stretch of
    // the same file, which is then one resource with two cuts.
    let song_transcript = spec.song.as_ref().map(|s| as_sentences(&s.lines));
    let sung = |song: &Song| -> Option<String> {
        let said = song.sung.as_ref()?;
        match find(said, false, tall) {
            Ok(path) => std::fs::read_to_string(path).ok(),
            Err(_) => Some(said.clone()),
        }
    };
    let song_extra = |song: &Song, transcript: String| -> Value {
        let mut extra = json!({ "kind": "audio", "transcript": transcript });
        if let Some(said) = sung(song) {
            extra["speech"] = json!({ "sung": said });
        }
        extra
    };

    // The opening: the hook under the title card (and its picture).
    let mut previous: Option<String> = None;
    let mut sound: Vec<String> = Vec::new();
    let hook_fade = spec
        .hook
        .as_ref()
        .and_then(|h| h.fade_out)
        .filter(|f| *f > 0.0);
    // What follows the hook comes in 0.6 s into its fade, never later than
    // its usual beat after the hook's end.
    let after_hook = |beat: f64| hook_fade.map_or(beat, |f| beat.min(0.6 - f));
    if let Some(hook) = &spec.hook {
        let source = find(&hook.file, false, tall)?;
        let same_file = spec.song.as_ref().is_some_and(|s| {
            find(&s.file, false, tall)
                .ok()
                .and_then(|p| std::fs::canonicalize(p).ok())
                == std::fs::canonicalize(&source).ok()
        });
        // One resource for both only when the hook plays a stretch of what
        // the song's words cover. A first-chorus hook before a last-chorus
        // song says other words: a take of its own, its lyric its words.
        let shared = same_file
            && spec
                .song
                .as_ref()
                .is_some_and(|song| hook_inside(hook, song));
        let hook_words = if shared {
            song_transcript.clone().unwrap_or_default()
        } else {
            as_sentences(&lyric_lines(hook.lyric.as_deref().unwrap_or_default()))
        };
        let extra = match (shared, &spec.song) {
            (true, Some(song)) => song_extra(song, hook_words.clone()),
            _ => json!({ "kind": "audio", "transcript": hook_words }),
        };
        // A hook of its own from the song's file is ONLY its stretch, as a
        // file of its own: the transcriber hears the hook rather than the
        // whole song (a chorus sung twice lands on the hook's), and its
        // bytes are not the song's, so the two takes' timings never mix.
        let trimmed = hook.trim_start.is_some() || hook.trim_end.is_some();
        let own_stretch = match excerpt.filter(|_| same_file && !shared && trimmed) {
            Some(excerpt) => {
                let stem = source.file_stem().unwrap_or_default().to_string_lossy();
                let scratch =
                    std::env::temp_dir().join(format!("promo-story-{}", std::process::id()));
                std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
                let path = scratch.join(format!("{stem}-hook.wav"));
                excerpt(
                    &source,
                    hook.trim_start.unwrap_or(0.0),
                    hook.trim_end,
                    &path,
                )?;
                Some((scratch, path))
            }
            None => None,
        };
        let staged_from = own_stretch.as_ref().map_or(source.as_path(), |(_, p)| p);
        let added = staged.add_as(
            staged_from,
            if shared { "song-take" } else { "hook-take" },
            extra,
            !same_file || shared || own_stretch.is_some(),
        );
        if let Some((scratch, _)) = &own_stretch {
            let _ = std::fs::remove_dir_all(scratch);
        }
        let (resource, ..) = added?;
        let mut layer = json!({
            "id": "hook", "name": "Hook", "kind": "audio", "isEnabled": true,
            "startTime": 0, "resourceID": resource,
            "durationRule": { "kind": "fitContent" }, "keyframes": [],
        });
        let cut_id = if own_stretch.is_some() {
            None
        } else {
            staged.cut(&resource, "hook", hook.trim_start, hook.trim_end)
        };
        if let Some(cut_id) = cut_id {
            layer["mediaCutID"] = json!(cut_id);
        }
        if let Some(fade) = hook_fade {
            layer["fadeOut"] = json!(fade);
        }
        // Karaoke under the hook too, on the words its stretch plays.
        if theme.captions && !hook_words.trim().is_empty() {
            layer["captions"] = karaoke("sentence", None);
        }
        layers.push(layer);
        sound.push("hook".into());
        previous = Some("hook".into());
    }
    if let Some(title) = &spec.title {
        // Over a fading hook the card comes down as the first scene comes
        // up (its still leads the first line by 0.28 s), and the picture
        // under it once that still is in.
        let (card_hold, art_hold) = match hook_fade {
            Some(_) => (after_hook(0.18) - 0.25, after_hook(0.18) + 0.1),
            None => (0.2, 0.4),
        };
        let during = match &previous {
            Some(hook) => json!({ "layers": [hook], "hold": card_hold }),
            None => Value::Null,
        };
        if let Some(img) = &title.img {
            let source = find(img, true, tall)?;
            let (resource, iw, ih, _) = staged.add(&source, "title-picture", json!({}))?;
            let span = match &previous {
                Some(hook) => json!({ "layers": [hook], "hold": art_hold }),
                None => json!({ "layers": ["title"], "hold": 0.3 }),
            };
            layers.push(picture_layer(
                "title-art",
                &resource,
                iw / ih.max(1.0),
                span,
            ));
        }
        layers.push(card("title", title, during));
        if previous.is_none() {
            previous = Some("title".into());
        }
    }

    // The scenes: each still over its own lines, the lines chained.
    let duck = spec.bed.as_ref().map(|b| b.duck.unwrap_or(-10.0));
    let mut pops = 0usize;
    for scene in &scenes {
        let source = find(&scene.img, true, tall)?;
        let image_id = format!("img-{}", scene.n);
        let (image_resource, iw, ih, _) = staged.add(&source, &image_id, json!({}))?;
        let aspect = iw / ih.max(1.0);
        let mut line_ids = Vec::new();
        for line in &scene.lines {
            let source = find(&line.file, false, tall)?;
            let mut extra = json!({ "kind": "audio", "transcript": line.text });
            if let Some(speed) = line
                .speed
                .or(spec.voice_speed)
                .filter(|s| (*s - 1.0).abs() > 1e-9)
            {
                extra["speed"] = json!(speed);
            }
            let (resource, ..) = staged.add(&source, &line.id, extra)?;
            let id = format!("vo-{}", line.id);
            let mut layer = json!({
                "id": id, "name": line.id, "kind": "audio", "isEnabled": true,
                "startTime": 0.6, "resourceID": resource,
                "durationRule": { "kind": "fitContent" }, "keyframes": [],
            });
            if let Some(after) = &previous {
                let offset = if after == "hook" {
                    after_hook(0.18)
                } else {
                    0.18
                };
                layer["after"] = json!({ "layer": after, "offset": offset });
            }
            if theme.captions {
                layer["captions"] = karaoke("phrase", Some(if tall { 5 } else { 7 }));
            }
            if let Some(db) = duck {
                layer["audioFocus"] = json!(true);
                layer["duckDb"] = json!(db);
                layer["duckRamp"] = json!(0.4);
            }
            layers.push(layer);
            sound.push(id.clone());
            previous = Some(id.clone());
            line_ids.push(id);
        }
        let words = Words {
            takes: scene
                .lines
                .iter()
                .map(|l| (format!("vo-{}", l.id), l.text.clone()))
                .collect(),
            what: format!("scene {}", scene.n),
        };
        // The camera: where it starts, then a move landing on each word.
        let start = scene
            .cam
            .iter()
            .find_map(|c| c.from)
            .unwrap_or([0.5, 0.5, 1.0]);
        let mut keyframes = vec![json!({
            "id": format!("{image_id}-k0"), "time": 0,
            "placement": { "mode": "fill" },
            "viewport": window(start, aspect, canvas_aspect),
        })];
        for (k, cam) in scene.cam.iter().enumerate() {
            let (Some(word), Some(vp)) = (&cam.at, cam.vp) else {
                continue;
            };
            let ramp = cam.ramp.unwrap_or(1.2);
            keyframes.push(json!({
                "id": format!("{image_id}-k{}", k + 1),
                "time": words.at(word, ramp)?,
                "viewport": window(vp, aspect, canvas_aspect),
                "transitionDuration": ramp, "easing": "easeInOut",
            }));
        }
        let scene_id = format!("scene-{}", scene.n);
        layers.push(json!({
            "id": scene_id, "name": format!("Scene {}", scene.n), "kind": "image",
            "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": image_resource,
            "during": { "layers": [line_ids.first(), line_ids.last()], "lead": 0.28, "hold": 0.38 },
            "transitionIn": { "kind": "fade", "duration": 0.35 },
            "keyframes": keyframes,
        }));
        for pop in &scene.pops {
            pops += 1;
            let made = pop_layers(
                &mut staged,
                pop,
                pops,
                &words,
                Some(&scene_id),
                &find,
                &Look {
                    short,
                    caption_size,
                    ink: &ink,
                    accent: &accent,
                    inset,
                    tall,
                },
            )?;
            layers.extend(made);
        }
        // Particles on words.
        for (k, fx) in scene.fx.iter().enumerate() {
            let id = format!("fx-{}-{}", scene.n, k + 1);
            let preset = fx.recipe.clone().unwrap_or_else(|| "stars".into());
            let rid = format!("{id}-recipe");
            staged.resources.push(json!({
                "id": rid, "kind": "particles", "filename": "", "displayName": preset,
                "addedAt": 0, "particles": { "preset": preset },
            }));
            let mut keyframes = json!([]);
            if let Some(point) = fx.on {
                keyframes = json!([{ "id": format!("{id}-k"), "time": 0,
                                     "placement": { "on": scene_id, "at": point } }]);
            }
            layers.push(json!({
                "id": id, "name": id, "kind": "drawing", "isEnabled": true,
                "startTime": words.at(&fx.at, 0.0)?, "duration": fx.seconds.unwrap_or(3.0),
                "resourceID": rid, "transitionOut": { "kind": "fade", "duration": 0.6 },
                "keyframes": keyframes,
            }));
        }
    }

    // The song, its stills over its lines, its pops, and the end card.
    let mut tail: Option<Value> = None;
    if let Some(song) = &spec.song {
        let source = find(&song.file, false, tall)?;
        let (resource, ..) = staged.add(
            &source,
            "song-take",
            song_extra(song, song_transcript.clone().unwrap_or_default()),
        )?;
        let mut layer = json!({
            "id": "song", "name": "Song", "kind": "audio", "isEnabled": true,
            "startTime": 0, "resourceID": resource,
            "durationRule": { "kind": "fitContent" }, "keyframes": [],
        });
        if let Some(cut_id) = staged.cut(&resource, "song", song.trim_start, song.trim_end) {
            layer["mediaCutID"] = json!(cut_id);
        }
        if let Some(after) = &previous {
            let offset = if after == "hook" {
                after_hook(0.6)
            } else {
                0.6
            };
            layer["after"] = json!({ "layer": after, "offset": offset });
        }
        // A song runs on after its last line (an outro); the show ends 2.5 s
        // after that line, with the end card. Named by the song LAYER: the
        // hook may play the same file first.
        if !song.lines.is_empty() {
            layer.as_object_mut().unwrap().remove("durationRule");
            layer["duration"] = json!({ "sentence": song.lines.len(), "of": "song",
                                        "offset": 2.5 });
            layer["transitionOut"] = json!({ "kind": "fade", "duration": 2.0 });
        }
        if let Some(fade) = song.fade_out.filter(|f| *f > 0.0) {
            layer["transitionOut"] = json!({ "kind": "fade", "duration": fade });
        }
        if theme.captions && !song.lines.is_empty() {
            layer["captions"] = karaoke("sentence", None);
        }
        layers.push(layer);
        sound.push("song".into());
        // Stills share the lines between them, a run of sentences each,
        // as word ranges counted the way the format counts words.
        let count = song.stills.len();
        let lines = song.lines.len().max(1);
        let mut line_starts = vec![1usize];
        for line in &song.lines {
            let n = promo_model::speech::tokenize(line).words.len();
            line_starts.push(line_starts.last().copied().unwrap_or(1) + n);
        }
        for (k, still) in song.stills.iter().enumerate() {
            let source = find(still, true, tall)?;
            let id = format!("still-{}", k + 1);
            let (picture, iw, ih, _) = staged.add(&source, &format!("{id}-picture"), json!({}))?;
            let first = k * lines / count + 1;
            let last = ((k + 1) * lines / count).max(first);
            let during = if song.lines.is_empty() {
                json!({ "layers": ["song"] })
            } else {
                // From its first line's first word to its last line's last;
                // the last still holds through the end card.
                let words = [line_starts[first - 1], line_starts[last] - 1];
                json!({ "words": words, "of": "song", "lead": 0.4,
                        "hold": if k + 1 == count { 2.5 } else { 0.4 } })
            };
            let mut layer = picture_layer(&id, &picture, iw / ih.max(1.0), during);
            layer["transitionIn"] = json!({ "kind": "fade", "duration": 0.5 });
            if let Some(pulse) = &song.pulse {
                layer["pulse"] = pulse.clone();
            }
            layers.push(layer);
        }
        let words = Words {
            takes: vec![("song".into(), song.lines.join(" "))],
            what: "the song".into(),
        };
        for pop in &song.pops {
            pops += 1;
            let made = pop_layers(
                &mut staged,
                pop,
                pops,
                &words,
                None,
                &find,
                &Look {
                    short,
                    caption_size,
                    ink: &ink,
                    accent: &accent,
                    inset,
                    tall,
                },
            )?;
            layers.extend(made);
        }
        // The end card comes up on the song's last line and stays past it.
        tail = Some(if song.lines.is_empty() {
            json!({ "layers": ["song"], "hold": 0.4 })
        } else {
            json!({ "sentence": song.lines.len(), "of": "song", "hold": 2.5 })
        });
    }
    if let Some(end) = &spec.end {
        let during = tail.unwrap_or_else(|| json!({ "layers": [previous.clone()], "hold": 2.5 }));
        if let Some(img) = &end.img {
            let source = find(img, true, tall)?;
            let (resource, iw, ih, _) = staged.add(&source, "end-picture", json!({}))?;
            layers.push(picture_layer(
                "end-art",
                &resource,
                iw / ih.max(1.0),
                during.clone(),
            ));
        }
        let mut layer = card("end", end, during);
        layer["transitionIn"] = json!({ "kind": "fade", "duration": 0.6 });
        layers.push(layer);
    }

    // The bed: under everything, looped, ducked by every line.
    if let Some(bed) = &spec.bed {
        let source = find(&bed.file, false, tall)?;
        let (resource, ..) = staged.add(
            &source,
            "bed-take",
            json!({ "kind": "audio", "volume": bed.volume.unwrap_or(0.35) }),
        )?;
        layers.push(json!({
            "id": "bed", "name": "Bed", "kind": "audio", "isEnabled": true,
            "startTime": 0, "duration": 3, "resourceID": resource, "beyondEnd": "loop",
            "during": { "layers": sound }, "transitionOut": { "kind": "fade", "duration": 1.5 },
            "keyframes": [],
        }));
    }

    // The stack, bottom to top: ground, scenes and stills, pops and
    // particles, cards; sound anywhere.
    let rank = |l: &Value| match l["kind"].as_str().unwrap_or_default() {
        "image"
            if l["id"].as_str().is_some_and(|i| {
                i.starts_with("scene") || i.starts_with("still") || i.ends_with("-art")
            }) =>
        {
            1
        }
        "image" | "drawing" => 2,
        "caption" => 3,
        _ => 0,
    };
    layers.sort_by_key(rank);
    // The ground spans the whole show: from the first layer to the last.
    let everything: Vec<Value> = layers
        .iter()
        .filter(|l| l["id"] != "bed")
        .map(|l| l["id"].clone())
        .collect();
    let mut stack = vec![json!({
        "id": "ground", "name": "Ground", "kind": "background", "isEnabled": true,
        "startTime": 0, "duration": 1,
        "during": { "layers": everything },
        "keyframes": [{ "id": "ground-k", "time": 0, "colorHex": theme.background }],
    })];
    stack.extend(layers);
    for (i, layer) in stack.iter_mut().enumerate() {
        layer["sortIndex"] = json!(i);
    }
    let name = spec.slug.clone().unwrap_or_else(|| {
        out.file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    let mut settings = json!({
        "canvasWidth": cw, "canvasHeight": ch, "fps": 30,
        "backgroundColorHex": theme.background,
    });
    if let Some(font) = &theme.font {
        settings["subtitleFontFamily"] = json!(font);
    }
    let file = json!({
        "id": crate::mint(), "name": name, "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 1, "videoDuration": 1, "subtitles": [],
        "compositionSettings": settings,
        "layers": stack, "resources": staged.resources,
    });
    let meta = promo_model::ProjectMetadata::from_json(&file.to_string())
        .map_err(|e| format!("the show this recipe built is not a project: {e}"))?;
    write_metadata(&meta, &out.join("metadata.json"))?;
    let ignored = if spec.ignored.is_empty() {
        String::new()
    } else {
        format!(
            ". Not read (promo story ignores them): {}",
            spec.ignored.join(", ")
        )
    };
    Ok(format!(
        "{} cut ({}×{}): {} scene(s), {} line(s), {pops} pop(s){}{}{} — validate and look \
         (promo frames) before rendering{ignored}",
        if tall { "tall" } else { "wide" },
        cw,
        ch,
        scenes.len(),
        scenes.iter().map(|s| s.lines.len()).sum::<usize>(),
        if spec.hook.is_some() {
            ", the hook"
        } else {
            ""
        },
        if spec.song.is_some() {
            ", the song"
        } else {
            ""
        },
        if spec.bed.is_some() { ", a bed" } else { "" },
    ))
}

/// What every pop is sized and coloured by.
struct Look<'a> {
    short: f64,
    caption_size: f64,
    ink: &'a str,
    accent: &'a str,
    inset: f64,
    tall: bool,
}

/// A pop's layers: its picture or words, and its sound.
fn pop_layers(
    staged: &mut Staged,
    pop: &Pop,
    n: usize,
    words: &Words,
    scene: Option<&str>,
    find: &dyn Fn(&str, bool, bool) -> Result<PathBuf, String>,
    look: &Look,
) -> Result<Vec<Value>, String> {
    let id = format!("pop-{n}");
    let (anchor, offset) = corner(pop.pos.as_deref().or(Some("TL")), look.inset);
    let mut placement = json!({ "anchor": anchor, "offset": offset });
    if let (Some(point), Some(scene)) = (pop.on, scene) {
        placement = json!({ "anchor": "center", "on": scene, "at": point });
    }
    let tilt = [-3.0, 2.5, -1.5, 3.0][n % 4];
    let mut layer = json!({
        "id": id, "name": id, "isEnabled": true,
        "startTime": words.at(&pop.at, -0.05)?,
        "duration": pop.hold.unwrap_or(2.6),
        "transitionIn": { "kind": "scale", "duration": 0.35, "easing": "easeOutBack" },
        "transitionOut": { "kind": "fade", "duration": 0.25 },
    });
    let kind = pop.kind.as_deref();
    if pop.sticker.is_some() || kind == Some("sticker") {
        let spec = pop
            .sticker
            .as_deref()
            .ok_or_else(|| format!("{id}: a sticker names one"))?;
        let file = stickers::file(spec)?;
        let sid = format!("st-{n}");
        let (record, _) = crate::vector_record(staged.out, &file, &sid, None)?;
        let _ = std::fs::remove_dir_all(file.parent().unwrap_or(&file));
        staged.resources.push(record);
        layer["kind"] = json!("image");
        layer["resourceID"] = json!(sid);
        placement["height"] = json!((look.short * 0.17).round());
        layer["keyframes"] = json!([{ "id": format!("{id}-k"), "time": 0,
                                      "placement": placement, "rotation": tilt }]);
    } else {
        let text = pop
            .text
            .clone()
            .ok_or_else(|| format!("{id}: a pop says something"))?;
        let corner_place = json!({ "anchor": anchor, "offset": offset });
        let style = if kind == Some("shout") {
            // Big bare words — BOOM, WHOOSH — in the accent, outlined.
            json!({
                "fontSize": look.caption_size * if look.tall { 1.7 } else { 2.0 },
                "weight": "black", "textColorHex": look.accent, "alignment": "center",
                "strokeColorHex": "FFFFFF", "strokeWidth": (look.caption_size * 0.12).round(),
                "backgroundOpacity": 0, "placement": corner_place,
                "runs": [{ "text": text.to_uppercase() }],
            })
        } else {
            let mut runs = vec![json!({ "text": text })];
            if let Some(sub) = &pop.sub {
                runs.push(json!({ "text": sub, "fontSize": look.caption_size * 0.5,
                                  "weight": "regular" }));
            }
            json!({
                "fontSize": look.caption_size * 0.75, "weight": "heavy",
                "textColorHex": look.ink, "alignment": "leading",
                "plate": if kind == Some("card") { "indexCard" } else { "tag" },
                "padding": look.caption_size * 0.35, "lineHeight": 1.1, "runs": runs,
                // A caption does not sit on art; it hangs by its corner.
                "placement": corner_place,
            })
        };
        let lean = if kind == Some("shout") {
            tilt * 2.0
        } else {
            tilt
        };
        layer["kind"] = json!("caption");
        layer["captionStyle"] = style;
        layer["keyframes"] = json!([{ "id": format!("{id}-k"), "time": 0, "rotation": lean }]);
    }
    let mut made = vec![layer];
    if let Some(sfx) = &pop.sfx {
        let source = find(sfx, false, look.tall)?;
        let (resource, ..) = staged.add(
            &source,
            &format!("sfx-{n}-take"),
            json!({ "kind": "audio" }),
        )?;
        made.push(json!({
            "id": format!("sfx-{n}"), "name": format!("sfx {n}"), "kind": "audio",
            "isEnabled": true, "startTime": words.at(&pop.at, -0.05)?, "resourceID": resource,
            "durationRule": { "kind": "fitContent" }, "keyframes": [],
        }));
    }
    Ok(made)
}

/// promo_story: `{project, scenes, cut?, theme?}` — `scenes` the path of
/// the episode's JSON (its files beside it), `theme` an object.
pub fn tool(
    args: &Value,
    root: Option<&Path>,
    probe: Probe,
    excerpt: Option<Excerpt>,
) -> Result<String, String> {
    let out = PathBuf::from(
        args.get("project")
            .and_then(Value::as_str)
            .ok_or("`project`: the new .promo folder to write")?,
    );
    crate::fence_new_path(&out, root)?;
    let scenes = PathBuf::from(
        args.get("scenes")
            .and_then(Value::as_str)
            .ok_or("`scenes`: the episode's JSON file")?,
    );
    if let Some(root) = root {
        let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
        let real =
            std::fs::canonicalize(&scenes).map_err(|e| format!("{}: {e}", scenes.display()))?;
        if !real.starts_with(&root) {
            return Err(format!(
                "{} is outside the served root {}",
                scenes.display(),
                root.display()
            ));
        }
    }
    let text =
        std::fs::read_to_string(&scenes).map_err(|e| format!("{}: {e}", scenes.display()))?;
    let cut = Cut::parse(args.get("cut").and_then(Value::as_str).unwrap_or("wide"))?;
    let spec = parse(&text, cut).map_err(|e| format!("{}: {e}", scenes.display()))?;
    let theme: Theme = match args.get("theme") {
        Some(t) if !t.is_null() => {
            serde_json::from_value(t.clone()).map_err(|e| format!("theme: {e}"))?
        }
        _ => Theme::default(),
    };
    let base = scenes.parent().map(Path::to_path_buf).unwrap_or_default();
    build_within(&spec, &base, &out, cut, &theme, probe, excerpt, root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_window_keeps_the_canvas_shape() {
        assert_eq!(
            window([0.5, 0.5, 1.0], 16.0 / 9.0, 16.0 / 9.0),
            [0.0, 0.0, 1.0, 1.0]
        );
        let w = window([0.7, 0.4, 0.5], 16.0 / 9.0, 16.0 / 9.0);
        assert_eq!(w, [0.45, 0.15, 0.5, 0.5]);
        let t = window([0.5, 0.5, 1.0], 16.0 / 9.0, 9.0 / 16.0);
        assert!((t[2] - 0.3164).abs() < 1e-3 && t[3] == 1.0, "{t:?}");
        assert_eq!(window([0.98, 0.5, 0.5], 1.0, 1.0)[0], 0.5);
    }

    #[test]
    fn a_lyric_reads_as_sentences() {
        let lines = vec![
            "Salt on the window,".to_string(),
            "Out to the headland.".to_string(),
        ];
        assert_eq!(
            as_sentences(&lines),
            "Salt on the window. Out to the headland."
        );
    }

    #[test]
    fn each_cut_reads_its_own_overrides() {
        let spec = json!({
            "title": {"text": "T", "pos": "L", "tall": {"pos": "TC"}},
            "scenes": [{"n": 1, "img": "s01", "lines": [{"id": "a", "file": "a.wav", "text": "x"}],
                        "tall": {"img": "v01", "lines": [{"id": "b", "file": "b.wav", "text": "y"}]},
                        "wide": {"cam": [{"from": [0.5, 0.5, 0.9]}]}}]
        });
        let tall: StorySpec = serde_json::from_value(for_cut(spec.clone(), Cut::Tall)).unwrap();
        assert_eq!(tall.scenes[0].img, "v01");
        assert_eq!(tall.scenes[0].lines[0].id, "b");
        assert!(
            tall.scenes[0].cam.is_empty(),
            "the wide camera is not the tall cut's"
        );
        assert_eq!(tall.title.unwrap().pos.as_deref(), Some("TC"));
        let wide: StorySpec = serde_json::from_value(for_cut(spec, Cut::Wide)).unwrap();
        assert_eq!(wide.scenes[0].img, "s01");
        assert_eq!(wide.scenes[0].cam.len(), 1);
        assert_eq!(wide.title.unwrap().pos.as_deref(), Some("L"));
    }

    #[test]
    fn a_long_title_breaks_into_even_lines() {
        assert_eq!(
            balanced_lines("HOW LUCY WALKED", 16),
            vec!["HOW LUCY WALKED"]
        );
        assert_eq!(
            balanced_lines("PARADE BALLOONS OVER THE TOWN", 16),
            vec!["PARADE BALLOONS", "OVER THE TOWN"]
        );
        let three = balanced_lines("PARADE BALLOONS OVER TWO POINT SIX LIGHT-HOURS", 16);
        assert_eq!(three.len(), 3, "{three:?}");
        assert_eq!(
            three.join(" "),
            "PARADE BALLOONS OVER TWO POINT SIX LIGHT-HOURS"
        );
    }

    #[test]
    fn corners_have_their_aliases() {
        assert_eq!(corner(Some("TC"), 10.0), ("top", [0.0, 10.0]));
        assert_eq!(corner(Some("l"), 10.0), ("left", [10.0, 0.0]));
        assert!(on_a_side(Some("L")) && on_a_side(Some("BR")) && !on_a_side(Some("TC")));
    }
}
