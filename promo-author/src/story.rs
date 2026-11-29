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
}

#[derive(Debug, Clone, Deserialize)]
pub struct Card {
    pub text: String,
    #[serde(default)]
    pub sub: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Song {
    pub file: String,
    /// The hook's words.
    #[serde(default)]
    pub lyric: Option<String>,
    /// The song's lines, in order.
    #[serde(default)]
    pub lines: Vec<String>,
    /// Pictures shown over the song, one after another across its lines.
    #[serde(default)]
    pub stills: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Scene {
    pub n: u32,
    pub img: String,
    #[serde(default)]
    pub tall: Option<Tall>,
    pub lines: Vec<Line>,
    #[serde(default)]
    pub cam: Vec<Cam>,
    #[serde(default)]
    pub pops: Vec<Pop>,
    #[serde(default)]
    pub fx: Vec<Fx>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Tall {
    pub img: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Line {
    pub id: String,
    pub file: String,
    pub text: String,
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
/// is text), a `card`, or a `sticker` by name (`"brain"`, or `"heart
/// accent=B0522F"`), at a corner `pos` (TL, T, TR, L, C, R, BL, B, BR) or
/// `on` a point of the scene's picture.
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
    /// 1080×1920, the scenes `reel` names and their `tall` pictures.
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
}

/// A file the spec names, relative to the spec's folder; an image may be
/// named by its stem (`s01`), found as png, jpg or jpeg there, or in
/// `img/` (`img_v/` first for the tall cut).
fn find(base: &Path, name: &str, image: bool, tall: bool) -> Result<PathBuf, String> {
    let direct = base.join(name);
    if direct.is_file() {
        return Ok(direct);
    }
    find_stem(base, name, image, tall, &direct)
}

fn find_stem(
    base: &Path,
    name: &str,
    image: bool,
    tall: bool,
    direct: &Path,
) -> Result<PathBuf, String> {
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

/// Which line of `scene` says `word` first, and the word as it is said.
fn line_saying<'a>(scene: &'a Scene, word: &str) -> Result<&'a Line, String> {
    let bare = |w: &str| {
        w.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
    };
    let wanted = bare(word);
    scene
        .lines
        .iter()
        .find(|line| line.text.split_whitespace().any(|w| bare(w) == wanted))
        .ok_or_else(|| format!("scene {}: no line says \"{word}\"", scene.n))
}

fn at_word(scene: &Scene, word: &str, offset: f64) -> Result<Value, String> {
    let line = line_saying(scene, word)?;
    let mut position = json!({ "word": word, "of": format!("vo-{}", line.id) });
    if offset != 0.0 {
        position["offset"] = json!(offset);
    }
    Ok(position)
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

/// The anchor and inward offset of a corner name.
fn corner(pos: Option<&str>, margin: f64) -> (&'static str, [f64; 2]) {
    match pos.unwrap_or("TL") {
        "TL" => ("topLeft", [margin, margin]),
        "T" => ("top", [0.0, margin]),
        "TR" => ("topRight", [-margin, margin]),
        "L" => ("left", [margin, 0.0]),
        "R" => ("right", [-margin, 0.0]),
        "BL" => ("bottomLeft", [margin, -margin]),
        "B" => ("bottom", [0.0, -margin]),
        "BR" => ("bottomRight", [-margin, -margin]),
        _ => ("center", [0.0, 0.0]),
    }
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
) -> Result<String, String> {
    build_within(spec, base, out, cut, theme, probe, None)
}

/// [`build`], every file the spec names refused unless it lies under
/// `root` (the server's served folder) when one is given.
pub fn build_within(
    spec: &StorySpec,
    base: &Path,
    out: &Path,
    cut: Cut,
    theme: &Theme,
    probe: Probe,
    root: Option<&Path>,
) -> Result<String, String> {
    let root = root
        .map(|r| std::fs::canonicalize(r).map_err(|e| format!("--root: {e}")))
        .transpose()?;
    let find = |base: &Path, name: &str, image: bool, tall: bool| -> Result<PathBuf, String> {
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
    let mut resources: Vec<Value> = Vec::new();
    let mut layers: Vec<Value> = Vec::new();
    let stage = |resources: &mut Vec<Value>,
                 source: &Path,
                 id: &str,
                 extra: Value|
     -> Result<(f64, f64, Option<f64>), String> {
        let video = false;
        let info = probe(source, video);
        let filename = stage_into_resources(out, source, &info)?;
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
        resources.push(record);
        Ok((size.0, size.1, info.duration))
    };
    let accent = theme.accent.clone();
    let ink = theme.ink.clone();
    let caption_size = (short * 0.05).round();
    let card = |id: &str, card: &Card, during: Value| -> Value {
        let mut runs = vec![json!({ "text": card.text.to_uppercase() })];
        if let Some(sub) = &card.sub {
            runs.push(
                json!({ "text": sub, "fontSize": caption_size * 0.55, "weight": "medium",
                              "colorHex": accent }),
            );
        }
        json!({
            "id": id, "name": id, "kind": "caption", "isEnabled": true,
            "startTime": 0, "duration": 3,
            "during": during,
            "captionStyle": {
                "fontSize": caption_size * 2.2, "weight": "heavy", "textColorHex": ink,
                "alignment": "leading", "plate": "indexCard", "padding": caption_size * 0.7,
                "lineHeight": 1.12, "fitWidth": if tall { 0.84 } else { 0.62 },
                "placement": { "anchor": "center" }, "runs": runs,
            },
            "transitionIn": { "kind": "scale", "duration": 0.45, "easing": "easeOutBack" },
            "transitionOut": { "kind": "fade", "duration": 0.3 },
            "keyframes": [{ "id": format!("{id}-k"), "time": 0, "rotation": -2.0 }],
        })
    };

    // The opening: the hook under the title card.
    let mut previous: Option<String> = None;
    if let Some(hook) = &spec.hook {
        let source = find(base, &hook.file, false, tall)?;
        stage(
            &mut resources,
            &source,
            "hook-take",
            json!({ "kind": "audio",
            "transcript": hook.lyric.clone().unwrap_or_default() }),
        )?;
        layers.push(json!({
            "id": "hook", "name": "Hook", "kind": "audio", "isEnabled": true,
            "startTime": 0, "resourceID": "hook-take",
            "durationRule": { "kind": "fitContent" }, "keyframes": [],
        }));
        previous = Some("hook".into());
    }
    if let Some(title) = &spec.title {
        let during = match &previous {
            Some(hook) => json!({ "layers": [hook], "hold": 0.2 }),
            None => Value::Null,
        };
        let mut layer = card("title", title, during);
        if previous.is_none() {
            layer.as_object_mut().unwrap().remove("during");
            previous = Some("title".into());
        }
        layers.push(layer);
    }

    // The scenes: each still over its own lines, the lines chained.
    let caption_style = json!({
        "fontSize": caption_size, "weight": "bold", "textColorHex": "FFFFFF",
        "strokeColorHex": "1A1410", "strokeWidth": (caption_size * 0.09).round(),
        "backgroundOpacity": 0, "alignment": "center",
        "placement": { "anchor": "bottom", "offset": [0, -(ch * 0.07).round()] },
    });
    let mut pops = 0usize;
    for scene in &scenes {
        let picture = match (&scene.tall, tall) {
            (Some(t), true) => &t.img,
            _ => &scene.img,
        };
        let source = find(base, picture, true, tall)?;
        let image_id = format!("img-{}", scene.n);
        let (iw, ih, _) = stage(&mut resources, &source, &image_id, json!({}))?;
        let aspect = iw / ih.max(1.0);
        let mut line_ids = Vec::new();
        for line in &scene.lines {
            let source = find(base, &line.file, false, tall)?;
            stage(
                &mut resources,
                &source,
                &line.id,
                json!({ "kind": "audio", "transcript": line.text }),
            )?;
            let id = format!("vo-{}", line.id);
            let mut layer = json!({
                "id": id, "name": line.id, "kind": "audio", "isEnabled": true,
                "startTime": 0.6, "resourceID": line.id,
                "durationRule": { "kind": "fitContent" }, "keyframes": [],
            });
            if let Some(after) = &previous {
                layer["after"] = json!({ "layer": after, "offset": 0.18 });
            }
            if theme.captions {
                layer["captions"] = json!({
                    "by": "phrase", "maxWords": if tall { 5 } else { 7 },
                    "style": caption_style,
                    "reveal": { "by": "word", "mode": "highlight", "highlightColorHex": accent },
                });
            }
            layers.push(layer);
            previous = Some(id.clone());
            line_ids.push(id);
        }
        // The camera: where it starts, then a move landing on each word.
        let canvas_aspect = cw / ch;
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
                "time": at_word(scene, word, ramp)?,
                "viewport": window(vp, aspect, canvas_aspect),
                "transitionDuration": ramp, "easing": "easeInOut",
            }));
        }
        let scene_id = format!("scene-{}", scene.n);
        layers.push(json!({
            "id": scene_id, "name": format!("Scene {}", scene.n), "kind": "image",
            "isEnabled": true, "startTime": 0, "duration": 3, "resourceID": image_id,
            "during": { "layers": [line_ids.first(), line_ids.last()], "lead": 0.28, "hold": 0.38 },
            "transitionIn": { "kind": "fade", "duration": 0.35 },
            "keyframes": keyframes,
        }));
        // Pops on words.
        for pop in &scene.pops {
            pops += 1;
            let id = format!("pop-{}-{pops}", scene.n);
            let (anchor, offset) = corner(pop.pos.as_deref(), (short * 0.05).round());
            let mut placement = json!({ "anchor": anchor, "offset": offset });
            if let Some(point) = pop.on {
                placement = json!({ "anchor": "center", "on": scene_id, "at": point });
            }
            let tilt = [-3.0, 2.5, -1.5, 3.0][pops % 4];
            let common = json!({
                "id": id, "name": id, "isEnabled": true,
                "startTime": at_word(scene, &pop.at, -0.05)?,
                "duration": pop.hold.unwrap_or(2.6),
                "transitionIn": { "kind": "scale", "duration": 0.35, "easing": "easeOutBack" },
                "transitionOut": { "kind": "fade", "duration": 0.25 },
            });
            let mut layer = common;
            match (pop.sticker.as_deref(), pop.kind.as_deref()) {
                (sticker, kind) if sticker.is_some() || kind == Some("sticker") => {
                    let spec = sticker.ok_or_else(|| format!("{id}: a sticker names one"))?;
                    let file = stickers::file(spec)?;
                    let sid = format!("st-{pops}");
                    let (record, _) = crate::vector_record(out, &file, &sid, None)?;
                    let _ = std::fs::remove_dir_all(file.parent().unwrap_or(&file));
                    resources.push(record);
                    layer["kind"] = json!("image");
                    layer["resourceID"] = json!(sid);
                    placement["height"] = json!((short * 0.17).round());
                    layer["keyframes"] = json!([{ "id": format!("{id}-k"), "time": 0,
                                                  "placement": placement, "rotation": tilt }]);
                }
                (_, kind) => {
                    let text = pop
                        .text
                        .clone()
                        .ok_or_else(|| format!("{id}: a pop says something"))?;
                    let mut runs = vec![json!({ "text": text })];
                    if let Some(sub) = &pop.sub {
                        runs.push(json!({ "text": sub, "fontSize": caption_size * 0.5,
                                          "weight": "regular" }));
                    }
                    let mut style = json!({
                        "fontSize": caption_size * 0.75, "weight": "heavy", "textColorHex": ink,
                        "alignment": "leading", "plate": if kind == Some("card") { "indexCard" } else { "tag" },
                        "padding": caption_size * 0.35, "lineHeight": 1.1, "runs": runs,
                    });
                    if pop.on.is_none() {
                        style["placement"] = placement.clone();
                        layer["keyframes"] = json!([{ "id": format!("{id}-k"), "time": 0,
                                                      "rotation": tilt }]);
                    } else {
                        // A caption does not sit on art; pin it by its corner.
                        style["placement"] = json!({ "anchor": anchor, "offset": offset });
                        layer["keyframes"] = json!([{ "id": format!("{id}-k"), "time": 0,
                                                      "rotation": tilt }]);
                    }
                    layer["kind"] = json!("caption");
                    layer["captionStyle"] = style;
                }
            }
            layers.push(layer);
        }
        // Particles on words.
        for (k, fx) in scene.fx.iter().enumerate() {
            let id = format!("fx-{}-{}", scene.n, k + 1);
            let preset = fx.recipe.clone().unwrap_or_else(|| "stars".into());
            let rid = format!("{id}-recipe");
            resources.push(json!({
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
                "startTime": at_word(scene, &fx.at, 0.0)?, "duration": fx.seconds.unwrap_or(3.0),
                "resourceID": rid, "transitionOut": { "kind": "fade", "duration": 0.6 },
                "keyframes": keyframes,
            }));
        }
    }

    // The song, its stills over its lines, and the end card.
    let mut tail: Option<Value> = None;
    if let Some(song) = &spec.song {
        let source = find(base, &song.file, false, tall)?;
        stage(
            &mut resources,
            &source,
            "song-take",
            json!({ "kind": "audio", "transcript": as_sentences(&song.lines) }),
        )?;
        let mut layer = json!({
            "id": "song", "name": "Song", "kind": "audio", "isEnabled": true,
            "startTime": 0, "resourceID": "song-take",
            "durationRule": { "kind": "fitContent" }, "keyframes": [],
        });
        if let Some(after) = &previous {
            layer["after"] = json!({ "layer": after, "offset": 0.6 });
        }
        // A song runs on after its last line (an outro); the show ends 2.5 s
        // after that line, with the end card.
        if !song.lines.is_empty() {
            layer.as_object_mut().unwrap().remove("durationRule");
            layer["duration"] = json!({ "sentence": song.lines.len(), "of": "song-take",
                                        "offset": 2.5 });
            layer["transitionOut"] = json!({ "kind": "fade", "duration": 2.0 });
        }
        if theme.captions && !song.lines.is_empty() {
            layer["captions"] = json!({
                "by": "sentence", "style": caption_style,
                "reveal": { "by": "word", "mode": "highlight", "highlightColorHex": accent },
            });
        }
        layers.push(layer);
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
            let source = find(base, still, true, tall)?;
            let id = format!("still-{}", k + 1);
            let picture = format!("{id}-picture");
            let (iw, ih, _) = stage(&mut resources, &source, &picture, json!({}))?;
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
            layers.push(json!({
                "id": id, "name": id, "kind": "image", "isEnabled": true,
                "startTime": 0, "duration": 3, "resourceID": picture,
                "during": during,
                "transitionIn": { "kind": "fade", "duration": 0.5 },
                "keyframes": [{ "id": format!("{id}-k"), "time": 0, "placement": { "mode": "fill" },
                                "viewport": window([0.5, 0.5, 1.0], iw / ih.max(1.0), cw / ch) }],
            }));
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
        let mut layer = card("end", end, during);
        layer["transitionIn"] = json!({ "kind": "fade", "duration": 0.6 });
        layers.push(layer);
    }

    // The stack, bottom to top: ground, scenes and stills, pops and
    // particles, cards; sound anywhere.
    let rank = |l: &Value| match l["kind"].as_str().unwrap_or_default() {
        "image"
            if l["id"]
                .as_str()
                .is_some_and(|i| i.starts_with("scene") || i.starts_with("still")) =>
        {
            1
        }
        "image" | "drawing" => 2,
        "caption" => 3,
        _ => 0,
    };
    layers.sort_by_key(rank);
    // The ground spans the whole show: from the first layer to the last.
    let everything: Vec<Value> = layers.iter().map(|l| l["id"].clone()).collect();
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
        "layers": stack, "resources": resources,
    });
    let meta = promo_model::ProjectMetadata::from_json(&file.to_string())
        .map_err(|e| format!("the show this recipe built is not a project: {e}"))?;
    write_metadata(&meta, &out.join("metadata.json"))?;
    Ok(format!(
        "{} cut ({}×{}): {} scene(s), {} line(s), {pops} pop(s){}{} — validate and look \
         (promo frames) before rendering",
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
    ))
}

/// promo_story: `{project, scenes, cut?, theme?}` — `scenes` the path of
/// the episode's JSON (its files beside it), `theme` an object.
pub fn tool(args: &Value, root: Option<&Path>, probe: Probe) -> Result<String, String> {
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
    let spec: StorySpec =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", scenes.display()))?;
    let theme: Theme = match args.get("theme") {
        Some(t) if !t.is_null() => {
            serde_json::from_value(t.clone()).map_err(|e| format!("theme: {e}"))?
        }
        _ => Theme::default(),
    };
    let cut = Cut::parse(args.get("cut").and_then(Value::as_str).unwrap_or("wide"))?;
    let base = scenes.parent().map(Path::to_path_buf).unwrap_or_default();
    build_within(&spec, &base, &out, cut, &theme, probe, root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_window_keeps_the_canvas_shape() {
        // A 16:9 picture on a 16:9 canvas: the whole height is the whole picture.
        assert_eq!(
            window([0.5, 0.5, 1.0], 16.0 / 9.0, 16.0 / 9.0),
            [0.0, 0.0, 1.0, 1.0]
        );
        // Half its height, centred off to the right: a window of the same shape.
        let w = window([0.7, 0.4, 0.5], 16.0 / 9.0, 16.0 / 9.0);
        assert_eq!(w, [0.45, 0.15, 0.5, 0.5]);
        // A tall cut of a wide picture: a narrow strip, all of its height.
        let t = window([0.5, 0.5, 1.0], 16.0 / 9.0, 9.0 / 16.0);
        assert!((t[2] - 0.3164).abs() < 1e-3 && t[3] == 1.0, "{t:?}");
        // Pushed against an edge, it slides back in.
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
}
