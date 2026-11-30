//! The scaffold over the .promo format: `promo_init` and
//! `promo_upsert_layer`, as ONE implementation for every server.
//!
//! The headless MCP server calls this directly; the apps reach it over the
//! C ABI (`promo_author_*` in promo-ffi) — so "the same tool" on two
//! servers is the same code, not two interpretations. The one thing a host
//! must bring is MEDIA PROBING: the server probes with ffprobe, an app
//! with its own stack (AVFoundation), injected as a closure — everything
//! else, the file layout included, is shared ground.
//!
//! The eventual home for mutation is `promo-editor`'s command system (the
//! core owns the document); this crate is the scaffold-shaped doorway
//! until those commands cover it.
//!
//! The schema stays the source of truth — these tools build every record
//! THROUGH the wire: a `json!` template decoded by the format's own parser,
//! so a record a tool writes is by construction one the schema accepts.
//! What the tools add is exactly the boilerplate a model shouldn't spend
//! tokens on: UUIDs, the required top-level fields, the background layer,
//! and the arithmetic that keeps the composition covering its layers.
//! Everything they write can be read back, hand-edited, validated and
//! rendered like any hand-authored project — an author who outgrows the
//! tools just edits the JSON.

pub mod contract;
pub mod stickers;
pub mod story;

use std::path::{Path, PathBuf};

use promo_model::{Placement, ProjectLayer, ProjectLayerKind, ProjectMetadata, ProjectResource};
use serde_json::{json, Value};

/// Named once: the same list the schema documents, so a typo is answered
/// with the choices rather than a decode error.
const WEIGHT_NAMES: &str = "weight: one of ultraLight, thin, light, regular, medium, \
                            semibold, bold, heavy, black";

pub(crate) fn mint() -> String {
    uuid::Uuid::new_v4().to_string().to_uppercase()
}

/// The author's spellings, kept by the app when it minted UUIDs for them:
/// `handles` at the top level of the file, minted id → spelling. A tool
/// argument that names an entity by its spelling — `"layer": "deck"` —
/// resolves to the id the file carries, so what an agent called its
/// layers keeps working after the app has saved the project. Only the
/// keys that point at an entity are touched: the set the app's minting
/// door rewrites, plus the tools' own `layer` and `resource`. The app's
/// server does the same on its side.
fn resolving_handles(text: &str, args: &Value) -> Value {
    let Some(handles) = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|doc| doc.get("handles").and_then(Value::as_object).cloned())
    else {
        return args.clone();
    };
    let by_spelling: std::collections::HashMap<String, String> = handles
        .iter()
        .filter_map(|(id, spelling)| spelling.as_str().map(|s| (s.to_string(), id.clone())))
        .collect();
    if by_spelling.is_empty() {
        return args.clone();
    }
    // The file's pointer keys — the app's `ProjectStore.mintedPointerKeys`,
    // which the minting door converts — plus the names the TOOLS use for the
    // same handles: `layer`/`resource` on the scaffolds, `layerID` and
    // `keyframeID` on promo_apply's commands (missing until 2026-09-27, so
    // apply by an author's name failed on every adopted project).
    fn pointer(key: &str, parent: Option<&str>) -> bool {
        matches!(
            key,
            "id" | "layer"
                | "resource"
                | "resourceID"
                | "paletteResourceID"
                | "pathResourceID"
                | "maskResourceID"
                | "imageCutID"
                | "mediaCutID"
                | "layerId"
                | "layerID"
                | "keyframeID"
                | "lutResourceID"
                | "groupID"
                | "sourceResourceID"
                | "libraryID"
                | "themePlateID"
        ) || matches!(
            (parent, key),
            (Some("morph"), "from") | (Some("morph"), "to") | (Some("target"), "member")
        )
    }
    fn walk(
        node: &Value,
        parent: Option<&str>,
        by: &std::collections::HashMap<String, String>,
    ) -> Value {
        match node {
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, value)| {
                        let out = match value {
                            Value::String(s) if pointer(key, parent) => by
                                .get(s)
                                .map(|id| Value::String(id.clone()))
                                .unwrap_or_else(|| value.clone()),
                            other => walk(other, Some(key), by),
                        };
                        (key.clone(), out)
                    })
                    .collect(),
            ),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| walk(item, parent, by)).collect())
            }
            other => other.clone(),
        }
    }
    walk(args, None, &by_spelling)
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("`{key}` is required"))
}

/// "1920x1080" or {"width":1920,"height":1080}.
fn canvas_size(args: &Value) -> Result<(f64, f64), String> {
    match args.get("canvas") {
        Some(Value::String(s)) => {
            let (w, h) = s
                .split_once(['x', 'X'])
                .ok_or("`canvas` looks like \"1920x1080\"")?;
            Ok((
                w.trim().parse().map_err(|_| "`canvas` width")?,
                h.trim().parse().map_err(|_| "`canvas` height")?,
            ))
        }
        Some(Value::Object(o)) => Ok((
            o.get("width")
                .and_then(Value::as_f64)
                .ok_or("`canvas.width`")?,
            o.get("height")
                .and_then(Value::as_f64)
                .ok_or("`canvas.height`")?,
        )),
        _ => Err("`canvas` is required — \"1920x1080\" or {width, height}".into()),
    }
}

/// Palette input: [{name, colorHex}] or {"name": "hex"} — either spelling,
/// normalized to the wire's array-of-entries.
fn palette_entries(args: &Value) -> Result<Vec<Value>, String> {
    match args.get("palette") {
        Some(Value::Array(entries)) => {
            let mut out = Vec::new();
            for entry in entries {
                out.push(json!({
                    "name": required_str(entry, "name")?,
                    "colorHex": required_str(entry, "colorHex")?,
                }));
            }
            Ok(out)
        }
        Some(Value::Object(map)) => {
            let mut out = Vec::new();
            for (key, value) in map {
                let hex = value
                    .as_str()
                    .ok_or_else(|| format!("palette.{key} must be a hex string"))?;
                out.push(json!({ "name": key, "colorHex": hex }));
            }
            Ok(out)
        }
        None => Ok(Vec::new()),
        _ => Err("`palette` is [{name, colorHex}] or {name: hex}".into()),
    }
}

/// A new project folder: metadata.json + Resources/, canvas and palette in,
/// a background layer ready, ids minted. Refuses to overwrite — an existing
/// metadata.json is someone's work, not boilerplate.
pub fn init(args: &Value, root: Option<&Path>) -> Result<String, String> {
    let dir = PathBuf::from(required_str(args, "project")?);
    fence_new_path(&dir, root)?;
    let meta_path = dir.join("metadata.json");
    if meta_path.exists() {
        return Err(format!(
            "{} already exists — promo_init creates, never overwrites",
            meta_path.display()
        ));
    }
    let (width, height) = canvas_size(args)?;
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            dir.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled".into())
        });

    let palette = palette_entries(args)?;
    let has_canvas_colour = palette.iter().any(|p| {
        p["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case("canvas"))
    });

    let mut settings = json!({ "canvasWidth": width, "canvasHeight": height });
    // The composition's caption defaults are sized for 1920x1080: on a
    // 640x360 canvas the first caption sat 642 px below the bottom edge.
    // Scaled to the canvas instead — margins by their own axis, type and
    // padding by the tighter one — so a caption added next lands where it
    // would on the canvas they were made for.
    let defaults = promo_model::CompositionSettings::default();
    let (across, down) = (
        width / defaults.canvas_width,
        height / defaults.canvas_height,
    );
    if (across - 1.0).abs() > 1e-9 || (down - 1.0).abs() > 1e-9 {
        let tight = across.min(down);
        let scaled = |value: f64, by: f64| (value * by).round().max(1.0);
        settings["subtitleFontSize"] = json!(scaled(defaults.subtitle_font_size, tight));
        settings["subtitleVerticalMargin"] = json!(scaled(defaults.subtitle_vertical_margin, down));
        settings["subtitleLeftMargin"] = json!(scaled(defaults.subtitle_left_margin, across));
        settings["subtitleRightMargin"] = json!(scaled(defaults.subtitle_right_margin, across));
        settings["subtitleBackgroundPadding"] =
            json!(scaled(defaults.subtitle_background_padding, tight));
        settings["subtitleBackgroundCornerRadius"] =
            json!(scaled(defaults.subtitle_background_corner_radius, tight));
    }
    if has_canvas_colour {
        settings["backgroundColorHex"] = json!("@canvas");
    }
    if !palette.is_empty() {
        settings["palette"] = json!(palette);
    }
    // The background layer states the ground; with a palette the colour is
    // the settings' own "@canvas", so the layer needs no keyframe at all.
    // Short ids are the author's vocabulary and the tool is an author:
    // a stated `id` is used verbatim, the background layer is always
    // "bg" (documented, and the file reads like the recipes), and only
    // what nobody named gets a canonical UUID.
    let project_id = args
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(mint);
    // The stamp is COMPUTED from what the file uses, never written as a
    // literal. Two writers here carried an 18 from the day they were
    // written; the ladder is at 42, `promo_validate` names the number a
    // file actually needs, and a literal is one more thing to forget.
    let document = json!({
        "id": project_id, "name": name, "createdAt": 0, "state": "recorded",
        "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
        "compositionSettings": settings,
        "resources": [],
        "layers": [{
            "id": "bg", "name": "Background", "sortIndex": 0,
            "kind": "background", "isEnabled": true, "startTime": 0,
            "duration": 0.1, "keyframes": []
        }]
    });
    // Through the parser on the way OUT too: what this tool writes is,
    // provably, what the schema accepts.
    let meta = ProjectMetadata::from_json(&document.to_string())
        .map_err(|e| format!("template rejected by the format itself: {e}"))?;

    std::fs::create_dir_all(dir.join("Resources"))
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    write_metadata(&meta, &meta_path)?;
    Ok(format!(
        "initialized {} ({width}x{height}) — add layers with promo_upsert_layer",
        dir.display()
    ))
}

/// What a host knows about a media file it is staging. The server fills
/// this with ffprobe; an app with AVFoundation; a test with a literal.
#[derive(Debug, Clone, Default)]
pub struct MediaInfo {
    pub duration: Option<f64>,
    /// (width, height) in source pixels — of `normalized` when there is one.
    pub pixels: Option<(f64, f64)>,
    /// A picture the host rewrote so every renderer reads it the same way:
    /// upright, sRGB, PNG — HEIC, an EXIF-rotated photo, a P3 screenshot
    /// (review 2026-09-27, P1-23). These bytes land in `Resources/` as
    /// `<stem>.png` instead of the file as it arrived.
    pub normalized: Option<Vec<u8>>,
}

/// How a host measures media: handed the SOURCE path and whether the file
/// is being staged as video. Best effort — absent facts degrade exactly as
/// the format degrades (a video still needs a duration from somewhere).
pub type Probe<'a> = &'a dyn Fn(&Path, bool) -> MediaInfo;

/// Add or update one layer: image, video or caption, with a placement.
/// Media is COPIED into `Resources/`; a caption is words plus style. Every
/// call re-stretches the background and the composition to cover the
/// layers, so a project built one call at a time is coherent after each.
pub fn upsert_layer(args: &Value, root: Option<&Path>, probe: Probe) -> Result<String, String> {
    let dir = PathBuf::from(required_str(args, "project")?);
    let dir = std::fs::canonicalize(&dir).map_err(|e| format!("project: {e}"))?;
    if let Some(root) = root {
        let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
        if !dir.starts_with(&root) {
            return Err(format!(
                "project is outside the served root {}",
                root.display()
            ));
        }
    }
    let meta_path = dir.join("metadata.json");
    let text = std::fs::read_to_string(&meta_path)
        .map_err(|_| format!("no metadata.json in {} — promo_init first", dir.display()))?;
    editable(&text, &dir)?;
    let mut meta = ProjectMetadata::from_json(&text).map_err(|e| format!("decode: {e}"))?;
    let mut resolved = resolving_handles(&text, args);
    // A built-in sticker (issue #43) is the file: written out, copied in
    // as any SVG is.
    if let Some(spec) = resolved.get("sticker").and_then(Value::as_str) {
        let file = stickers::file(spec)?;
        resolved["file"] = Value::String(file.to_string_lossy().into_owned());
        if resolved.get("kind").is_none() {
            resolved["kind"] = Value::String("image".into());
        }
    }
    let args = &resolved;

    let kind_name = required_str(args, "kind")?;
    if !matches!(kind_name, "image" | "video" | "caption") {
        return Err(format!("kind `{kind_name}` — image, video or caption"));
    }
    let start_time = args.get("startTime").and_then(Value::as_f64);
    let explicit_duration = args.get("duration").and_then(Value::as_f64);
    let fade_in = args.get("fadeIn").and_then(Value::as_f64);
    let frame = args.get("frame").cloned();
    if frame.is_some() && kind_name == "caption" {
        return Err("`frame` dresses media resources; a caption has none".into());
    }
    let placement: Option<Placement> = match args.get("placement") {
        Some(v) => Some(
            serde_json::from_value(v.clone())
                .map_err(|e| format!("placement: {e} (see promo_schema)"))?,
        ),
        None => None,
    };
    if let Some(rule) = &placement {
        if kind_name == "caption" && rule.sizes() {
            return Err(
                "a caption placement takes anchor and offset only — its size is fontSize".into(),
            );
        }
    }

    // Whether this call CREATES or UPDATES decides everything below: a
    // create is a template, an update touches only the fields the call
    // states, because the untouched half of an existing layer is someone's
    // work — a hand-added motion keyframe, a transition, a release pool.
    let wanted_id = args.get("id").and_then(Value::as_str).map(str::to_string);
    let existing_index = {
        let layers = meta.layers.get_or_insert_with(Vec::new);
        wanted_id
            .as_ref()
            .and_then(|id| layers.iter().position(|l| &l.id == id))
    };

    // The resource half: media is copied in when a `file` is given —
    // REQUIRED on create for image/video, optional on update (a repoint).
    let mut resource_note = String::new();
    let mut probed_duration = None;
    let file_arg = args.get("file").and_then(Value::as_str);
    if kind_name != "caption" && existing_index.is_none() && file_arg.is_none() {
        return Err("`file` is required when creating an image or video layer".into());
    }
    let resource_id = match (kind_name, file_arg) {
        ("caption", _) | (_, None) => None,
        (_, Some(file)) if kind_name == "image" && is_svg(Path::new(file)) => {
            // An SVG stays itself: a vector resource the core draws.
            let id = args
                .get("resourceId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(mint);
            let (record, note) = vector_record(&dir, Path::new(file), &id, None)?;
            let mut record = record;
            if let Some(dress) = &frame {
                record["frame"] = dress.clone();
            }
            let resource: ProjectResource = serde_json::from_value(record)
                .map_err(|e| format!("resource template rejected by the format: {e}"))?;
            resource_note = note;
            meta.resources.get_or_insert_with(Vec::new).push(resource);
            Some(id)
        }
        (_, Some(file)) => {
            let source = PathBuf::from(file);
            if !source.exists() {
                return Err(format!("file {} does not exist", source.display()));
            }
            let info = probe(&source, kind_name == "video");
            let filename = stage_into_resources(&dir, &source, &info)?;
            let id = args
                .get("resourceId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(mint);
            let mut record = json!({
                "id": id, "kind": kind_name, "filename": filename,
                "displayName": source.file_stem().unwrap_or_default().to_string_lossy(),
                "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": []
            });
            // The source's own pixels, stamped the way the app stamps them
            // on import: placement anchors and widths resolve against the
            // aspect, and an unmeasured source is positioned as a SQUARE —
            // which the validator names. The HOST measures (ffprobe here,
            // AVFoundation in an app); this code only writes what it learns.
            if let Some((w, h)) = info.pixels {
                if kind_name == "video" {
                    record["videoNaturalWidth"] = json!(w);
                    record["videoNaturalHeight"] = json!(h);
                } else {
                    record["pixelWidth"] = json!(w);
                    record["pixelHeight"] = json!(h);
                }
            }
            if kind_name == "video" {
                let seconds = explicit_duration.or(info.duration).ok_or_else(|| {
                    format!(
                        "no duration for {} — pass `duration`, or probe the file",
                        source.display()
                    )
                })?;
                probed_duration = Some(seconds);
                record["duration"] = json!(seconds);
                record["trimStart"] = json!(0);
                record["trimEnd"] = json!(seconds);
            }
            if let Some(dress) = &frame {
                record["frame"] = dress.clone();
            }
            let resource: ProjectResource = serde_json::from_value(record)
                .map_err(|e| format!("resource template rejected by the format: {e}"))?;
            resource_note = format!(", resource {id} ({filename})");
            meta.resources.get_or_insert_with(Vec::new).push(resource);
            Some(id)
        }
    };

    // A caption update's words and style, written once the layer borrow
    // ends — onto the caption resource the layer shows, where the
    // renderer reads them (promo_editor::document::write_caption).
    let mut caption_edit: Option<(Option<Value>, Value)> = None;
    let layers = meta.layers.get_or_insert_with(Vec::new);
    let next_sort = layers.iter().map(|l| l.sort_index + 1).max().unwrap_or(0);
    let layer_id = wanted_id.unwrap_or_else(mint);

    match existing_index {
        // UPDATE: mutate exactly what was stated. Nothing here rebuilds the
        // layer — the first version of this tool did, and "nudge the card
        // 20px" deleted the push-in keyframe someone had added by hand.
        Some(i) => {
            let wire_kind: ProjectLayerKind =
                serde_json::from_value(json!(kind_name)).map_err(|e| e.to_string())?;
            if layers[i].kind != wire_kind {
                return Err(format!(
                    "layer {layer_id} is a {:?} — upsert cannot change a layer's kind",
                    layers[i].kind
                ));
            }
            if let Some(name) = args.get("name").and_then(Value::as_str) {
                layers[i].name = name.to_string();
            }
            // Seconds set here are seconds: a musical value the field held
            // goes (`promo_model::musical::forget`).
            let specs = &mut layers[i].time_specs;
            if start_time.is_some() {
                promo_model::musical::forget(specs, "startTime");
            }
            if explicit_duration.or(probed_duration).is_some() {
                promo_model::musical::forget(specs, "duration");
            }
            if fade_in.is_some() {
                promo_model::musical::forget(specs, "fadeIn");
            }
            if let Some(t) = start_time {
                layers[i].start_time = t;
                // Stated outright: `after` no longer places it.
                layers[i].after = None;
            }
            if let Some(d) = explicit_duration.or(probed_duration) {
                layers[i].duration = Some(d);
            }
            if let Some(f) = fade_in {
                layers[i].fade_in = Some(f);
            }
            if let Some(id) = &resource_id {
                layers[i].resource_id = Some(id.clone());
            }
            // A frame with no new file dresses the resource the layer
            // already shows.
            if let (Some(dress), None) = (&frame, &resource_id) {
                let shown = layers[i]
                    .resource_id
                    .clone()
                    .ok_or("`frame` needs a resource — this layer shows none")?;
                let parsed = serde_json::from_value(dress.clone())
                    .map_err(|e| format!("frame: {e} (see promo_schema)"))?;
                let resources = meta.resources.get_or_insert_with(Vec::new);
                let resource = resources
                    .iter_mut()
                    .find(|r| r.id == shown)
                    .ok_or("the layer's resource is not in this project")?;
                resource.frame = Some(parsed);
            }
            if kind_name == "caption" {
                let words = args
                    .get("captionText")
                    .and_then(Value::as_str)
                    .map(|words| json!(words));
                let mut style = serde_json::Map::new();
                if let Some(rule) = &placement {
                    style.insert(
                        "placement".into(),
                        serde_json::to_value(rule).map_err(|e| e.to_string())?,
                    );
                }
                for key in ["fontSize", "tracking", "lineHeight"] {
                    if let Some(number) = args.get(key).and_then(Value::as_f64) {
                        style.insert(key.into(), json!(number));
                    }
                }
                if let Some(weight) = args.get("weight") {
                    let _: promo_model::SubtitleFontWeight = serde_json::from_value(weight.clone())
                        .map_err(|_| WEIGHT_NAMES.to_string())?;
                    style.insert("weight".into(), weight.clone());
                }
                if words.is_some() || !style.is_empty() {
                    caption_edit = Some((words, Value::Object(style)));
                }
            } else if let Some(rule) = &placement {
                // Placement MERGES into the earliest keyframe; every other
                // keyframe — the motion someone added in JSON — survives.
                match layers[i]
                    .keyframes
                    .iter_mut()
                    .min_by(|a, b| a.time.total_cmp(&b.time))
                {
                    Some(first) => first.placement = Some(rule.clone()),
                    None => {
                        let keyframe: promo_model::ProjectLayerKeyframe =
                            serde_json::from_value(json!({
                                "id": mint(), "time": 0, "transitionDuration": 0,
                                "placement": serde_json::to_value(rule)
                                    .map_err(|e| e.to_string())?
                            }))
                            .map_err(|e| format!("keyframe: {e}"))?;
                        layers[i].keyframes.push(keyframe);
                    }
                }
            }
        }
        // CREATE: the template, decoded by the format's own parser.
        None => {
            let mut record = json!({
                "id": layer_id, "name": args
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or(match kind_name {
                        "caption" => "Caption",
                        "video" => "Clip",
                        _ => "Picture",
                    }),
                "sortIndex": next_sort, "kind": kind_name, "isEnabled": true,
                "startTime": start_time.unwrap_or(0.0),
                "duration": explicit_duration.or(probed_duration).unwrap_or(3.0),
                "keyframes": []
            });
            if let Some(id) = &resource_id {
                record["resourceID"] = json!(id);
            }
            if let Some(f) = fade_in {
                record["fadeIn"] = json!(f);
            }
            if kind_name == "caption" {
                if let Some(words) = args.get("captionText").and_then(Value::as_str) {
                    record["captionText"] = json!(words);
                }
                let mut style = json!({});
                if let Some(rule) = &placement {
                    style["placement"] = serde_json::to_value(rule).map_err(|e| e.to_string())?;
                }
                if let Some(size) = args.get("fontSize").and_then(Value::as_f64) {
                    style["fontSize"] = json!(size);
                }
                if let Some(step) = args.get("tracking").and_then(Value::as_f64) {
                    style["tracking"] = json!(step);
                }
                if let Some(multiple) = args.get("lineHeight").and_then(Value::as_f64) {
                    style["lineHeight"] = json!(multiple);
                }
                if let Some(weight) = args.get("weight") {
                    // Decoded here rather than left to the layer template, so a
                    // misspelt weight is named instead of failing as "layer
                    // template rejected by the format".
                    let parsed: promo_model::SubtitleFontWeight =
                        serde_json::from_value(weight.clone())
                            .map_err(|_| WEIGHT_NAMES.to_string())?;
                    style["weight"] = serde_json::to_value(parsed).map_err(|e| e.to_string())?;
                }
                record["captionStyle"] = style;
            } else if let Some(rule) = &placement {
                record["keyframes"] = json!([{
                    "id": mint(), "time": 0, "transitionDuration": 0,
                    "placement": serde_json::to_value(rule).map_err(|e| e.to_string())?
                }]);
            }
            let layer: ProjectLayer = serde_json::from_value(record)
                .map_err(|e| format!("layer template rejected by the format: {e}"))?;
            layers.push(layer);
        }
    }
    if let Some((words, style)) = caption_edit {
        promo_editor::document::write_caption(&mut meta, &layer_id, words.as_ref(), Some(&style))?;
    }
    let layers = meta.layers.get_or_insert_with(Vec::new);

    // The boilerplate arithmetic: composition and background cover the show.
    let end = layers
        .iter()
        .filter(|l| l.kind != ProjectLayerKind::Background)
        .filter_map(|l| l.duration.map(|d| l.start_time + d))
        .fold(0.0_f64, f64::max);
    for layer in layers.iter_mut() {
        if layer.kind == ProjectLayerKind::Background {
            layer.duration = Some(end.max(0.1));
        }
    }
    meta.trim_end = end;
    meta.video_duration = end;

    write_metadata(&meta, &meta_path)?;
    // Issue #9: the layout findings for THIS layer ride the reply, so an
    // agent fixes a flush caption in the same turn.
    // The whole project's layout, not just this layer's: the caption a new
    // layer now sits on top of belongs to a different layer, and that is
    // exactly the case an agent needs told.
    let notes = layout_notes(&meta, None);
    Ok(format!(
        "upserted layer {layer_id}{resource_note}; composition runs {end}s{notes}"
    ))
}

/// Layout warnings (a caption at an edge, under a picture; a viewport
/// cropping a plate) as lines under a reply, or nothing.
fn layout_notes(meta: &ProjectMetadata, only: Option<&str>) -> String {
    let found = promo_timeline::layout_check::layout_warnings_for(meta, only);
    if found.is_empty() {
        String::new()
    } else {
        let mut out = String::from("\nlayout:");
        for w in found {
            out.push_str("\n  - ");
            out.push_str(&w);
        }
        out
    }
}

/// The motion half of the scaffold (issue #1): one keyframe, created or
/// merged, in the format's own language — a second placement keyframe is a
/// push-in, viewport keyframes are a Ken Burns, colorHex keyframes ramp a
/// background. UPDATE touches only the stated fields, exactly the
/// discipline `upsert_layer` learned the hard way; CREATE without a stated
/// ramp defaults `transitionDuration` to span from the previous keyframe —
/// "ramp the whole way there" is what a push-in means, and a stated 0 is
/// preserved. Deeper structures — swaps, waits, motion paths — stay
/// ordinary JSON edits.
pub fn upsert_keyframe(args: &Value, root: Option<&Path>) -> Result<String, String> {
    let dir = PathBuf::from(required_str(args, "project")?);
    let dir = std::fs::canonicalize(&dir).map_err(|e| format!("project: {e}"))?;
    if let Some(root) = root {
        let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
        if !dir.starts_with(&root) {
            return Err(format!(
                "project is outside the served root {}",
                root.display()
            ));
        }
    }
    let meta_path = dir.join("metadata.json");
    let text = std::fs::read_to_string(&meta_path)
        .map_err(|_| format!("no metadata.json in {} — promo_init first", dir.display()))?;
    editable(&text, &dir)?;
    let mut meta = ProjectMetadata::from_json(&text).map_err(|e| format!("decode: {e}"))?;
    let resolved = resolving_handles(&text, args);
    let args = &resolved;

    let layer_id = required_str(args, "layer")?.to_string();
    let layers = meta.layers.get_or_insert_with(Vec::new);
    let layer = layers
        .iter_mut()
        .find(|l| l.id == layer_id)
        .ok_or_else(|| format!("no layer `{layer_id}` — promo_inspect lists the ids"))?;

    if let Some(spelling) = args.get("easing").and_then(Value::as_str) {
        let known = promo_model::Easing::wire().values;
        if !known.contains(&spelling) {
            return Err(format!(
                "easing `{spelling}` — {} (the renderer would degrade a typo to linear \
                 silently; this tool refuses it instead)",
                known.join(", ")
            ));
        }
    }
    if let Some(v) = args.get("overshoot") {
        match v.as_f64() {
            Some(o) if (0.0..=promo_model::MAX_OVERSHOOT).contains(&o) => {}
            _ => {
                return Err(format!(
                    "overshoot {v} — a share of the move, 0 to {} (0.1 when absent)",
                    promo_model::MAX_OVERSHOOT
                ))
            }
        }
    }
    let placement: Option<Placement> = match args.get("placement") {
        Some(v) => Some(
            serde_json::from_value(v.clone())
                .map_err(|e| format!("placement: {e} (see promo_schema)"))?,
        ),
        None => None,
    };
    let viewport: Option<[f64; 4]> = match args.get("viewport") {
        Some(v) => Some(
            serde_json::from_value(v.clone())
                .map_err(|_| "viewport is [x, y, w, h], unit source coordinates".to_string())?,
        ),
        None => None,
    };
    let time = args.get("time").and_then(Value::as_f64);

    let wanted_id = args.get("id").and_then(Value::as_str).map(str::to_string);
    let existing = wanted_id
        .as_ref()
        .and_then(|id| layer.keyframes.iter().position(|k| &k.id == id));

    let number = |key: &str| -> Option<f64> { args.get(key).and_then(Value::as_f64) };
    let (keyframe_id, moment) = match existing {
        Some(i) => {
            let k = &mut layer.keyframes[i];
            if let Some(t) = time {
                k.time = t;
                promo_model::musical::forget(&mut k.time_specs, "time");
            }
            if let Some(rule) = placement {
                k.placement = Some(rule);
            }
            if let Some(window) = viewport {
                k.viewport = Some(window);
            }
            if let Some(v) = number("opacity") {
                k.opacity = Some(v);
            }
            if let Some(v) = number("zoom") {
                k.zoom = Some(v);
            }
            if let Some(v) = number("fontSize") {
                k.font_size = Some(v);
            }
            if let Some(v) = number("transitionDuration") {
                k.transition_duration = v;
            }
            if let Some(v) = number("tiltX") {
                k.tilt_x = Some(v);
            }
            if let Some(v) = number("tiltY") {
                k.tilt_y = Some(v);
            }
            if let Some(v) = number("overshoot") {
                k.overshoot = Some(v);
            }
            if let Some(hex) = args.get("colorHex").and_then(Value::as_str) {
                k.color_hex = Some(hex.to_string());
            }
            if let Some(spelling) = args.get("easing") {
                k.easing =
                    Some(serde_json::from_value(spelling.clone()).map_err(|e| e.to_string())?);
            }
            (k.id.clone(), k.time)
        }
        None => {
            let t = time.ok_or("`time` is required when creating a keyframe")?;
            // The default ramp: from the previous keyframe all the way here.
            let previous = layer
                .keyframes
                .iter()
                .map(|k| k.time)
                .filter(|earlier| *earlier < t)
                .fold(f64::NEG_INFINITY, f64::max);
            let ramp = number("transitionDuration").unwrap_or(if previous.is_finite() {
                t - previous
            } else {
                0.0
            });
            let mut record = json!({
                "id": wanted_id.clone().unwrap_or_else(mint),
                "time": t, "transitionDuration": ramp,
            });
            for key in ["opacity", "zoom", "fontSize", "tiltX", "tiltY", "overshoot"] {
                if let Some(v) = number(key) {
                    record[key] = json!(v);
                }
            }
            if let Some(rule) = &placement {
                record["placement"] = serde_json::to_value(rule).map_err(|e| e.to_string())?;
            }
            if let Some(window) = viewport {
                record["viewport"] = json!(window);
            }
            if let Some(hex) = args.get("colorHex").and_then(Value::as_str) {
                record["colorHex"] = json!(hex);
            }
            if let Some(spelling) = args.get("easing") {
                record["easing"] = spelling.clone();
            }
            let keyframe: promo_model::ProjectLayerKeyframe =
                serde_json::from_value(record).map_err(|e| format!("keyframe: {e}"))?;
            let id = keyframe.id.clone();
            layer.keyframes.push(keyframe);
            (id, t)
        }
    };
    // Keyframes read in time order; hand-authored order is preserved for
    // equal times (stable sort).
    layer.keyframes.sort_by(|a, b| a.time.total_cmp(&b.time));
    let count = layer.keyframes.len();

    write_metadata(&meta, &meta_path)?;
    Ok(format!(
        "upserted keyframe {keyframe_id} on layer {layer_id} at {moment}s — \
         the layer has {count} keyframe(s)"
    ))
}

/// What a command of `kind` takes, from the editor's own Command schema —
/// its fields by name, the required ones first — or, for a kind no command
/// has, the kinds there are. An apply error used to point at
/// promo_schema_types: 80 KB to find one command's fields in.
fn command_hint(kind: &str) -> String {
    let schema = promo_editor::command_schema();
    let variants: Vec<Value> = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let tag = |variant: &Value| -> Option<String> {
        let kind = variant.pointer("/properties/kind")?;
        kind.get("const")
            .and_then(Value::as_str)
            .or_else(|| {
                kind.get("enum")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
            })
            .map(String::from)
    };
    let mut kinds: Vec<String> = variants.iter().filter_map(tag).collect();
    kinds.sort();
    let Some(variant) = variants.iter().find(|v| tag(v).as_deref() == Some(kind)) else {
        return if kind == "?" {
            format!("every command names its `kind`: {}", kinds.join(", "))
        } else {
            format!(
                "`{kind}` is not a command — the commands are {}",
                kinds.join(", ")
            )
        };
    };
    let required: Vec<&str> = variant
        .get("required")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter(|k| *k != "kind")
                .collect()
        })
        .unwrap_or_default();
    let mut optional: Vec<&str> = variant
        .get("properties")
        .and_then(Value::as_object)
        .map(|p| {
            p.keys()
                .map(String::as_str)
                .filter(|k| *k != "kind" && !required.contains(k))
                .collect()
        })
        .unwrap_or_default();
    optional.sort_unstable();
    let mut parts = Vec::new();
    if !required.is_empty() {
        parts.push(format!("needs {}", required.join(", ")));
    }
    if !optional.is_empty() {
        parts.push(format!("may take {}", optional.join(", ")));
    }
    if parts.is_empty() {
        format!("`{kind}` takes nothing but its kind")
    } else {
        format!(
            "`{kind}` {} (a field's own shape is in promo_schema_types)",
            parts.join("; ")
        )
    }
}

/// Editor commands from their JSON, each refused with what that command
/// takes (see [`command_hint`]) — one reading for the headless
/// `promo_apply` and the apps' document, whose refusal used to reach no one
/// (review 2026-09-27, P2-45).
/// Seconds between 1970-01-01 and 2001-01-01, the apps' reference date.
const REFERENCE_EPOCH_OFFSET: f64 = 978_307_200.0;

/// Now as `createdAt` reads it: seconds since 2001-01-01, the apps' own
/// clock (Swift's `timeIntervalSinceReferenceDate`). Unix seconds here put
/// every CLI-made show 31 years in the future in the app — "Created Oct 1,
/// 2057" (seen 2026-10-01).
fn reference_seconds_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() - REFERENCE_EPOCH_OFFSET)
        .unwrap_or(0.0)
}

pub fn parse_commands(raw: &[Value]) -> Result<Vec<promo_editor::Command>, String> {
    // An author's commands: a caption's words and style go where the
    // renderer reads them (promo_editor::document::write_caption) — the
    // apps' own literal layer diffs never come through here.
    fn as_author(command: &mut promo_editor::Command) {
        match command {
            promo_editor::Command::UpdateLayer { author, .. } => *author = true,
            promo_editor::Command::InComposition { command, .. } => as_author(command),
            _ => {}
        }
    }
    raw.iter()
        .enumerate()
        .map(|(i, c)| {
            let kind = c.get("kind").and_then(Value::as_str).unwrap_or("?");
            serde_json::from_value(c.clone())
                .map(|mut command| {
                    as_author(&mut command);
                    command
                })
                .map_err(|e| format!("commands[{i}] ({kind}): {e} — {}", command_hint(kind)))
        })
        .collect()
}

/// The whole vocabulary through one door (REVIEW-2026-09 P2): a batch of
/// promo-editor `Command`s applied to the file as ONE atomic group — every
/// command succeeds or the file is untouched — through the same `Document`
/// the editors use, so an agent's "delete this layer, move that one under
/// it, give it a wipe" is the exact mutation a person's gesture would be.
/// The scaffold tools stay for what they teach; this is for everything
/// else the format can say.
pub fn apply(args: &Value, root: Option<&Path>) -> Result<String, String> {
    let dir = PathBuf::from(required_str(args, "project")?);
    let dir = std::fs::canonicalize(&dir).map_err(|e| format!("project: {e}"))?;
    if let Some(root) = root {
        let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
        if !dir.starts_with(&root) {
            return Err(format!(
                "project is outside the served root {}",
                root.display()
            ));
        }
    }
    let meta_path = dir.join("metadata.json");
    let text = std::fs::read_to_string(&meta_path)
        .map_err(|_| format!("no metadata.json in {} — promo_init first", dir.display()))?;
    editable(&text, &dir)?;
    let resolved = resolving_handles(&text, args);
    let args = &resolved;

    let raw = args
        .get("commands")
        .and_then(Value::as_array)
        .ok_or("`commands` is required — an array of {\"kind\": ..., ...}")?;
    if raw.is_empty() {
        return Err("`commands` is empty — nothing to apply".into());
    }
    let commands = parse_commands(raw)?;
    let kinds: Vec<String> = raw
        .iter()
        .map(|c| {
            c.get("kind")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string()
        })
        .collect();

    let mut document = promo_editor::Document::open(&text)?;
    document.set_vector_host(Box::new(VectorFolder::new(dir.join("Resources"))));
    document
        .apply_group(&commands)
        .map_err(|e| format!("nothing applied — {e}"))?;
    let meta = ProjectMetadata::from_json(&document.to_json()?)
        .map_err(|e| format!("the edited document no longer parses: {e}"))?;
    write_metadata(&meta, &meta_path)?;
    // No history outlives this call, so words no SVG has any more take
    // their outlines with them.
    promo_svg::prune_outlines(&meta, &dir.join("Resources"));
    Ok(applied_answer(&meta, &kinds))
}

/// A project's `Resources/` as the document's host for SVG element edits
/// (SVG-PLAN.md slice 2): promo-svg's classification of each vector's
/// file, read once per file state, and outlines for new words made with
/// this machine's fonts. The headless `promo_apply` and the apps' document
/// (promo-ffi) both use it, so both refuse the same edits in the same
/// words.
pub struct VectorFolder {
    resources: PathBuf,
    models: std::collections::HashMap<String, (String, std::sync::Arc<promo_svg::Model>)>,
}

impl VectorFolder {
    pub fn new(resources: PathBuf) -> VectorFolder {
        VectorFolder {
            resources,
            models: Default::default(),
        }
    }

    fn model(
        &mut self,
        resource: &ProjectResource,
    ) -> Result<std::sync::Arc<promo_svg::Model>, String> {
        let block = promo_model::vector::block(resource).unwrap_or_default();
        let state = format!(
            "{}\u{1f}{}\u{1f}{}",
            resource.filename,
            block.outlines.as_deref().unwrap_or(""),
            block.source_hash.as_deref().unwrap_or("")
        );
        if let Some((held, model)) = self.models.get(&resource.id) {
            if *held == state {
                return Ok(model.clone());
            }
        }
        let model = promo_svg::load(&self.resources, resource)?.model()?;
        self.models
            .insert(resource.id.clone(), (state, model.clone()));
        Ok(model)
    }
}

impl promo_editor::VectorHost for VectorFolder {
    fn check(
        &mut self,
        resource: &ProjectResource,
        o: &promo_model::vector::VectorOverride,
    ) -> Result<String, String> {
        self.model(resource)?.check(o, true)
    }

    fn outline(
        &mut self,
        resource: &ProjectResource,
        texts: &[(String, String)],
    ) -> Result<Value, String> {
        promo_svg::outline(&self.resources, &resource.filename, texts)
            .map(|made| made["svg"].clone())
    }

    fn convert(&mut self, resource: &ProjectResource, nodes: &[String]) -> Result<Value, String> {
        let picture = promo_svg::load(&self.resources, resource)?;
        let overrides = promo_model::vector::overrides(resource);
        let done = picture
            .convert(&overrides, Some(nodes), true)
            .map_err(|e| e.to_string())?;
        Ok(serde_json::json!({"drawing": done.drawing, "nodes": done.nodes}))
    }
}

/// What `promo_apply` answers once its commands landed: how many, which
/// kinds, and the layout notes of the result — the headless server's words
/// and the apps' document path's (review 2026-09-27, P2-45).
pub fn applied_answer(meta: &ProjectMetadata, kinds: &[String]) -> String {
    let notes = layout_notes(meta, None);
    format!(
        "applied {} command(s) as one step: {}{notes}",
        kinds.len(),
        kinds.join(", ")
    )
}

/// The wizard, for agents (REVIEW-2026-09 A2): pictures and clips in, a
/// complete show out — the SAME `promo_editor::author` the Windows wizard
/// runs, ported rule for rule from the Mac wizard. This function is the
/// host half the core deliberately leaves out: the folder, the copies into
/// Resources/, the probing (pixels; a clip's length is the file's), and the
/// spec assembled from only what the call states so the core's defaults
/// decide the rest. Never overwrites.
pub fn slideshow(args: &Value, root: Option<&Path>, probe: Probe) -> Result<String, String> {
    let dir = PathBuf::from(required_str(args, "project")?);
    fence_new_path(&dir, root)?;
    let meta_path = dir.join("metadata.json");
    if meta_path.exists() {
        return Err(format!(
            "{} already exists — promo_slideshow creates, never overwrites",
            meta_path.display()
        ));
    }
    let wanted = args
        .get("slides")
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
        .ok_or("`slides` is required — [{file, caption?, duration?, looped?}, ...]")?;
    std::fs::create_dir_all(dir.join("Resources"))
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;

    let mut slides = Vec::with_capacity(wanted.len());
    for (i, slide) in wanted.iter().enumerate() {
        let file = slide
            .get("file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("slides[{i}].file is required"))?;
        let source = PathBuf::from(file);
        if !source.exists() {
            return Err(format!(
                "slides[{i}]: file {} does not exist",
                source.display()
            ));
        }
        let extension = source
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let is_video = matches!(extension.as_str(), "mp4" | "mov" | "m4v" | "webm" | "mkv");
        let info = probe(&source, is_video);
        let filename = stage_into_resources(&dir, &source, &info)?;
        let mut record = json!({
            "filename": filename,
            "kind": if is_video { "video" } else { "image" },
        });
        if let Some((w, h)) = info.pixels {
            record["pixelWidth"] = json!(w);
            record["pixelHeight"] = json!(h);
        }
        // Seconds on screen: stated, else a clip's own length (the file is
        // the answer), else the wizard's default for a picture.
        if let Some(seconds) = slide.get("duration").and_then(Value::as_f64) {
            record["duration"] = json!(seconds);
        } else if is_video {
            if let Some(seconds) = info.duration {
                record["duration"] = json!(seconds);
            }
        }
        for key in ["caption", "displayName", "transitionDuration", "looped"] {
            if let Some(v) = slide.get(key) {
                record[key] = v.clone();
            }
        }
        slides.push(record);
    }

    let name = args
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            dir.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Show".into())
        });
    let created_at = reference_seconds_now();
    let mut spec = json!({ "name": name, "createdAt": created_at, "slides": slides });
    for key in [
        "kind",
        "transition",
        "transitionEdge",
        "direction",
        "sizing",
        "device",
        "framing",
        "arrangement",
        "turns",
        "body",
        "angle",
        "change",
        "material",
        "narration",
        "backgroundColorHex",
    ] {
        if let Some(v) = args.get(key) {
            spec[key] = v.clone();
        }
    }
    if args.get("canvas").is_some() {
        let (w, h) = canvas_size(args)?;
        spec["canvasWidth"] = json!(w);
        spec["canvasHeight"] = json!(h);
    }
    let kind = spec["kind"].as_str().unwrap_or("classic").to_string();
    let music = beat_music(args, &kind)?;
    let spec: promo_editor::author::AuthorSpec =
        serde_json::from_value(spec).map_err(|e| format!("slideshow: {e}"))?;
    let mut authored = promo_editor::author::author(&spec)?;
    let mut cut = String::new();
    if let Some(music) = music {
        let (text, said) = cut_to_music(
            &authored,
            &dir,
            &music,
            args.get("transition").is_some(),
            probe,
        )?;
        authored = text;
        cut = said;
    }
    let meta = ProjectMetadata::from_json(&authored)
        .map_err(|e| format!("the show the wizard wrote no longer parses: {e}"))?;
    // (the stamp is computed by `write_metadata`)
    write_metadata(&meta, &meta_path)?;
    // A show cut to music is as long as its beats make it — known once the
    // song is measured, not here.
    let length = if cut.is_empty() {
        format!(", {:.1}s", meta.video_duration)
    } else {
        String::new()
    };
    Ok(format!(
        "authored a {kind} show at {}: {} slide(s){length}{cut} — refine with the tools, or open it",
        dir.display(),
        wanted.len()
    ))
}

/// What `music`, `beatsPerSlide` and `startOn` ask of a show.
struct BeatMusic {
    file: PathBuf,
    beats: Vec<f64>,
    start_on: String,
}

fn beat_music(args: &Value, kind: &str) -> Result<Option<BeatMusic>, String> {
    let Some(file) = args.get("music") else {
        if args.get("beatsPerSlide").is_some() || args.get("startOn").is_some() {
            return Err("beatsPerSlide and startOn cut a show to `music` — name the song".into());
        }
        return Ok(None);
    };
    let file = file
        .as_str()
        .ok_or("`music` is the path of an audio file")?;
    if kind != "classic" {
        return Err(format!(
            "music cuts a classic show (one slide at a time on the beat), not a {kind} one"
        ));
    }
    let file = PathBuf::from(file);
    if !file.exists() {
        return Err(format!("music: file {} does not exist", file.display()));
    }
    let beats = match args.get("beatsPerSlide") {
        None => vec![2.0],
        Some(Value::Number(n)) => vec![n.as_f64().unwrap_or(0.0)],
        Some(Value::Array(list)) if !list.is_empty() => {
            list.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect()
        }
        Some(_) => return Err("beatsPerSlide is a number of beats, or a list cycled".into()),
    };
    if beats.iter().any(|b| !(b.is_finite() && *b > 0.0)) {
        return Err("beatsPerSlide: every length is more than 0 beats".into());
    }
    let start_on = args
        .get("startOn")
        .map(|v| {
            v.as_str()
                .filter(|s| matches!(*s, "downbeat" | "beat"))
                .map(str::to_string)
                .ok_or("startOn is \"downbeat\" (default) or \"beat\"")
        })
        .transpose()?
        .unwrap_or_else(|| "downbeat".into());
    Ok(Some(BeatMusic {
        file,
        beats,
        start_on,
    }))
}

/// The authored classic show cut to a song, the beat-cut recipe's shape:
/// the song copied in as an audio resource that an audio layer plays from
/// 0 s, `compositionSettings.beatClock` on it, the slides in a `sequence`
/// of `beatsPerSlide` (cycled) from the first downbeat (`{"bar": 1}`) or the
/// song's first beat (a start of 0 s, which snaps to it), each caption
/// riding its picture (`timing` on the layer below it). The show ENDS with
/// its last slide — on a downbeat when it starts on one (the last slide
/// takes the beats to the bar) — the sound anchored to that end and faded
/// over its last beat; no background layer (the canvas colour shows) and no
/// stored length to outlast it. Slides hard-cut unless a transition was
/// asked for, and then it lasts a quarter of a beat — never longer than a
/// slide.
fn cut_to_music(
    authored: &str,
    dir: &Path,
    music: &BeatMusic,
    asked_transition: bool,
    probe: Probe,
) -> Result<(String, String), String> {
    let mut doc: Value =
        serde_json::from_str(authored).map_err(|e| format!("the wizard's show: {e}"))?;
    let info = probe(&music.file, true);
    let filename = copy_into_resources(dir, &music.file)?;
    let song = mint();
    let mut layers = doc["layers"].as_array().cloned().unwrap_or_default();
    // The canvas colour stands behind the slides; a background layer would
    // be one more length to outlast them.
    layers.retain(|l| l["kind"] != "background");
    layers.sort_by(|a, b| {
        a["sortIndex"]
            .as_f64()
            .unwrap_or(0.0)
            .total_cmp(&b["sortIndex"].as_f64().unwrap_or(0.0))
    });
    let slides: Vec<usize> = layers
        .iter()
        .enumerate()
        .filter(|(_, l)| matches!(l["kind"].as_str(), Some("image" | "video")))
        .map(|(i, _)| i)
        .collect();
    let mut lengths: Vec<f64> = (0..slides.len())
        .map(|n| music.beats[n % music.beats.len()])
        .collect();
    let mut total_beats: f64 = lengths.iter().sum();
    // From a downbeat, end on one: the last slide holds to the bar.
    if music.start_on == "downbeat" {
        let over = total_beats % 4.0;
        if over > 1e-9 {
            if let Some(last) = lengths.last_mut() {
                *last += 4.0 - over;
                total_beats += 4.0 - over;
            }
        }
    }
    let mut sequence = Vec::new();
    for (n, &i) in slides.iter().enumerate() {
        sequence.push(json!({ "layer": layers[i]["id"], "beats": lengths[n] }));
        if n == 0 {
            layers[i]["startTime"] = if music.start_on == "beat" {
                json!(0)
            } else {
                json!({ "bar": 1 })
            };
        }
        let layer = layers[i].as_object_mut().ok_or("a slide is not a layer")?;
        if asked_transition {
            if layer.contains_key("fadeIn") {
                layer.insert("fadeIn".into(), json!({ "beats": 0.25 }));
            }
            if let Some(Value::Object(t)) = layer.get_mut("transitionIn") {
                t.insert("duration".into(), json!({ "beats": 0.25 }));
            }
        } else {
            layer.remove("fadeIn");
            layer.remove("transitionIn");
        }
    }
    // A caption arrives and leaves with the picture under it.
    for i in 1..layers.len() {
        if layers[i]["kind"] == "caption"
            && matches!(layers[i - 1]["kind"].as_str(), Some("image" | "video"))
        {
            layers[i]["timing"] = json!({
                "start": { "from": "previousStart", "offset": 0 },
                "end": { "from": "previousEnd", "offset": 0 }
            });
        }
    }
    let top = layers
        .iter()
        .filter_map(|l| l["sortIndex"].as_i64())
        .max()
        .unwrap_or(0);
    let display = music
        .file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Music".into());
    // The sound: from 0 s to the last slide's end — the layer just below
    // it, the last slide or the caption riding it — faded over a beat.
    let estimate = total_beats * 0.5 + 2.0;
    layers.push(json!({
        "id": mint(), "name": "Music", "sortIndex": top + 1, "kind": "audio",
        "isEnabled": true, "startTime": 0, "duration": estimate, "resourceID": song,
        "timing": { "end": { "from": "previousEnd", "offset": 0 } },
        "fadeOut": { "beats": 1 },
        "keyframes": []
    }));
    doc["layers"] = Value::Array(layers);
    let mut resource = json!({
        "id": song, "kind": "audio", "filename": filename, "displayName": display,
        "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": []
    });
    if let Some(d) = info.duration {
        resource["duration"] = json!(d);
    }
    doc["resources"]
        .as_array_mut()
        .ok_or("the wizard's show has no resources")?
        .push(resource);
    doc["compositionSettings"]["beatClock"] = json!({ "resourceID": song });
    doc["compositionSettings"]["sequence"] = Value::Array(sequence);
    // No stored length: the show ends where its last slide does.
    doc["trimEnd"] = json!(0);
    doc["videoDuration"] = json!(0);
    let said = format!(
        ", cut to {filename}: {} slide(s) on its beats ({} beats), from its first {}, ending \
         with the last slide",
        slides.len(),
        total_beats,
        music.start_on
    );
    Ok((doc.to_string(), said))
}

/// The fenced, existing project: its folder and its metadata text.
fn open_existing(
    args: &Value,
    key: &str,
    root: Option<&Path>,
) -> Result<(PathBuf, String), String> {
    let raw = required_str(args, key)?;
    let mut dir = std::fs::canonicalize(raw).map_err(|e| format!("{key}: {e}"))?;
    if dir.is_file() {
        dir = dir.parent().map(Path::to_path_buf).unwrap_or(dir);
    }
    if let Some(root) = root {
        let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
        if !dir.starts_with(&root) {
            return Err(format!(
                "{key} is outside the served root {}",
                root.display()
            ));
        }
    }
    let text = std::fs::read_to_string(dir.join("metadata.json"))
        .map_err(|_| format!("no metadata.json in {}", dir.display()))?;
    Ok((dir, text))
}

/// The agent's debugger (REVIEW-2026-09 P3): "why is this layer where it
/// is" answered with the numbers the renderer actually uses at one moment
/// — the same `promo-timeline` functions the engine calls, so the answer
/// cannot disagree with the pixels. Per layer: whether it is visible and
/// why not, the resource it shows (swap-aware), the resolved transform and
/// the RECT on the canvas in pixels, opacity, rotation, tilt, viewport,
/// gain, and the keyframes bracketing the moment; per project: the timing
/// resolver's problems and validate's warnings. JSON, machine-first.
pub fn explain(args: &Value, root: Option<&Path>) -> Result<String, String> {
    let (dir, text) = open_existing(args, "project", root)?;
    let mut meta = ProjectMetadata::from_json(&text).map_err(|e| format!("decode: {e}"))?;
    // The project the renderer draws: musical values and attachments
    // resolved to the seconds it uses — on the beats a song's cached
    // analysis counts (explain reads; it never analyses).
    let grids = promo_timeline::BeatGrids::from_analyses(
        &promo_model::beat_cache::cached_analyses(&dir, &meta),
    )
    .with_words(&dir, &meta);
    let timing = promo_timeline::resolve_timing(&mut meta, &grids);
    let resolved = resolving_handles(&text, args);
    let args = &resolved;
    let settings = &meta.composition_settings;
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    let layers = meta.layers.as_deref().unwrap_or(&[]);
    let only = args.get("layer").and_then(Value::as_str);
    let time = args.get("time").and_then(Value::as_f64).unwrap_or_else(|| {
        // The composition's midpoint: never t=0, where fade-ins hide
        // everything — and the layers' own end when the file states no
        // duration, as a tool-written one does not.
        let stated = meta.video_duration;
        let duration = if stated > 0.0 {
            stated
        } else {
            promo_timeline::composition_duration(&meta)
        };
        duration / 2.0
    });
    if let Some(id) = only {
        if !layers.iter().any(|l| l.id == id) {
            return Err(format!("no layer `{id}` — promo_inspect lists the ids"));
        }
    }

    let mut docs = Vec::new();
    for layer in layers.iter().filter(|l| only.is_none_or(|id| l.id == id)) {
        let mut doc = layer_doc(layer, time, settings, resources, None, 0);
        // A caption revealed on a take's words: how its words matched.
        if let Some(found) = promo_timeline::speech_effects::reveal_match(&meta, &grids, &layer.id)
        {
            let mut reveal = json!({
                "sync": found.sync, "units": found.units, "matched": found.matched,
            });
            if let Some((a, b)) = found.span {
                reveal["words"] = json!(format!("words {a}\u{2013}{b}"));
            }
            if let Some(why) = found.error {
                reveal["error"] = json!(why);
            }
            doc["reveal"] = reveal;
        }
        docs.push(doc);
    }
    let timing_problems: Vec<String> = timing.problems.iter().map(|p| p.to_string()).collect();
    let out = json!({
        "time": time,
        "canvas": { "width": settings.canvas_width, "height": settings.canvas_height },
        "duration": meta.video_duration,
        "layers": docs,
        "timingProblems": timing_problems,
        "warnings": promo_timeline::validate::warnings(&meta),
    });
    serde_json::to_string_pretty(&out).map_err(|e| e.to_string())
}

/// A layer's musical times: field → `{"value", "seconds"}`, the value the
/// file's spec (or a derived start's rule name), the seconds resolution
/// wrote. Keyframes' under `keyframes[<id>].<field>`.
fn musical_times(layer: &promo_model::ProjectLayer) -> Value {
    let shown = |entry: &promo_model::TimeSpec| -> Value {
        match (&entry.spec, &entry.rule) {
            (Some(spec), _) => serde_json::from_str(spec).unwrap_or(Value::Null),
            (None, Some(rule)) => Value::String(rule.clone()),
            _ => Value::Null,
        }
    };
    let mut out = serde_json::Map::new();
    for (key, entry) in layer.time_specs.iter().flatten() {
        let seconds = promo_model::musical::layer_number(layer, key).unwrap_or(entry.seconds);
        let mut row = json!({ "value": shown(entry), "seconds": seconds });
        // A speech value says the word it landed on.
        if entry.speech().is_some() || entry.rule.as_deref() == Some("during") {
            row["clock"] = json!("speech");
            row["label"] = json!(entry.label);
        }
        out.insert(key.clone(), row);
    }
    for keyframe in &layer.keyframes {
        for (key, entry) in keyframe.time_specs.iter().flatten() {
            let seconds =
                promo_model::musical::keyframe_number(keyframe, key).unwrap_or(entry.seconds);
            let mut row = json!({ "value": shown(entry), "seconds": seconds });
            if entry.speech().is_some() {
                row["clock"] = json!("speech");
                row["label"] = json!(entry.label);
            }
            out.insert(format!("keyframes[{}].{key}", keyframe.id), row);
        }
    }
    Value::Object(out)
}

/// One layer at `time`, as the renderer resolves it — see [`explain`]. A
/// model or stage layer adds its camera, light and slots (review
/// 2026-09-27, P2-36: explain saw only 2D rectangles, and 3D is where the
/// agents' turns go), a stage layer its members, and a layer showing a
/// composition the composition's own layers at the moment it shows —
/// each with `onCanvas` mapped through its hosts when `to_canvas` (this
/// document's pixels onto the top canvas: x, y offset and x, y scale) is
/// given.
fn layer_doc(
    layer: &ProjectLayer,
    time: f64,
    settings: &promo_model::CompositionSettings,
    resources: &[ProjectResource],
    to_canvas: Option<[f64; 4]>,
    depth: usize,
) -> Value {
    let canvas = promo_model::Size::new(settings.canvas_width, settings.canvas_height);
    let local = promo_timeline::layer_local_time(layer, time);
    let end = layer.duration.map(|d| layer.start_time + d);
    let visible = promo_timeline::layer_is_visible(layer, time);
    let why_hidden = if visible {
        None
    } else if !layer.is_enabled {
        Some("disabled")
    } else if time < layer.start_time {
        Some("not started yet")
    } else {
        Some("already ended")
    };
    // The resource shown at this moment: the latest swap keyframe at or
    // before the local time, else the layer's own.
    let showing = layer
        .keyframes
        .iter()
        .filter(|k| k.time <= local && k.resource_id.is_some())
        .max_by(|a, b| a.time.total_cmp(&b.time))
        .and_then(|k| k.resource_id.clone())
        .or_else(|| layer.resource_id.clone());
    let resource = showing
        .as_ref()
        .and_then(|id| resources.iter().find(|r| &r.id == id));
    let tr = promo_timeline::layer_transform_along_paths(layer, time, settings, resources);
    // What the placement lays out: a picture's pixels, a composition's
    // canvas, and for a model the square its view is drawn into — the
    // sizes the engine places each with.
    let source = resource.and_then(|r| match r.kind {
        promo_model::ProjectResourceKind::Composition => r
            .composition
            .as_ref()
            .map(|c| promo_model::Size::new(c.canvas_width, c.canvas_height)),
        promo_model::ProjectResourceKind::Model => Some(promo_model::Size::new(1.0, 1.0)),
        _ => promo_timeline::layout::resource_source_size(r),
    });
    let framed = source.map(|size| {
        promo_timeline::framed_pixel_size(size, resource.and_then(|r| r.frame.as_ref()))
    });
    let rect = framed.map(|size| {
        let r = if layer.kind == ProjectLayerKind::Drawing {
            promo_timeline::drawing_rect(
                size,
                canvas,
                tr.zoom,
                tr.horizontal_shift,
                tr.vertical_shift,
            )
        } else {
            promo_timeline::media_rect(
                size,
                canvas,
                tr.zoom,
                tr.horizontal_shift,
                tr.vertical_shift,
            )
        };
        json!({ "x": r.x(), "y": r.y(), "width": r.width(), "height": r.height() })
    });
    let sorted: Vec<_> = {
        let mut k: Vec<_> = layer.keyframes.iter().collect();
        k.sort_by(|a, b| a.time.total_cmp(&b.time));
        k
    };
    let previous = sorted.iter().rev().find(|k| k.time <= local);
    let next = sorted.iter().find(|k| k.time > local);
    let brief = |k: &&promo_model::ProjectLayerKeyframe| json!({ "id": k.id, "time": k.time, "transitionDuration": k.transition_duration });
    let default_gain = resource.map(|r| r.effective_volume()).unwrap_or(1.0);
    let caption = if layer.kind == ProjectLayerKind::Caption {
        // What draws: the caption resource the layer shows wins over the
        // layer's own copy, as in every renderer.
        let home = resource.filter(|r| r.kind == promo_model::ProjectResourceKind::Caption);
        let text = home
            .and_then(|r| r.caption_text.clone())
            .or_else(|| layer.caption_text.clone());
        let style = home
            .and_then(|r| r.caption_style.clone())
            .or_else(|| layer.caption_style.clone());
        let mut doc = json!({
            "text": text,
            "placement": style.as_ref().and_then(|s| s.placement.clone()),
            "fontSize": style.as_ref().and_then(|s| s.font_size),
            "fontFamily": style.as_ref().and_then(|s| s.font_family),
            "weight": style.as_ref().and_then(|s| s.weight),
        });
        if let Some(home) = home {
            doc["styleLivesOn"] = json!(format!(
                "resource {} — promo_upsert_layer and updateLayer write there",
                home.id
            ));
        }
        Some(doc)
    } else {
        None
    };
    let mut doc = json!({
        "id": layer.id,
        "name": layer.name,
        "kind": serde_json::to_value(layer.kind).unwrap_or(Value::Null),
        "visible": visible,
        "whyHidden": why_hidden,
        "life": { "start": layer.start_time, "end": end },
        "localTime": local,
        "showing": showing,
        "source": framed.map(|s| json!({ "width": s.width(), "height": s.height(),
            "framed": resource.and_then(|r| r.frame.as_ref()).is_some() })),
        "transform": { "zoom": tr.zoom, "horizontalShift": tr.horizontal_shift,
                       "verticalShift": tr.vertical_shift },
        "rect": rect,
        "opacity": promo_timeline::layer_opacity(layer, time),
        "rotation": promo_timeline::layer_rotation(layer, time),
        "tilt": promo_timeline::layer_tilt_offset(layer, time).map(|(x, y)| json!([x, y])),
        "viewport": promo_timeline::layer_viewport(layer, time),
        "gain": promo_timeline::layer_gain(layer, local, default_gain),
        "build": resource
            .and_then(|r| r.drawing.as_ref())
            .filter(|d| d.is_build())
            .map(|d| build_now(d, layer, local)),
        "caption": caption,
        "keyframes": { "count": layer.keyframes.len(),
                       "previous": previous.map(brief), "next": next.map(brief) },
        "transitionIn": layer.transition_in.as_ref().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)),
        "transitionOut": layer.transition_out.as_ref().map(|t| serde_json::to_value(t).unwrap_or(Value::Null)),
        "fadeIn": layer.fade_in, "fadeOut": layer.fade_out,
        // Each time the file states musically, in both forms (only those):
        // `{"value": {"beats": 4}, "seconds": 1.832}` — and how many keys a
        // beat generator made.
        "times": musical_times(layer),
        "generated": layer.keyframes.iter().filter(|k| k
            .auto
            .as_deref()
            .is_some_and(promo_model::musical::is_generator_tag)).count(),
    });
    let on_canvas = |r: &Value| -> Option<[f64; 4]> {
        let (x, y) = (r["x"].as_f64()?, r["y"].as_f64()?);
        let (w, h) = (r["width"].as_f64()?, r["height"].as_f64()?);
        Some(match to_canvas {
            None => [x, y, w, h],
            Some([ox, oy, sx, sy]) => [ox + x * sx, oy + y * sy, w * sx, h * sy],
        })
    };
    let placed = doc["rect"]
        .is_object()
        .then(|| on_canvas(&doc["rect"]))
        .flatten();
    if let (Some(_), Some([x, y, w, h])) = (to_canvas, placed) {
        doc["onCanvas"] = json!({ "x": x, "y": y, "width": w, "height": h });
    }
    let three_d = matches!(
        layer.kind,
        ProjectLayerKind::Model | ProjectLayerKind::Stage
    ) || layer.stage.is_some();
    if three_d {
        doc["camera"] = camera_doc(layer, local);
        doc["light"] = light_doc(layer, local);
        if let Some(stage) = layer.stage.as_deref() {
            doc["stage"] = json!(stage);
        }
    }
    if let Some(r) = resource {
        if r.kind == promo_model::ProjectResourceKind::Model {
            doc["slots"] = slots_doc(r, resources);
        }
        if r.kind == promo_model::ProjectResourceKind::Composition {
            doc["inside"] = composition_doc(layer, r, time, settings, resources, placed, depth);
        }
    }
    if let Some(members) = layer.members.as_deref() {
        doc["members"] = Value::Array(
            members
                .iter()
                .map(|m| layer_doc(m, time, settings, resources, to_canvas, depth))
                .collect(),
        );
    }
    doc
}

/// The camera a model or stage layer looks through at its local time: the
/// same keyframe interpolation and defaults the engine reads, the distance
/// after its floor (the camera stops at 1.05 radii, where it would enter
/// the body — C11 measured that by hand), where it looks and the route it
/// is flying.
fn camera_doc(layer: &ProjectLayer, local: f64) -> Value {
    let scalar = |select: fn(&promo_model::ProjectLayerKeyframe) -> Option<f64>| {
        promo_timeline::interpolation::layer_interpolated_scalar(layer, local, select)
    };
    let camera = promo_model::Camera {
        yaw: scalar(|k| k.camera.as_ref().and_then(|c| c.yaw)),
        pitch: scalar(|k| k.camera.as_ref().and_then(|c| c.pitch)),
        roll: scalar(|k| k.camera.as_ref().and_then(|c| c.roll)),
        distance: scalar(|k| k.camera.as_ref().and_then(|c| c.distance)),
        fov: scalar(|k| k.camera.as_ref().and_then(|c| c.fov)),
        motion_path: None,
        target: None,
        framing: None,
    };
    let mut doc = json!({
        "yaw": camera.yaw(), "pitch": camera.pitch(), "roll": camera.roll(),
        "distance": camera.distance(), "fov": camera.fov(),
        "units": "distance in the model's bounds radii (a stage's: its deepest member's)",
    });
    if let Some(asked) = camera.distance.filter(|d| *d < 1.05) {
        doc["distanceNote"] = json!(format!(
            "asked {asked:.3}; the camera stops at 1.05 radii, where it would enter the body"
        ));
    }
    if let Some(asked) = camera.fov.filter(|f| !(5.0..=120.0).contains(f)) {
        doc["fovNote"] = json!(format!(
            "asked {asked:.1}°; the field of view is held to 5–120°"
        ));
    }
    let by_time = |a: &&promo_model::ProjectLayerKeyframe,
                   b: &&promo_model::ProjectLayerKeyframe| {
        a.time.total_cmp(&b.time)
    };
    if let Some(target) = layer
        .keyframes
        .iter()
        .filter(|k| k.time <= local + 1e-9 && k.camera.as_ref().is_some_and(|c| c.target.is_some()))
        .max_by(by_time)
        .and_then(|k| k.camera.as_ref()?.target.clone())
    {
        doc["target"] = serde_json::to_value(target).unwrap_or(Value::Null);
    }
    // A framing word (R2) sizes the subject: the engine solves the
    // distance from it, so the number above is not what draws.
    if let Some(word) = layer
        .keyframes
        .iter()
        .filter(|k| k.time <= local + 1e-9)
        .max_by(by_time)
        .and_then(|k| k.camera.as_ref()?.framing)
    {
        doc["framing"] = serde_json::to_value(word).unwrap_or(Value::Null);
        doc["distanceNote"] = json!(
            "solved by the engine from `framing` — the distance above is the stored one, \
             not what draws"
        );
    }
    if let Some(route) = layer
        .keyframes
        .iter()
        .filter(|k| k.time > local)
        .min_by(by_time)
        .and_then(|k| k.camera.as_ref()?.motion_path.as_ref())
    {
        doc["route"] = json!(route.path_resource_id);
    }
    if layer.stage.is_some() && layer.kind == ProjectLayerKind::Model {
        doc["note"] = json!(
            "a stage has one camera, its first member's; on any other member these yaw and \
             pitch TURN the model about its origin"
        );
    }
    doc
}

/// The key light at the layer's local time, with the model's defaults.
fn light_doc(layer: &ProjectLayer, local: f64) -> Value {
    let scalar = |select: fn(&promo_model::ProjectLayerKeyframe) -> Option<f64>| {
        promo_timeline::interpolation::layer_interpolated_scalar(layer, local, select)
    };
    let light = promo_model::Light {
        yaw: scalar(|k| k.light.and_then(|l| l.yaw)),
        pitch: scalar(|k| k.light.and_then(|l| l.pitch)),
        intensity: scalar(|k| k.light.and_then(|l| l.intensity)),
    };
    json!({ "yaw": light.yaw(), "pitch": light.pitch(), "intensity": light.intensity() })
}

/// What a model's slots are bound to: a colour, or the picture, video or
/// composition a slot shows or wears. Where each lands on the canvas is
/// measured by the renderer (`promo_cli::placement`), not guessed here.
fn slots_doc(model: &ProjectResource, resources: &[ProjectResource]) -> Value {
    let mut slots = serde_json::Map::new();
    for (slot, binding) in model.materials.iter().flatten() {
        let mut doc = serde_json::Map::new();
        if let Some(hex) = binding.color_hex() {
            doc.insert("colorHex".into(), json!(hex));
        }
        if let Some(id) = binding.resource_id() {
            doc.insert("shows".into(), json!(id));
            if let Some(r) = resources.iter().find(|r| r.id == id) {
                doc.insert(
                    "showsKind".into(),
                    serde_json::to_value(r.kind).unwrap_or(Value::Null),
                );
            }
        }
        if let promo_model::MaterialBinding::Surface(surface) = binding {
            if let Some(mode) = surface.mode.as_ref() {
                doc.insert(
                    "mode".into(),
                    serde_json::to_value(mode).unwrap_or(Value::Null),
                );
            }
        }
        slots.insert(slot.clone(), Value::Object(doc));
    }
    Value::Object(slots)
}

/// The composition a layer shows, at the moment it shows it: its clock is
/// the layer's material time (the transport's, trims and speed included),
/// its canvas its own, and its layers explained on that canvas — mapped
/// onto the top canvas through `host_rect` when the host was placed.
fn composition_doc(
    host: &ProjectLayer,
    composition: &ProjectResource,
    time: f64,
    settings: &promo_model::CompositionSettings,
    resources: &[ProjectResource],
    host_rect: Option<[f64; 4]>,
    depth: usize,
) -> Value {
    let Some(inner) = composition.composition.as_ref() else {
        return Value::Null;
    };
    if depth + 1 >= promo_model::nesting::MAX_DEPTH {
        return json!({ "composition": composition.id, "note": "nested deeper than explain follows" });
    }
    let material = promo_timeline::transport::material_time(
        host,
        promo_timeline::layer_local_time(host, time),
    );
    let view = promo_timeline::resource_for_cut(composition, host.media_cut_id.as_deref());
    let Some(inner_time) = promo_timeline::source_time_for_layer(&view, material, host.beyond_end)
    else {
        return json!({ "composition": composition.id,
                       "note": "the layer has outlived its composition and draws nothing (beyondEnd)" });
    };
    let mut nested = settings.clone();
    nested.canvas_width = inner.canvas_width;
    nested.canvas_height = inner.canvas_height;
    let to_canvas = host_rect.map(|[x, y, w, h]| {
        [
            x,
            y,
            w / inner.canvas_width.max(1.0),
            h / inner.canvas_height.max(1.0),
        ]
    });
    json!({
        "composition": composition.id,
        "time": inner_time,
        "canvas": { "width": inner.canvas_width, "height": inner.canvas_height },
        "note": "rects are on this composition's canvas; onCanvas maps them through the host \
                 (rotation and tilt of the host not applied)",
        "layers": inner
            .layers
            .iter()
            .map(|l| layer_doc(l, inner_time, &nested, resources, to_canvas, depth + 1))
            .collect::<Vec<_>>(),
    })
}

/// "What changed since I last looked" in the format's own terms: two
/// projects (or a project and another's metadata.json) compared by
/// entity — settings by key, resources and layers by id, keyframes by id —
/// as plain lines an agent can act on. The other author's turn, made
/// legible.
pub fn diff(args: &Value, root: Option<&Path>) -> Result<String, String> {
    let (_, before_text) = open_existing(args, "against", root)?;
    let (_, after_text) = open_existing(args, "project", root)?;
    let before: Value = serde_json::from_str(&before_text).map_err(|e| e.to_string())?;
    let after: Value = serde_json::from_str(&after_text).map_err(|e| e.to_string())?;
    let mut lines = Vec::new();

    let show = |v: &Value| {
        let text = v.to_string();
        if text.len() > 60 {
            format!("{}…", &text[..57])
        } else {
            text
        }
    };
    // Settings, key by key.
    let (bs, as_) = (
        before
            .get("compositionSettings")
            .cloned()
            .unwrap_or(json!({})),
        after
            .get("compositionSettings")
            .cloned()
            .unwrap_or(json!({})),
    );
    if let (Some(b), Some(a)) = (bs.as_object(), as_.as_object()) {
        let mut keys: Vec<&String> = b.keys().chain(a.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            match (b.get(key), a.get(key)) {
                (Some(x), Some(y)) if x != y => {
                    lines.push(format!("settings.{key}: {} → {}", show(x), show(y)))
                }
                (None, Some(y)) => lines.push(format!("settings.{key}: added {}", show(y))),
                (Some(x), None) => lines.push(format!("settings.{key}: removed (was {})", show(x))),
                _ => {}
            }
        }
    }
    for (family, singular) in [("resources", "resource"), ("layers", "layer")] {
        let by_id = |doc: &Value| -> Vec<(String, Value)> {
            doc.get(family)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|i| {
                            (
                                i.get("id")
                                    .and_then(Value::as_str)
                                    .unwrap_or("?")
                                    .to_string(),
                                i.clone(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let (b, a) = (by_id(&before), by_id(&after));
        for (id, item) in &a {
            match b.iter().find(|(bid, _)| bid == id) {
                None => lines.push(format!(
                    "{singular} {id}: added ({})",
                    item.get("name")
                        .or(item.get("displayName"))
                        .and_then(Value::as_str)
                        .unwrap_or("unnamed")
                )),
                Some((_, old)) if old != item => {
                    if let (Some(o), Some(n)) = (old.as_object(), item.as_object()) {
                        let mut keys: Vec<&String> = o.keys().chain(n.keys()).collect();
                        keys.sort();
                        keys.dedup();
                        for key in keys {
                            if key == "keyframes" {
                                let ids = |v: Option<&Value>| -> Vec<String> {
                                    v.and_then(Value::as_array)
                                        .map(|ks| {
                                            ks.iter()
                                                .filter_map(|k| k.get("id").and_then(Value::as_str))
                                                .map(str::to_string)
                                                .collect()
                                        })
                                        .unwrap_or_default()
                                };
                                let (oi, ni) = (ids(o.get(key)), ids(n.get(key)));
                                for k in ni.iter().filter(|k| !oi.contains(k)) {
                                    lines.push(format!("{singular} {id}: keyframe {k} added"));
                                }
                                for k in oi.iter().filter(|k| !ni.contains(k)) {
                                    lines.push(format!("{singular} {id}: keyframe {k} removed"));
                                }
                                if oi == ni && o.get(key) != n.get(key) {
                                    lines.push(format!("{singular} {id}: keyframes changed"));
                                }
                                continue;
                            }
                            match (o.get(key), n.get(key)) {
                                (Some(x), Some(y)) if x != y => lines.push(format!(
                                    "{singular} {id}.{key}: {} → {}",
                                    show(x),
                                    show(y)
                                )),
                                (None, Some(y)) => {
                                    lines.push(format!("{singular} {id}.{key}: added {}", show(y)))
                                }
                                (Some(x), None) => lines.push(format!(
                                    "{singular} {id}.{key}: removed (was {})",
                                    show(x)
                                )),
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for (id, item) in &b {
            if !a.iter().any(|(aid, _)| aid == id) {
                lines.push(format!(
                    "{singular} {id}: removed ({})",
                    item.get("name")
                        .or(item.get("displayName"))
                        .and_then(Value::as_str)
                        .unwrap_or("unnamed")
                ));
            }
        }
    }
    for key in ["name", "trimEnd", "videoDuration", "updatedAt"] {
        if before.get(key) != after.get(key) {
            lines.push(format!(
                "{key}: {} → {}",
                show(before.get(key).unwrap_or(&Value::Null)),
                show(after.get(key).unwrap_or(&Value::Null))
            ));
        }
    }
    if lines.is_empty() {
        return Ok("no differences".into());
    }
    Ok(format!(
        "{} difference(s):\n  {}",
        lines.len(),
        lines.join("\n  ")
    ))
}

fn copy_into_resources(project: &Path, source: &Path) -> Result<String, String> {
    if !source.exists() {
        return Err(format!("file {} does not exist", source.display()));
    }
    let resources = project.join("Resources");
    std::fs::create_dir_all(&resources).map_err(|e| e.to_string())?;
    let base = source
        .file_name()
        .ok_or("`file` must name a file")?
        .to_string_lossy()
        .into_owned();
    let mut target = resources.join(&base);
    if target.exists() {
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let fresh = match source.extension() {
            Some(ext) => format!("{stem}-{}.{}", &mint()[..8], ext.to_string_lossy()),
            None => format!("{stem}-{}", &mint()[..8]),
        };
        target = resources.join(&fresh);
    }
    std::fs::copy(source, &target).map_err(|e| format!("copy: {e}"))?;
    Ok(target.file_name().unwrap().to_string_lossy().into_owned())
}

fn is_svg(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

/// Copies an SVG into `Resources/` exactly as it is and imports it
/// (promo-svg): the guards, its size, and its text as outlines in
/// `Resources/.svg/`. Answers the vector resource record and a note of
/// what the import noticed. A refused file copies nothing.
pub(crate) fn vector_record(
    dir: &Path,
    source: &Path,
    id: &str,
    name: Option<&str>,
) -> Result<(Value, String), String> {
    if !source.exists() {
        return Err(format!("file {} does not exist", source.display()));
    }
    // The guards first, from the source: a refused file never lands.
    let bytes = std::fs::read(source).map_err(|e| format!("{}: {e}", source.display()))?;
    promo_svg::Picture::parse(
        &bytes,
        &promo_svg::Context {
            file_dir: dir.join("Resources"),
            project_root: dir.to_path_buf(),
        },
    )
    .map_err(|e| format!("{}: {e}", source.display()))?;
    let filename = copy_into_resources(dir, source)?;
    let installed = match promo_svg::install(&dir.join("Resources"), &filename) {
        Ok(installed) => installed,
        Err(why) => {
            let _ = std::fs::remove_file(dir.join("Resources").join(&filename));
            return Err(why);
        }
    };
    let mut record = json!({
        "id": id, "kind": "vector", "filename": filename,
        "displayName": name.map(str::to_string).unwrap_or_else(|| {
            source.file_stem().unwrap_or_default().to_string_lossy().into_owned()
        }),
        "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": []
    });
    promo_svg::apply_install(&mut record, &installed);
    let mut note = format!(
        ", vector resource {id} ({filename}, {}x{})",
        installed["pixelWidth"], installed["pixelHeight"]
    );
    if installed["svg"].get("outlines").is_some() {
        note.push_str(", its text kept as outlines");
    }
    for font in installed["missingFonts"].as_array().into_iter().flatten() {
        note.push_str(&format!(
            "; the font {font} is not on this machine — that text is in a fallback face"
        ));
    }
    for href in installed["refused"].as_array().into_iter().flatten() {
        note.push_str(&format!(
            "; refused {} — that part draws nothing",
            href.as_str().unwrap_or_default()
        ));
    }
    Ok((record, note))
}

/// `promo resource add`: copies a file into `Resources/` and declares it —
/// an SVG as a vector resource (imported: guards, size, text outlines), a
/// picture, a clip or a sound measured by `probe`. Args: `project`, `file`, and
/// optionally `resourceId` and `name`. Answers what was added.
pub fn add_resource(args: &Value, root: Option<&Path>, probe: Probe) -> Result<String, String> {
    let dir = PathBuf::from(required_str(args, "project")?);
    let dir = std::fs::canonicalize(&dir).map_err(|e| format!("project: {e}"))?;
    if let Some(root) = root {
        let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
        if !dir.starts_with(&root) {
            return Err(format!(
                "project is outside the served root {}",
                root.display()
            ));
        }
    }
    let meta_path = dir.join("metadata.json");
    let text = std::fs::read_to_string(&meta_path)
        .map_err(|_| format!("no metadata.json in {} — promo_init first", dir.display()))?;
    editable(&text, &dir)?;
    let mut meta = ProjectMetadata::from_json(&text).map_err(|e| format!("decode: {e}"))?;
    let source = PathBuf::from(required_str(args, "file")?);
    let id = args
        .get("resourceId")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(mint);
    if meta.resources.iter().flatten().any(|r| r.id == id) {
        return Err(format!("a resource \"{id}\" already exists"));
    }
    let name = args.get("name").and_then(Value::as_str);
    let (record, note) = if is_svg(&source) {
        vector_record(&dir, &source, &id, name)?
    } else {
        if !source.exists() {
            return Err(format!("file {} does not exist", source.display()));
        }
        let ext = source
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let video = matches!(ext.as_str(), "mp4" | "mov" | "m4v");
        let picture = matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "heic" | "gif" | "tiff" | "bmp"
        );
        // A take or a song: measured here, so nobody probes it for the
        // entry (issue #39).
        let audio = matches!(
            ext.as_str(),
            "wav" | "mp3" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "caf" | "aif" | "aiff"
        );
        if !video && !picture && !audio {
            return Err(format!(
                "{}: add takes an SVG, a picture, a clip or a sound",
                source.display()
            ));
        }
        if audio {
            let seconds = probe(&source, true)
                .duration
                .filter(|d| *d > 0.0)
                .ok_or_else(|| format!("{}: its length could not be measured", source.display()))?;
            let filename = copy_into_resources(&dir, &source)?;
            let record = json!({
                "id": id, "kind": "audio", "filename": filename,
                "displayName": name.map(str::to_string).unwrap_or_else(|| {
                    source.file_stem().unwrap_or_default().to_string_lossy().into_owned()
                }),
                "addedAt": 0, "duration": seconds, "imageCuts": [], "disabledAudioTrackIndices": []
            });
            let resource: ProjectResource = serde_json::from_value(record)
                .map_err(|e| format!("resource template rejected by the format: {e}"))?;
            meta.resources.get_or_insert_with(Vec::new).push(resource);
            write_metadata(&meta, &meta_path)?;
            return Ok(format!(
                "added, resource {id} ({filename}, {seconds:.3} s) — play it with an audio layer \
                 whose resourceID is {id} and \"durationRule\": {{\"kind\": \"fitContent\"}}"
            ));
        }
        let info = probe(&source, video);
        let filename = stage_into_resources(&dir, &source, &info)?;
        let mut record = json!({
            "id": id, "kind": if video { "video" } else { "image" }, "filename": filename,
            "displayName": name.map(str::to_string).unwrap_or_else(|| {
                source.file_stem().unwrap_or_default().to_string_lossy().into_owned()
            }),
            "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": []
        });
        if let Some((w, h)) = info.pixels {
            let (kw, kh) = if video {
                ("videoNaturalWidth", "videoNaturalHeight")
            } else {
                ("pixelWidth", "pixelHeight")
            };
            record[kw] = json!(w);
            record[kh] = json!(h);
        }
        if video {
            let seconds = info
                .duration
                .ok_or_else(|| format!("no duration for {}", source.display()))?;
            record["duration"] = json!(seconds);
            record["trimStart"] = json!(0);
            record["trimEnd"] = json!(seconds);
        }
        let note = format!(", resource {id} ({filename})");
        (record, note)
    };
    let resource: ProjectResource = serde_json::from_value(record)
        .map_err(|e| format!("resource template rejected by the format: {e}"))?;
    meta.resources.get_or_insert_with(Vec::new).push(resource);
    write_metadata(&meta, &meta_path)?;
    Ok(format!(
        "added{} — show it with promo_upsert_layer {{kind: image}} or a layer's resourceID",
        note
    ))
}

/// Stages a source into `Resources/`: the host's normalised picture when it
/// made one (upright sRGB PNG), the file exactly as it arrived otherwise.
pub(crate) fn stage_into_resources(
    project: &Path,
    source: &Path,
    info: &MediaInfo,
) -> Result<String, String> {
    let Some(png) = info.normalized.as_ref() else {
        return copy_into_resources(project, source);
    };
    let resources = project.join("Resources");
    std::fs::create_dir_all(&resources).map_err(|e| e.to_string())?;
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let mut target = resources.join(format!("{stem}.png"));
    if target.exists() {
        target = resources.join(format!("{stem}-{}.png", &mint()[..8]));
    }
    std::fs::write(&target, png).map_err(|e| format!("write: {e}"))?;
    Ok(target.file_name().unwrap().to_string_lossy().into_owned())
}

/// Every write these tools make goes through here, and the reader stamp is
/// COMPUTED on the way out.
///
/// It used to be a literal 18 in two writers, written the day they were
/// written and never moved; the ladder is at 42 now. Computing it here
/// means a scaffolded project is stamped by what it actually uses, at
/// every step, and no writer has to remember.
/// A project this build may EDIT. `minReaderVersion` is the format's own
/// gate: a file declaring more than this build reads was written by a
/// newer build, whose fields an edit here could contradict — the app
/// refuses it the same way. Reading, rendering, validating and explaining
/// stay open (review 2026-09-27, P3-44).
fn editable(text: &str, dir: &Path) -> Result<(), String> {
    let declared = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| v.get("minReaderVersion").and_then(Value::as_i64));
    match declared {
        Some(version) if version > promo_model::READER_VERSION => Err(format!(
            "{} needs a newer promo to edit: it declares \"minReaderVersion\": {version}, \
             and this build edits up to {} — update promo. Rendering, validating and \
             inspecting it still work.",
            dir.display(),
            promo_model::READER_VERSION
        )),
        _ => Ok(()),
    }
}

/// Writes a project's metadata the way every authoring tool does: stamped,
/// keeping what the file held unread.
pub fn write_metadata(meta: &ProjectMetadata, path: &Path) -> Result<(), String> {
    let mut stamped = meta.clone();
    stamped.min_reader_version = Some(stamped.minimum_reader_version());
    let mut json = stamped.to_json().map_err(|e| e.to_string())?;
    // The file this replaces keeps what the format does not read, at any
    // depth — a key a newer build wrote inside a placement or a camera
    // survives this tool's write (review 2026-09-27, P3-44).
    if let Some(previous) = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        let mut value: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        let kept = promo_model::unread::keep_unread(&mut value, &previous);
        // ...and the stamp keeps a reader that would drop it out (rung 48).
        let raised = promo_model::unread::floor_stamp(&mut value, &previous);
        if kept || raised {
            json = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(path, json).map_err(|e| format!("write: {e}"))
}

/// For a path that need not exist yet: the nearest existing ancestor must
/// be inside the root.
pub(crate) fn fence_new_path(path: &Path, root: Option<&Path>) -> Result<(), String> {
    let Some(root) = root else { return Ok(()) };
    let root = std::fs::canonicalize(root).map_err(|e| format!("--root: {e}"))?;
    let mut probe = path.to_path_buf();
    while !probe.exists() {
        probe = match probe.parent() {
            Some(parent) => parent.to_path_buf(),
            None => return Err("project path has no existing ancestor".into()),
        };
    }
    let anchored = std::fs::canonicalize(&probe).map_err(|e| e.to_string())?;
    if anchored.starts_with(&root) {
        Ok(())
    } else {
        Err(format!(
            "project is outside the served root {}",
            root.display()
        ))
    }
}

/// A drawing build on a layer at a local time, for explain: the last step
/// that has begun, and what each shape is doing — the step in force and
/// the shapes showing.
fn build_now(
    doc: &promo_model::DrawingDocument,
    layer: &promo_model::ProjectLayer,
    local: f64,
) -> Value {
    use promo_model::build::Presence;
    let set = |n: &str| promo_model::build::anchor_seconds(layer.anchors.as_ref(), n);
    let times = doc.build_times(&set);
    let step = times.steps.iter().rposition(|t| *t <= local);
    let mut showing = Vec::new();
    let mut arriving = Vec::new();
    let mut leaving = Vec::new();
    for (shape, state) in doc.shapes.iter().zip(doc.presence_at(&times, local)) {
        match state {
            Presence::Full => showing.push(json!(shape.id)),
            Presence::Arriving { progress, .. } => {
                arriving.push(json!({ "shape": shape.id, "progress": progress }));
            }
            Presence::Leaving { progress, .. } => {
                leaving.push(json!({ "shape": shape.id, "progress": progress }));
            }
            Presence::Absent => {}
        }
    }
    json!({
        "step": step.map(|k| k + 1),
        "steps": times.steps.len(),
        "anchors": times.anchors.iter().map(|(n, t)| json!({ "name": n, "at": t })).collect::<Vec<_>>(),
        "length": times.length,
        "showing": showing,
        "arriving": arriving,
        "leaving": leaving,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A headless edit keeps what it does not read, at any depth: a key a
    /// newer build wrote inside a keyframe's placement is still in the file
    /// after promo_apply renamed the layer (review 2026-09-27, P3-44).
    #[test]
    fn a_tool_write_keeps_an_unread_key_deep_in_the_file() {
        let dir = std::env::temp_dir().join(format!("author-lossless-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"n","createdAt":0,"state":"recorded","trimStart":0,
               "trimEnd":4,"videoDuration":4,"subtitles":[],"compositionSettings":{},
               "resources":[],"layers":[
               {"id":"card","name":"Card","sortIndex":0,"kind":"image","isEnabled":true,
                "startTime":0,"duration":4,"keyframes":[{"id":"k","time":0,
                "transitionDuration":0.5,"placement":{"anchor":"center","future":7}}]}]}"#,
        )
        .unwrap();
        let answer = apply(
            &serde_json::json!({"project": dir.display().to_string(), "commands": [
                {"kind": "renameLayer", "layerID": "card", "name": "Hero"}]}),
            None,
        )
        .expect("applies");
        assert!(answer.contains("renameLayer"), "{answer}");
        let saved: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap())
                .unwrap();
        assert_eq!(saved["layers"][0]["name"], "Hero");
        assert_eq!(saved["layers"][0]["keyframes"][0]["placement"]["future"], 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file declaring a newer reader than this build is not this build's
    /// to edit: every editing tool refuses it and leaves it as it was.
    #[test]
    fn a_file_for_a_newer_reader_is_refused_for_editing() {
        let dir = std::env::temp_dir().join(format!("author-newer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = format!(
            r#"{{"id":"P","name":"n","createdAt":0,"state":"recorded","trimStart":0,
               "trimEnd":4,"videoDuration":4,"subtitles":[],"compositionSettings":{{}},
               "minReaderVersion":{},"resources":[],"layers":[
               {{"id":"card","name":"Card","sortIndex":0,"kind":"image","isEnabled":true,
                "startTime":0,"duration":4,"keyframes":[]}}]}}"#,
            promo_model::READER_VERSION + 1
        );
        std::fs::write(dir.join("metadata.json"), &text).unwrap();
        let project = dir.display().to_string();
        let refused = apply(
            &serde_json::json!({"project": project, "commands": [
                {"kind": "renameLayer", "layerID": "card", "name": "Hero"}]}),
            None,
        )
        .expect_err("a newer file is refused");
        assert!(refused.contains("needs a newer promo"), "{refused}");
        let refused = upsert_keyframe(
            &serde_json::json!({"project": project, "layer": "card", "time": 1}),
            None,
        )
        .expect_err("a newer file is refused");
        assert!(refused.contains("needs a newer promo"), "{refused}");
        assert_eq!(
            std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
            text
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// After the app has saved a project, its ids are minted UUIDs and the
    /// author's spellings sit under `handles`. A tool still takes the
    /// spelling. The app's MCPServerTests pin the same case.
    /// promo_apply's commands name their targets `layerID` / `keyframeID`;
    /// an adopted project's author names must work there too, and in
    /// promo_explain. Both resolvers missed these until 2026-09-27.
    #[test]
    fn apply_and_explain_take_the_authors_names_on_a_minted_project() {
        let dir = std::env::temp_dir().join(format!("author-apply-handles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let deck = "7B1C6C4E-1F8A-5C1C-9E2B-2D6F3A4B5C6D";
        let words = "8C2D7D5F-2A9B-5D2D-8F3C-3E7A4B5C6D7E";
        std::fs::write(
            dir.join("metadata.json"),
            format!(
                r#"{{"id":"P","name":"n","createdAt":0,"state":"recorded","trimStart":0,
                "trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":1280,"canvasHeight":720}},
                "resources":[],"layers":[
                {{"id":"{deck}","name":"Deck","sortIndex":0,"kind":"background","isEnabled":true,
                  "startTime":0,"duration":4,"keyframes":[]}},
                {{"id":"{words}","name":"Words","sortIndex":1,"kind":"caption","isEnabled":true,
                  "startTime":0,"duration":4,"captionText":"hi","keyframes":[]}}],
                "handles":{{"{deck}":"deck","{words}":"words"}}}}"#
            ),
        )
        .unwrap();
        let project = dir.display().to_string();
        let answer = apply(
            &serde_json::json!({"project": project, "commands": [
                {"kind": "deleteLayer", "layerID": "words"},
                {"kind": "upsertKeyframe", "layerID": "deck",
                 "keyframe": {"id": "k1", "time": 1, "transitionDuration": 0}}
            ]}),
            None,
        )
        .unwrap();
        assert!(answer.contains("2 command(s)"), "{answer}");
        let meta = ProjectMetadata::from_json(
            &std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
        )
        .unwrap();
        let layers = meta.layers.clone().unwrap();
        assert_eq!(layers.len(), 1, "\"words\" named the caption it deleted");
        assert_eq!(layers[0].id, deck, "the minted id stays");
        assert!(
            layers[0].keyframes.iter().any(|k| k.id == "k1"),
            "\"deck\" took the keyframe"
        );
        let explained = explain(
            &serde_json::json!({"project": project, "layer": "deck", "time": 1.0}),
            None,
        )
        .unwrap();
        assert!(
            explained.contains(deck) || explained.contains("Deck"),
            "{explained}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A project with the corpus logo and text imported as vectors.
    fn vector_project(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("author-svg-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let resources = dir.join("Resources");
        std::fs::create_dir_all(&resources).unwrap();
        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../promo-svg/tests/corpus");
        let mut records = Vec::new();
        for (id, name) in [("LOGO", "logo.svg"), ("WORDS", "text.svg")] {
            std::fs::copy(corpus.join(name), resources.join(name)).unwrap();
            let installed = promo_svg::install(&resources, name).unwrap();
            let mut record = json!({"id": id, "kind": "image", "filename": name,
                "displayName": name, "addedAt": 0, "imageCuts": [],
                "disabledAudioTrackIndices": []});
            promo_svg::apply_install(&mut record, &installed);
            records.push(record);
        }
        let meta = json!({"id": "P", "name": "n", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 4, "videoDuration": 4, "subtitles": [],
            "compositionSettings": {"canvasWidth": 640, "canvasHeight": 360},
            "resources": records, "layers": []});
        std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
        dir
    }

    fn block_of(dir: &Path, id: &str) -> promo_model::vector::VectorBlock {
        let meta = ProjectMetadata::from_json(
            &std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
        )
        .unwrap();
        let resource = meta
            .resources
            .unwrap()
            .into_iter()
            .find(|r| r.id == id)
            .unwrap();
        promo_model::vector::block(&resource).unwrap()
    }

    /// promo_apply edits an SVG's elements as merge patches over their
    /// overrides, refuses what an element's tier does not allow with the
    /// list's reason, and resets them — the file itself untouched.
    #[test]
    fn svg_overrides_through_apply() {
        let dir = vector_project("apply");
        let project = dir.display().to_string();
        let run = |commands: Value| apply(&json!({"project": project, "commands": commands}), None);
        run(
            json!([{"kind": "setVectorOverride", "resourceID": "LOGO", "node": "glyph",
            "patch": {"fill": "FF0000"}}]),
        )
        .unwrap();
        run(
            json!([{"kind": "setVectorOverride", "resourceID": "LOGO", "node": "glyph",
            "patch": {"opacity": 0.5, "transform": {"rotate": 10.0}}}]),
        )
        .unwrap();
        let block = block_of(&dir, "LOGO");
        assert_eq!(block.overrides.len(), 1);
        assert_eq!(block.overrides[0].fill.as_deref(), Some("FF0000"));
        assert_eq!(block.overrides[0].opacity, Some(0.5));
        // null takes a key back to the file's.
        run(
            json!([{"kind": "setVectorOverride", "resourceID": "LOGO", "node": "glyph",
            "patch": {"fill": null}}]),
        )
        .unwrap();
        assert_eq!(block_of(&dir, "LOGO").overrides[0].fill, None);
        // Out of tier: refused with the element's reason, nothing applied.
        let before = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        let err = run(
            json!([{"kind": "setVectorOverride", "resourceID": "LOGO", "node": "badge",
            "patch": {"fill": "00FF00"}}]),
        )
        .unwrap_err();
        assert!(
            err.contains("nothing applied") && err.contains("takes no paint"),
            "{err}"
        );
        let err = run(json!([{"kind": "setVectorOverride", "resourceID": "LOGO",
            "node": "nowhere", "patch": {"opacity": 1.0}}]))
        .unwrap_err();
        assert!(err.contains("no element \"nowhere\""), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
            before
        );
        // Reset one, then all; the file never changed.
        run(
            json!([{"kind": "setVectorOverride", "resourceID": "LOGO", "node": "badge/rect[0]",
            "patch": {"fillStops": ["000000", "FFFFFF"]}}]),
        )
        .unwrap();
        run(json!([{"kind": "resetVectorOverride", "resourceID": "LOGO", "node": "glyph"}]))
            .unwrap();
        assert_eq!(block_of(&dir, "LOGO").overrides.len(), 1);
        run(json!([{"kind": "resetVectorOverride", "resourceID": "LOGO"}])).unwrap();
        assert!(block_of(&dir, "LOGO").overrides.is_empty());
        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../promo-svg/tests/corpus");
        assert_eq!(
            std::fs::read(dir.join("Resources/logo.svg")).unwrap(),
            std::fs::read(corpus.join("logo.svg")).unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// promo_apply makes an SVG's plain shapes a drawing (slice 5): the
    /// drawing resource on the picture's frame, the elements hidden in the
    /// SVG, a drawing layer right above with the image layer's layout in
    /// the drawing's numbers — and a refusal, or a keyed element, applies
    /// nothing.
    #[test]
    fn svg_make_editable_shapes_through_apply() {
        let dir = vector_project("editable");
        let mut meta: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap())
                .unwrap();
        meta["layers"] = json!([
            {"id": "BG", "name": "Ground", "sortIndex": 0, "kind": "background",
             "isEnabled": true, "startTime": 0, "keyframes": []},
            {"id": "LG", "name": "Logo", "sortIndex": 1, "kind": "image", "isEnabled": true,
             "startTime": 1, "duration": 3, "resourceID": "LOGO",
             "keyframes": [
                {"id": "A", "time": 0, "transitionDuration": 0,
                 "placement": {"height": 120}},
                {"id": "B", "time": 2, "transitionDuration": 1, "easing": "easeOut",
                 "placement": {"height": 200, "anchor": "bottomRight"}}]},
            {"id": "TOP", "name": "Top", "sortIndex": 2, "kind": "caption", "isEnabled": true,
             "startTime": 0, "duration": 4, "captionText": "x", "keyframes": []}
        ]);
        std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
        let project = dir.display().to_string();
        let run = |commands: Value| apply(&json!({"project": project, "commands": commands}), None);
        // Refused: a gradient; nothing applied.
        let before = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        let err = run(json!([{"kind": "makeEditableShapes", "resourceID": "LOGO",
            "nodes": ["badge"], "layerID": "LG"}]))
        .unwrap_err();
        assert!(
            err.contains("a gradient fill") && err.contains("nothing applied"),
            "{err}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
            before
        );
        if let Err(e) = run(json!([{"kind": "makeEditableShapes", "resourceID": "LOGO",
            "nodes": ["wordmark"], "layerID": "LG", "drawingID": "WORD",
            "newLayerID": "WL", "name": "Wordmark"}]))
        {
            // The check draws on the GPU; without one it says so.
            assert!(e.contains("no GPU"), "{e}");
            return;
        }
        let meta = ProjectMetadata::from_json(
            &std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
        )
        .unwrap();
        let resources = meta.resources.as_ref().unwrap();
        let drawing = resources.iter().find(|r| r.id == "WORD").unwrap();
        assert_eq!(drawing.display_name, "Wordmark");
        let shapes = &drawing.drawing.as_ref().unwrap().shapes;
        assert_eq!(shapes.len(), 6, "the frame and five letters");
        assert_eq!(shapes[0].points[1], promo_model::Point(240.0, 80.0));
        let block = block_of(&dir, "LOGO");
        assert_eq!(block.overrides.len(), 1);
        assert_eq!(block.overrides[0].node, "wordmark");
        assert_eq!(block.overrides[0].visible, Some(false));
        let layers = meta.layers.as_ref().unwrap();
        let order: Vec<&str> = {
            let mut l: Vec<&promo_model::ProjectLayer> = layers.iter().collect();
            l.sort_by_key(|l| l.sort_index);
            l.iter().map(|l| l.id.as_str()).collect()
        };
        assert_eq!(
            order,
            ["BG", "LG", "WL", "TOP"],
            "right above the SVG's layer"
        );
        let wl = layers.iter().find(|l| l.id == "WL").unwrap();
        assert_eq!(wl.kind, promo_model::ProjectLayerKind::Drawing);
        assert_eq!(wl.resource_id.as_deref(), Some("WORD"));
        assert_eq!((wl.start_time, wl.duration), (1.0, Some(3.0)));
        assert!(wl
            .keyframes
            .iter()
            .all(|k| k.placement.is_none() && k.zoom.is_some()));
        assert_eq!(wl.keyframes[1].easing, layers[1].keyframes[1].easing);
        // A keyed element is refused: its keys would not carry.
        run(
            json!([{"kind": "setVectorNodeKey", "layerID": "LG", "node": "glyph", "time": 0,
            "patch": {"opacity": 0.5}}]),
        )
        .unwrap();
        let err = run(json!([{"kind": "makeEditableShapes", "resourceID": "LOGO",
            "nodes": ["glyph"], "layerID": "LG"}]))
        .unwrap_err();
        assert!(err.contains("keys \"glyph\""), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// promo_apply keys an SVG's elements on a layer (slice 3): a key at a
    /// time makes or joins a keyframe there, merges like an override,
    /// refuses what the element's tier does not allow in the override's
    /// words (and `order`), resolves an author's name, works inside a
    /// composition, and comes off again — the keyframe with it.
    #[test]
    fn svg_node_keys_through_apply() {
        let dir = vector_project("keys");
        let mut meta: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("metadata.json")).unwrap())
                .unwrap();
        meta["layers"] = json!([
            {"id": "LG", "name": "Logo", "sortIndex": 1, "kind": "image", "isEnabled": true,
             "startTime": 1, "duration": 3, "resourceID": "LOGO",
             "keyframes": [{"id": "Z", "time": 0, "transitionDuration": 0, "zoom": 0.5}]},
            {"id": "BG", "name": "Ground", "sortIndex": 0, "kind": "background",
             "isEnabled": true, "startTime": 0, "keyframes": []}
        ]);
        meta["resources"].as_array_mut().unwrap().push(json!({
            "id": "SCENE", "kind": "composition", "filename": "", "displayName": "Scene",
            "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
            "composition": {"canvasWidth": 320, "canvasHeight": 180, "duration": 2,
                "layers": [{"id": "IN", "name": "Inner", "sortIndex": 0, "kind": "image",
                    "isEnabled": true, "startTime": 0, "duration": 2, "resourceID": "LOGO",
                    "keyframes": []}]}}));
        std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
        let project = dir.display().to_string();
        let run = |commands: Value| apply(&json!({"project": project, "commands": commands}), None);
        let keyframes = |layer: &str| -> Vec<promo_model::ProjectLayerKeyframe> {
            let meta = ProjectMetadata::from_json(
                &std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
            )
            .unwrap();
            promo_model::nesting::all_layers(&meta)
                .into_iter()
                .find(|l| l.id == layer)
                .unwrap()
                .keyframes
                .clone()
        };
        // A pop: from nothing at 0.2 s, joined onto the zoom keyframe at 0,
        // to full size by 1 s with an ease-out.
        run(json!([
            {"kind": "setVectorNodeKey", "layerID": "LG", "node": "badge", "time": 0,
             "patch": {"opacity": 0, "transform": {"scale": 0.6}}},
            {"kind": "setVectorNodeKey", "layerID": "LG", "node": "badge", "time": 1,
             "transitionDuration": 0.8, "easing": "easeOut",
             "patch": {"opacity": 1, "transform": {"scale": 1}}}
        ]))
        .unwrap();
        let keys = keyframes("LG");
        assert_eq!(keys.len(), 2, "{keys:?}");
        assert_eq!(keys[0].id, "Z", "the key joined the keyframe at 0");
        assert_eq!(keys[0].zoom, Some(0.5));
        assert_eq!(keys[0].nodes.as_ref().unwrap()["badge"].opacity, Some(0.0));
        assert_eq!(keys[1].time, 1.0);
        assert_eq!(keys[1].transition_duration, 0.8);
        assert_eq!(keys[1].easing, Some(promo_model::Easing::EaseOut));
        // A merge: a turn joins the scale; null takes the opacity off.
        run(
            json!([{"kind": "setVectorNodeKey", "layerID": "LG", "node": "badge",
            "time": 1.0004, "patch": {"opacity": null, "transform": {"rotate": 15}}}]),
        )
        .unwrap();
        let key = keyframes("LG")[1].nodes.clone().unwrap()["badge"].clone();
        assert_eq!(key.opacity, None);
        let tr = key.transform.unwrap();
        assert_eq!((tr.scales(), tr.rotate), ((1.0, 1.0), Some(15.0)));
        // Refusals: nothing applied, the override's words.
        let before = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        for (command, words) in [
            (
                json!({"kind": "setVectorNodeKey", "layerID": "LG", "node": "badge", "time": 2,
                    "patch": {"fill": "FF0000"}}),
                "takes no paint",
            ),
            (
                json!({"kind": "setVectorNodeKey", "layerID": "LG", "node": "glyph", "time": 2,
                    "patch": {"order": 0}}),
                "order is not keyed",
            ),
            (
                json!({"kind": "setVectorNodeKey", "layerID": "LG", "node": "nowhere", "time": 2,
                    "patch": {"opacity": 1}}),
                "no element \"nowhere\"",
            ),
            (
                json!({"kind": "setVectorNodeKey", "layerID": "BG", "node": "badge", "time": 2,
                    "patch": {"opacity": 1}}),
                "shows no SVG",
            ),
            (
                json!({"kind": "upsertKeyframe", "layerID": "LG", "keyframe": {"id": "U",
                    "time": 2, "nodes": {"badge": {"stroke": "FFFFFF"}}}}),
                "takes no paint",
            ),
        ] {
            let err = run(json!([command])).unwrap_err();
            assert!(
                err.contains("nothing applied") && err.contains(words),
                "{err}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
            before
        );
        // A colour shift on the glyph, through the plain keyframe tool's
        // command, and inside a composition.
        run(json!([
            {"kind": "upsertKeyframe", "layerID": "LG", "keyframe": {"id": "U", "time": 2,
             "transitionDuration": 1, "nodes": {"glyph": {"fill": "FF6A00"}}}},
            {"kind": "inComposition", "resourceID": "SCENE", "command":
             {"kind": "setVectorNodeKey", "layerID": "IN", "node": "glyph", "time": 0.5,
              "patch": {"visible": false}}}
        ]))
        .unwrap();
        assert_eq!(keyframes("LG").len(), 3);
        assert_eq!(
            keyframes("IN")[0].nodes.as_ref().unwrap()["glyph"].visible,
            Some(false)
        );
        // Off again: one key, then the element everywhere; the keyframe
        // that held only that key goes, the zoom keyframe stays.
        run(
            json!([{"kind": "removeVectorNodeKey", "layerID": "LG", "node": "glyph",
            "keyframeID": "U", "keys": ["fill"]}]),
        )
        .unwrap();
        assert_eq!(keyframes("LG").len(), 2);
        run(json!([{"kind": "removeVectorNodeKey", "layerID": "LG", "node": "badge"}])).unwrap();
        let keys = keyframes("LG");
        assert_eq!(keys.len(), 1);
        assert_eq!((keys[0].id.as_str(), keys[0].nodes.is_none()), ("Z", true));
        let err = run(json!([{"kind": "removeVectorNodeKey", "layerID": "LG", "node": "badge"}]))
            .unwrap_err();
        assert!(err.contains("nothing to remove"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// New words are outlined on this machine under a name of their own;
    /// undo brings back the old words' outlines, which are still there.
    #[test]
    fn svg_text_overrides_outline_and_undo() {
        if promo_svg::system_fonts().is_empty() {
            return;
        }
        let dir = vector_project("text");
        let text = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        let mut document = promo_editor::Document::open(&text).unwrap();
        document.set_vector_host(Box::new(VectorFolder::new(dir.join("Resources"))));
        let set = parse_commands(&[json!({"kind": "setVectorOverride", "resourceID": "WORDS",
            "node": "tagline", "patch": {"text": "Out now"}})])
        .unwrap();
        document.apply_group(&set).unwrap();
        let resource = |doc: &promo_editor::Document| {
            doc.meta()
                .resources
                .as_ref()
                .unwrap()
                .iter()
                .find(|r| r.id == "WORDS")
                .cloned()
                .unwrap()
        };
        let edited = promo_model::vector::block(&resource(&document)).unwrap();
        let name = edited.outlines.clone().unwrap();
        assert_ne!(name, "text.svg");
        assert!(dir.join("Resources/.svg").join(&name).is_file());
        // A text override on a shape is refused.
        let wrong = parse_commands(&[json!({"kind": "setVectorOverride", "resourceID": "LOGO",
            "node": "glyph", "patch": {"text": "Hi"}})])
        .unwrap();
        assert!(document
            .apply_group(&wrong)
            .unwrap_err()
            .contains("not text"));
        assert!(document.undo());
        let undone = promo_model::vector::block(&resource(&document)).unwrap();
        assert_eq!(undone.outlines.as_deref(), Some("text.svg"));
        assert!(undone.overrides.is_empty());
        assert!(dir.join("Resources/.svg/text.svg").is_file());
        // And without the project's folder, an element edit is refused.
        let mut bare = promo_editor::Document::open(&text).unwrap();
        let err = bare.apply_group(&set).unwrap_err();
        assert!(err.contains("project's folder"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_authors_spelling_still_names_a_layer_the_app_has_minted() {
        let dir = std::env::temp_dir().join(format!("author-handles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let uuid = "7B1C6C4E-1F8A-5C1C-9E2B-2D6F3A4B5C6D";
        std::fs::write(
            dir.join("metadata.json"),
            format!(
                r#"{{"id":"P","name":"n","createdAt":0,"state":"recorded","trimStart":0,
                "trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":1280,"canvasHeight":720}},
                "resources":[],"layers":[{{"id":"{uuid}","name":"Deck","sortIndex":0,
                "kind":"image","isEnabled":true,"startTime":0,"duration":4,"keyframes":[]}}],
                "handles":{{"{uuid}":"deck"}}}}"#
            ),
        )
        .unwrap();
        let args = serde_json::json!({
            "project": dir.display().to_string(), "layer": "deck", "id": "k1",
            "time": 1.0, "zoom": 1.2
        });
        upsert_keyframe(&args, None).unwrap();
        let meta = ProjectMetadata::from_json(
            &std::fs::read_to_string(dir.join("metadata.json")).unwrap(),
        )
        .unwrap();
        let layers = meta.layers.clone().unwrap();
        assert_eq!(layers[0].id, uuid, "the file's id stays the minted one");
        assert!(
            layers[0].keyframes.iter().any(|k| k.id == "k1"),
            "the keyframe landed by the author's spelling"
        );
        assert_eq!(
            meta.extra
                .get("handles")
                .and_then(|h| h.get(uuid))
                .and_then(serde_json::Value::as_str),
            Some("deck"),
            "and the handle survived the write"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The probe a test injects: a literal, which is the point of the
    /// seam — these tests hold the DOCUMENT logic, not a host's media
    /// stack, so they run identically with or without ffmpeg installed.
    fn measured(_: &Path, video: bool) -> MediaInfo {
        MediaInfo {
            duration: video.then_some(4.0),
            pixels: Some((800.0, 600.0)),
            normalized: None,
        }
    }

    /// A 1x1 PNG fixture: the bytes only need to EXIST — measuring is the
    /// injected probe's job now.
    const PNG_1X1: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x62, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("promo-authoring-{}", mint()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read(dir: &Path) -> ProjectMetadata {
        let text = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        ProjectMetadata::from_json(&text).unwrap()
    }

    /// A caption on a small canvas lands ON it. The composition's caption
    /// defaults are sized for 1920x1080, and init wrote them unscaled: on a
    /// 640x360 canvas the first caption sat 642 px below the bottom edge
    /// (found through the CLI's authoring commands, review 2026-09-27).
    #[test]
    fn a_caption_on_a_small_canvas_lands_on_it() {
        let root = scratch();
        for (canvas, dir) in [("640x360", "Small.promo"), ("1080x1920", "Tall.promo")] {
            let dir = root.join(dir);
            let project = dir.display().to_string();
            init(&json!({"project": project, "canvas": canvas}), None).unwrap();
            let answer = upsert_layer(
                &json!({"project": project, "kind": "caption", "captionText": "Hello",
                        "startTime": 0, "duration": 3}),
                None,
                &|_: &Path, _: bool| MediaInfo::default(),
            )
            .unwrap();
            assert!(!answer.contains("past the canvas"), "{canvas}: {answer}");
        }
        // The canvas the defaults were made for keeps the file as it was.
        let dir = root.join("Standard.promo");
        init(
            &json!({"project": dir.display().to_string(), "canvas": "1920x1080"}),
            None,
        )
        .unwrap();
        assert_eq!(
            read(&dir).composition_settings.subtitle_vertical_margin,
            880.0
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The reader stamp is what the file USES, at every step, with no
    /// literal anywhere in the writers. Two of them carried an 18 from the
    /// day they were written while the ladder climbed to 42, and a project
    /// scaffolded by the tools then warned in its own validator.
    #[test]
    fn the_stamp_follows_what_the_project_uses() {
        let root = scratch();
        let dir = root.join("Stamped.promo");
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1920x1080"}),
            Some(&root),
        )
        .unwrap();
        let empty = read(&dir);
        assert_eq!(
            empty.min_reader_version,
            Some(empty.minimum_reader_version()),
            "an empty project is stamped by its own ladder"
        );

        // A rung-42 caption lifts it, through the ordinary tool path.
        upsert_layer(
            &json!({
                "project": dir.to_string_lossy(), "id": "head", "kind": "caption",
                "captionText": "TYPING BLASTER", "tracking": 6.0
            }),
            Some(&root),
            &measured,
        )
        .unwrap();
        let meta = read(&dir);
        assert_eq!(
            meta.min_reader_version,
            Some(42),
            "computed, not remembered"
        );
        assert!(
            promo_timeline::validate::warnings(&meta).is_empty(),
            "and the validator has nothing to say about the stamp"
        );
        // No writer states a version by hand — any number, not just the 18
        // this replaced. Written so the guard does not trip over its own
        // source: it looks for a DIGIT after the assignment.
        let source = include_str!("lib.rs");
        let assignment = "min_reader_version = Some(";
        for (at, _) in source.match_indices(assignment) {
            let next = source[at + assignment.len()..].chars().next();
            assert!(
                !next.is_some_and(|c| c.is_ascii_digit()),
                "a literal stamp is back in the writers at byte {at}"
            );
        }
    }

    /// The layer tool speaks the whole caption's typography: tracking, a
    /// weight beyond bold and a line height arrive as fields on the style,
    /// survive a second update, and lift the project's stamp. A misspelt
    /// weight is answered with the list of names rather than a decode
    /// error from three layers down.
    #[test]
    fn the_layer_tool_sets_a_captions_type() {
        let root = scratch();
        let dir = root.join("Type.promo");
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1920x1080"}),
            Some(&root),
        )
        .unwrap();
        upsert_layer(
            &json!({
                "project": dir.to_string_lossy(), "id": "head",
                "kind": "caption", "captionText": "TYPING BLASTER",
                "fontSize": 88.0, "tracking": 6.0, "weight": "heavy", "lineHeight": 1.05
            }),
            Some(&root),
            &measured,
        )
        .unwrap();
        let meta = read(&dir);
        let style = |m: &ProjectMetadata| {
            m.layers
                .as_ref()
                .unwrap()
                .iter()
                .find(|l| l.id == "head")
                .expect("the caption")
                .caption_style
                .clone()
                .expect("a style")
        };
        let first = style(&meta);
        assert_eq!(first.tracking, Some(6.0));
        assert_eq!(first.weight.map(|w| w.value()), Some(800));
        assert_eq!(first.line_height, Some(1.05));
        assert_eq!(meta.minimum_reader_version(), 42, "and the file says so");

        // An update touches only what it names.
        upsert_layer(
            &json!({
                "project": dir.to_string_lossy(), "id": "head", "kind": "caption",
                "tracking": -1.4
            }),
            Some(&root),
            &measured,
        )
        .unwrap();
        let second = style(&read(&dir));
        assert_eq!(second.tracking, Some(-1.4), "the new value");
        assert_eq!(
            second.weight.map(|w| w.value()),
            Some(800),
            "the old weight"
        );
        assert_eq!(second.font_size, Some(88.0), "and the old size");

        let refused = upsert_layer(
            &json!({
                "project": dir.to_string_lossy(), "id": "head", "kind": "caption",
                "weight": "extraBold"
            }),
            Some(&root),
            &measured,
        )
        .expect_err("an unknown weight is refused");
        assert!(
            refused.contains("heavy"),
            "and names the real ones: {refused}"
        );
    }

    /// init → two upserts → a project that decodes, validates with ZERO
    /// warnings, and carries the placement language it was asked for. The
    /// validator is the same one `promo validate` runs — a tool that built
    /// a warned-about project would fail right here.
    #[test]
    fn a_tool_built_project_validates_clean() {
        let root = scratch();
        let dir = root.join("Built.promo");
        let shot = root.join("shot.png");
        std::fs::write(&shot, PNG_1X1).unwrap();

        init(
            &json!({
                "project": dir.to_string_lossy(),
                "canvas": "1920x1080",
                "palette": {"canvas": "10182B", "text": "F3F5FF"}
            }),
            Some(&root),
        )
        .unwrap();

        upsert_layer(
            &json!({
                "project": dir.to_string_lossy(),
                "kind": "image", "file": shot.to_string_lossy(),
                "duration": 5.0,
                "placement": {"height": 640, "anchor": "center", "offset": [0, 40]}
            }),
            Some(&root),
            &measured,
        )
        .unwrap();

        upsert_layer(
            &json!({
                "project": dir.to_string_lossy(),
                "kind": "caption", "captionText": "Built by tools",
                "fontSize": 64.0, "duration": 5.0,
                "placement": {"anchor": "top", "offset": [0, 72]}
            }),
            Some(&root),
            &measured,
        )
        .unwrap();

        let meta = read(&dir);
        // COMPUTED, not a literal: what the file uses decides it.
        assert_eq!(meta.min_reader_version, Some(meta.minimum_reader_version()));
        let warnings = promo_timeline::validate::warnings(&meta);
        assert!(warnings.is_empty(), "{warnings:?}");

        let layers = meta.layers.as_deref().unwrap();
        assert_eq!(layers.len(), 3, "background + picture + caption");
        let picture = layers.iter().find(|l| l.name == "Picture").unwrap();
        assert!(picture.keyframes[0].placement.is_some());
        assert!(
            uuid::Uuid::parse_str(&picture.id).is_ok(),
            "the server minted a UUID, as promised"
        );
        let caption = layers.iter().find(|l| l.name == "Caption").unwrap();
        let style = caption.caption_style.as_ref().unwrap();
        assert_eq!(style.font_size, Some(64.0));
        assert!(style.placement.is_some());
        assert!((meta.video_duration - 5.0).abs() < 1e-9, "covered");
        assert!(
            dir.join("Resources/shot.png").exists(),
            "media copied into the project"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The clobber case, verbatim from review: add a push-in keyframe by
    /// hand, then "nudge the card 20px" through the tool — the motion must
    /// SURVIVE, the placement must merge into the first keyframe, and the
    /// timing the call never mentioned must stay put.
    #[test]
    fn a_nudge_survives_the_hand_added_motion() {
        let root = scratch();
        let dir = root.join("Nudge.promo");
        let shot = root.join("s.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1920x1080"}),
            None,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "image",
                    "id": "CARD", "file": shot.to_string_lossy(),
                    "startTime": 1.0, "duration": 6.0,
                    "placement": {"height": 640, "anchor": "center"}}),
            None,
            &measured,
        )
        .unwrap();

        // The hand edit: a second keyframe — the push-in — in ordinary JSON.
        let meta_path = dir.join("metadata.json");
        let mut meta =
            ProjectMetadata::from_json(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
        {
            let layers = meta.layers.as_mut().unwrap();
            let card = layers.iter_mut().find(|l| l.id == "CARD").unwrap();
            let motion: promo_model::ProjectLayerKeyframe = serde_json::from_value(json!({
                "id": "K1", "time": 5.5, "transitionDuration": 5.0,
                "easing": "easeInOut",
                "placement": {"height": 720, "anchor": "center"}
            }))
            .unwrap();
            card.keyframes.push(motion);
        }
        std::fs::write(&meta_path, meta.to_json().unwrap()).unwrap();

        // The nudge: same id, ONLY a new placement offset.
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "image",
                    "id": "CARD",
                    "placement": {"height": 640, "anchor": "center",
                                   "offset": [20, 0]}}),
            None,
            &measured,
        )
        .unwrap();

        let meta = read(&dir);
        let card = meta
            .layers
            .as_deref()
            .unwrap()
            .iter()
            .find(|l| l.id == "CARD")
            .unwrap();
        assert_eq!(card.keyframes.len(), 2, "the push-in survived");
        let first = card
            .keyframes
            .iter()
            .min_by(|a, b| a.time.total_cmp(&b.time))
            .unwrap();
        assert_eq!(
            first.placement.as_ref().unwrap().offset,
            Some([20.0, 0.0]),
            "the nudge landed on the first keyframe"
        );
        let motion = card.keyframes.iter().find(|k| k.id == "K1").unwrap();
        assert_eq!(
            motion.placement.as_ref().unwrap().height,
            Some(720.0),
            "the motion keyframe is untouched"
        );
        assert!((card.start_time - 1.0).abs() < 1e-9, "unstated timing kept");
        assert_eq!(card.duration, Some(6.0), "unstated duration kept");
        assert_eq!(
            meta.resources.as_deref().unwrap().len(),
            1,
            "no phantom re-copy of the media"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The scaffold fields the product-promo recipe needs: a device frame
    /// on the resource and a fadeIn on the layer — and a kind change is a
    /// refusal, not a rebuild.
    #[test]
    fn frame_and_fade_scaffold_and_kind_is_identity() {
        let root = scratch();
        let dir = root.join("Framed.promo");
        let shot = root.join("s.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1920x1080",
                    "palette": {"canvas": "10182B", "edge": "26364F"}}),
            None,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "image",
                    "id": "CARD", "file": shot.to_string_lossy(),
                    "fadeIn": 0.4,
                    "frame": {"kind": "device", "material": "spaceBlack",
                               "tiltY": 10},
                    "placement": {"height": 640, "anchor": "center"}}),
            None,
            &measured,
        )
        .unwrap();
        let meta = read(&dir);
        // The device FRAME is legacy 2.5D: the validator names it (and only
        // it); the scaffold still lands, so old recipes keep working.
        let warnings = promo_timeline::validate::warnings(&meta);
        assert!(
            warnings.len() == 1 && warnings[0].contains("legacy 2.5D"),
            "{warnings:?}"
        );
        let card = meta
            .layers
            .as_deref()
            .unwrap()
            .iter()
            .find(|l| l.id == "CARD")
            .unwrap();
        assert_eq!(card.fade_in, Some(0.4));
        let resource = &meta.resources.as_deref().unwrap()[0];
        let frame = resource.frame.as_ref().expect("frame landed");
        assert!((frame.tilt_y - 10.0).abs() < 1e-9);

        let refused = upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "caption",
                    "id": "CARD", "captionText": "nope"}),
            None,
            &measured,
        )
        .unwrap_err();
        assert!(
            refused.contains("cannot change a layer's kind"),
            "{refused}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The UPSERT half: the same id called again UPDATES, never duplicates —
    /// and the composition re-stretches around the change.
    #[test]
    fn calling_again_with_the_same_id_updates_in_place() {
        let root = scratch();
        let dir = root.join("Twice.promo");
        let shot = root.join("s.png");
        std::fs::write(&shot, b"bytes").unwrap();
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1280x720"}),
            None,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "caption",
                    "id": "HEADLINE", "captionText": "first", "duration": 3.0}),
            None,
            &measured,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "caption",
                    "id": "HEADLINE", "captionText": "second", "duration": 7.0}),
            None,
            &measured,
        )
        .unwrap();
        let meta = read(&dir);
        let captions: Vec<_> = meta
            .layers
            .as_deref()
            .unwrap()
            .iter()
            .filter(|l| l.kind == ProjectLayerKind::Caption)
            .collect();
        assert_eq!(captions.len(), 1, "updated, not duplicated");
        assert_eq!(captions[0].caption_text.as_deref(), Some("second"));
        assert!((meta.video_duration - 7.0).abs() < 1e-9, "re-stretched");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The report (2026-10-01): a caption the app saved keeps its words
    /// and style on a caption resource, which wins; promo_upsert_layer
    /// wrote the layer's copy and the render never changed. Now the size
    /// and words reach the resource, the resource's own font stays, and
    /// explain says what draws and where it lives.
    #[test]
    fn upsert_restyles_an_app_saved_caption() {
        let root = scratch();
        let dir = root.join("AppCaption.promo");
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1280x720"}),
            None,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "caption", "id": "title",
                    "captionText": "old", "fontSize": 40}),
            None,
            &measured,
        )
        .unwrap();
        // What the app's open does: copy onto a caption resource, keep the
        // layer's copy.
        let mut meta = read(&dir);
        meta.resources.get_or_insert_with(Vec::new).push(
            serde_json::from_value(json!({"id": "R", "kind": "caption", "filename": "",
                "displayName": "title", "addedAt": 0, "captionText": "Hello",
                "captionStyle": {"fontSize": 60, "fontFamily": "rounded"}}))
            .unwrap(),
        );
        meta.layers
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l.id == "title")
            .unwrap()
            .resource_id = Some("R".into());
        write_metadata(&meta, &dir.join("metadata.json")).unwrap();

        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "caption", "id": "title",
                    "captionText": "New words", "fontSize": 88, "weight": "heavy"}),
            None,
            &measured,
        )
        .unwrap();
        let meta = read(&dir);
        let layer = meta
            .layers
            .as_deref()
            .unwrap()
            .iter()
            .find(|l| l.id == "title")
            .unwrap();
        let style = meta.caption_style_for(layer).unwrap();
        assert_eq!(meta.caption_text_for(layer).as_deref(), Some("New words"));
        assert_eq!(style.font_size, Some(88.0));
        assert!(style.weight.is_some());
        assert!(style.font_family.is_some(), "the resource's font stays");

        let answer: Value = serde_json::from_str(
            &explain(
                &json!({"project": dir.to_string_lossy(), "layer": "title"}),
                None,
            )
            .unwrap(),
        )
        .unwrap();
        let caption = &answer["layers"][0]["caption"];
        assert_eq!(caption["text"], "New words", "{answer}");
        assert_eq!(caption["fontSize"], 88.0);
        assert!(caption["styleLivesOn"]
            .as_str()
            .unwrap()
            .contains("resource R"));

        // promo_apply's updateLayer is an author's command too.
        apply(
            &json!({"project": dir.to_string_lossy(), "commands": [
                {"kind": "updateLayer", "layerID": "title", "patch": {"captionStyle": {"fontSize": 50}}}
            ]}),
            None,
        )
        .unwrap();
        let meta = read(&dir);
        let layer = meta
            .layers
            .as_deref()
            .unwrap()
            .iter()
            .find(|l| l.id == "title")
            .unwrap();
        assert_eq!(meta.caption_style_for(layer).unwrap().font_size, Some(50.0));
    }

    /// `createdAt` is on the apps' clock (seconds since 2001), not Unix
    /// time: a show made now reads as made now, not in 2057.
    #[test]
    fn created_at_is_on_the_apps_clock() {
        let now = reference_seconds_now();
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        assert!((unix - now - 978_307_200.0).abs() < 5.0, "{now} vs {unix}");
        // 2026 is about 25.75 years after 2001.
        assert!(
            now > 25.0 * 365.0 * 86400.0 && now < 40.0 * 365.0 * 86400.0,
            "{now}"
        );
    }

    /// Short ids are the author's vocabulary and the tools are authors:
    /// stated ids land verbatim — project, layer, resource — the
    /// background is always "bg", and only the unnamed gets a UUID.
    #[test]
    fn stated_short_ids_land_verbatim() {
        let root = scratch();
        let dir = root.join("Short.promo");
        let shot = root.join("s.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1280x720",
                    "id": "card"}),
            None,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "image",
                    "id": "shot", "resourceId": "shot-media",
                    "file": shot.to_string_lossy(),
                    "placement": {"height": 400, "anchor": "center"}}),
            None,
            &measured,
        )
        .unwrap();
        let meta = read(&dir);
        assert_eq!(meta.id, "card");
        let layers = meta.layers.as_deref().unwrap();
        assert!(
            layers.iter().any(|l| l.id == "bg"),
            "the ground reads as bg"
        );
        let layer = layers.iter().find(|l| l.id == "shot").expect("verbatim");
        assert_eq!(layer.resource_id.as_deref(), Some("shot-media"));
        let warnings = promo_timeline::validate::warnings(&meta);
        assert!(warnings.is_empty(), "{warnings:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// init never overwrites, and the fence holds for paths that do not
    /// exist yet.
    #[test]
    fn init_refuses_overwrite_and_the_fence_holds() {
        let root = scratch();
        let dir = root.join("Once.promo");
        let args = json!({"project": dir.to_string_lossy(), "canvas": "1280x720"});
        init(&args, Some(&root)).unwrap();
        let refused = init(&args, Some(&root)).unwrap_err();
        assert!(refused.contains("never overwrites"), "{refused}");

        let outside = std::env::temp_dir().join(format!("escapee-{}.promo", mint()));
        let err = init(
            &json!({"project": outside.to_string_lossy(), "canvas": "1280x720"}),
            Some(&root),
        )
        .unwrap_err();
        assert!(err.contains("outside the served root"), "{err}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Issue #1's done-when, as a test: schema → init → upsert_layer →
    /// upsert_keyframe builds the ProductCard push-in — a second placement
    /// keyframe with the default ramp spanning from the first — without a
    /// hand JSON edit, and the file validates clean.
    #[test]
    fn a_keyframe_upsert_builds_the_push_in_without_hand_json() {
        let root = scratch();
        let dir = root.join("Push.promo");
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1920x1080",
                    "palette": {"canvas": "10182B"}}),
            Some(&root),
        )
        .unwrap();
        let shot = root.join("shot.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "image", "id": "card",
                    "file": shot.to_string_lossy(), "duration": 6,
                    "placement": {"height": 620, "anchor": "center"}}),
            Some(&root),
            &measured,
        )
        .unwrap();

        let answer = upsert_keyframe(
            &json!({"project": dir.to_string_lossy(), "layer": "card",
                    "id": "k1", "time": 6, "zoom": 1.25, "easing": "easeInOut"}),
            Some(&root),
        )
        .unwrap();
        assert!(answer.contains("k1"), "{answer}");

        let meta = read(&dir);
        let card = meta
            .layers
            .as_ref()
            .unwrap()
            .iter()
            .find(|l| l.id == "card")
            .unwrap();
        assert_eq!(card.keyframes.len(), 2, "placement kf0 plus the push-in");
        let k1 = card.keyframes.iter().find(|k| k.id == "k1").unwrap();
        assert_eq!(k1.zoom, Some(1.25));
        assert!(
            (k1.transition_duration - 6.0).abs() < 1e-9,
            "the default ramp spans from the previous keyframe: {}",
            k1.transition_duration
        );
        let warnings = promo_timeline::validate::warnings(&meta);
        assert!(warnings.is_empty(), "{warnings:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The FocusPush shape: viewport keyframes make a Ken Burns through the
    /// tool. And an UPDATE touches only what it states — the viewport and
    /// ramp survive an opacity nudge.
    #[test]
    fn viewport_keyframes_ride_and_updates_never_clobber() {
        let root = scratch();
        let dir = root.join("Ken.promo");
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1920x1080"}),
            Some(&root),
        )
        .unwrap();
        let shot = root.join("rec.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        upsert_layer(
            &json!({"project": dir.to_string_lossy(), "kind": "image", "id": "rec",
                    "file": shot.to_string_lossy(), "duration": 8}),
            Some(&root),
            &measured,
        )
        .unwrap();
        for (id, time, window) in [
            ("v0", 0.0, [0.0, 0.0, 1.0, 1.0]),
            ("v1", 8.0, [0.25, 0.25, 0.5, 0.5]),
        ] {
            upsert_keyframe(
                &json!({"project": dir.to_string_lossy(), "layer": "rec",
                        "id": id, "time": time, "viewport": window}),
                Some(&root),
            )
            .unwrap();
        }
        upsert_keyframe(
            &json!({"project": dir.to_string_lossy(), "layer": "rec",
                    "id": "v1", "opacity": 0.9}),
            Some(&root),
        )
        .unwrap();

        let meta = read(&dir);
        let rec = meta
            .layers
            .as_ref()
            .unwrap()
            .iter()
            .find(|l| l.id == "rec")
            .unwrap();
        let v1 = rec.keyframes.iter().find(|k| k.id == "v1").unwrap();
        assert_eq!(
            v1.viewport,
            Some([0.25, 0.25, 0.5, 0.5]),
            "the ride survives"
        );
        assert_eq!(v1.opacity, Some(0.9), "the nudge landed");
        assert!(
            (v1.transition_duration - 8.0).abs() < 1e-9,
            "the ramp survives"
        );
        assert_eq!(
            rec.keyframes.iter().map(|k| k.time).collect::<Vec<_>>(),
            vec![0.0, 8.0],
            "keyframes read in time order"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Explain sees 3D and looks inside compositions (review 2026-09-27,
    /// P2-36): a model layer's camera with its floor applied and said, its
    /// light, what each slot shows; a composition's own layers at the
    /// moment it shows, mapped onto the top canvas.
    #[test]
    fn explain_sees_the_camera_and_inside_compositions() {
        let root = scratch();
        let dir = root.join("Deep.promo");
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(dir.join("Resources/shot.png"), PNG_1X1).unwrap();
        let meta = json!({
            "id": "P", "name": "Deep", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": { "canvasWidth": 1920, "canvasHeight": 1080 },
            "resources": [
                { "id": "shot", "kind": "image", "filename": "shot.png", "displayName": "s",
                  "addedAt": 0, "pixelWidth": 1, "pixelHeight": 1 },
                { "id": "phone", "kind": "model", "filename": "", "displayName": "Phone",
                  "addedAt": 0, "recipe": { "device": { "kind": "phone" } },
                  "materials": { "Screen": { "resourceID": "shot" }, "Body": "@accent" } },
                { "id": "card", "kind": "composition", "filename": "", "displayName": "Card",
                  "addedAt": 0, "duration": 4,
                  "composition": { "canvasWidth": 800, "canvasHeight": 600, "layers": [
                      { "id": "title", "name": "t", "sortIndex": 0, "kind": "image",
                        "isEnabled": true, "startTime": 0, "duration": 4, "resourceID": "shot",
                        "keyframes": [{ "id": "t0", "time": 0,
                            "placement": { "height": 300, "anchor": "topLeft" } }] } ] } }
            ],
            "layers": [
                { "id": "model", "name": "m", "sortIndex": 0, "kind": "model", "isEnabled": true,
                  "startTime": 0, "duration": 4, "resourceID": "phone",
                  "keyframes": [{ "id": "c0", "time": 0,
                      "camera": { "yaw": 20, "distance": 0.8 }, "light": { "intensity": 2 } }] },
                { "id": "host", "name": "h", "sortIndex": 1, "kind": "video", "isEnabled": true,
                  "startTime": 0, "duration": 4, "resourceID": "card",
                  "keyframes": [{ "id": "h0", "time": 0,
                      "placement": { "height": 540, "anchor": "topLeft" } }] }
            ]
        });
        std::fs::write(dir.join("metadata.json"), meta.to_string()).unwrap();
        let answer: Value = serde_json::from_str(
            &explain(
                &json!({ "project": dir.to_string_lossy(), "time": 1.0 }),
                Some(&root),
            )
            .unwrap(),
        )
        .unwrap();
        let layer = |id: &str| {
            answer["layers"]
                .as_array()
                .unwrap()
                .iter()
                .find(|l| l["id"] == id)
                .unwrap()
                .clone()
        };
        let model = layer("model");
        assert_eq!(model["camera"]["yaw"], 20.0);
        assert_eq!(
            model["camera"]["distance"], 1.05,
            "the floor, applied: {model}"
        );
        assert!(model["camera"]["distanceNote"]
            .as_str()
            .unwrap()
            .contains("1.05"));
        assert_eq!(model["light"]["intensity"], 2.0);
        assert_eq!(model["slots"]["Screen"]["shows"], "shot");
        assert_eq!(model["slots"]["Body"]["colorHex"], "@accent");
        assert_eq!(
            model["rect"]["width"], model["rect"]["height"],
            "a model draws in a square"
        );

        let host = layer("host");
        assert_eq!(
            host["rect"]["height"], 540.0,
            "a composition is placed by its canvas"
        );
        assert_eq!(host["rect"]["width"], 720.0, "800x600 at 540 high");
        let inside = &host["inside"];
        assert_eq!(inside["composition"], "card");
        assert_eq!(inside["time"], 1.0);
        let title = &inside["layers"][0];
        assert_eq!(
            title["rect"]["height"], 300.0,
            "on the composition's own canvas"
        );
        assert_eq!(
            title["onCanvas"]["height"], 270.0,
            "and mapped through the host: 300 × 540/600"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A malformed command is answered with what that command takes, from
    /// the Command schema, and an unknown kind with the kinds there are —
    /// the error used to point at promo_schema_types, 80 KB (review
    /// 2026-09-27, P2-33).
    #[test]
    fn a_bad_command_names_what_it_takes() {
        let root = scratch();
        let dir = root.join("Hint.promo");
        let project = dir.to_string_lossy().to_string();
        init(
            &json!({"project": project, "canvas": "640x360"}),
            Some(&root),
        )
        .unwrap();
        let unknown = apply(
            &json!({"project": project, "commands": [{"kind": "explodeLayer"}]}),
            Some(&root),
        )
        .unwrap_err();
        assert!(
            unknown.contains("`explodeLayer` is not a command"),
            "{unknown}"
        );
        assert!(
            unknown.contains("renameLayer"),
            "the kinds there are: {unknown}"
        );
        let short = apply(
            &json!({"project": project, "commands": [{"kind": "renameLayer"}]}),
            Some(&root),
        )
        .unwrap_err();
        assert!(short.contains("`renameLayer` needs"), "{short}");
        assert!(short.contains("layerID"), "its fields by name: {short}");
        assert!(
            !short.contains("promo_schema_types has the shapes"),
            "{short}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// REVIEW A1's done-when: through tools alone an agent deletes,
    /// reorders, trims, swaps and adds a wipe — none of which the scaffold
    /// can say — and the file still validates clean.
    #[test]
    fn the_apply_door_reaches_what_the_scaffold_cannot() {
        let root = scratch();
        let dir = root.join("Door.promo");
        let project = dir.to_string_lossy().to_string();
        init(
            &json!({"project": project, "canvas": "1920x1080",
                    "palette": {"canvas": "10182B"}}),
            Some(&root),
        )
        .unwrap();
        let shot = root.join("shot.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        let other = root.join("other.png");
        std::fs::write(&other, PNG_1X1).unwrap();
        upsert_layer(
            &json!({"project": project, "kind": "image", "id": "card", "resourceId": "shotres",
                    "file": shot.to_string_lossy(), "duration": 6,
                    "placement": {"height": 620, "anchor": "center"}}),
            Some(&root),
            &measured,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": project, "kind": "image", "id": "second", "resourceId": "otherres",
                    "file": other.to_string_lossy(), "duration": 6}),
            Some(&root),
            &measured,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": project, "kind": "caption", "id": "words",
                    "captionText": "gone soon", "duration": 2}),
            Some(&root),
            &measured,
        )
        .unwrap();

        let answer = apply(
            &json!({"project": project, "commands": [
                {"kind": "deleteLayer", "layerID": "words"},
                {"kind": "moveLayer", "layerID": "second", "index": 1},
                {"kind": "updateLayer", "layerID": "card",
                 "patch": {"transitionIn": {"kind": "wipe", "duration": 0.5}}},
                {"kind": "upsertKeyframe", "layerID": "card",
                 "keyframe": {"id": "swap", "time": 3, "transitionDuration": 0,
                              "resourceID": "otherres",
                              "transition": {"kind": "wipe", "duration": 0.4}}},
                {"kind": "patchResource", "resourceID": "shotres",
                 "patch": {"displayName": "The shot"}}
            ]}),
            Some(&root),
        )
        .unwrap();
        assert!(answer.contains("5 command(s)"), "{answer}");

        let meta = read(&dir);
        let layers = meta.layers.as_ref().unwrap();
        assert!(layers.iter().all(|l| l.id != "words"), "deleted");
        // The z-order is sortIndex; a move renumbers in place and leaves
        // the array where it was (the app's reorder does the same).
        let at_rank_1 = layers.iter().find(|l| l.sort_index == 1).unwrap();
        assert_eq!(at_rank_1.id, "second", "reordered under the card");
        let card = layers.iter().find(|l| l.id == "card").unwrap();
        let wire = serde_json::to_value(card).unwrap();
        assert_eq!(wire["transitionIn"]["kind"], "wipe", "the wipe landed");
        assert_eq!(card.keyframes.len(), 2, "placement kf0 plus the swap");
        let shot_res = meta
            .resources
            .as_ref()
            .unwrap()
            .iter()
            .find(|r| r.id == "shotres")
            .unwrap();
        assert_eq!(shot_res.display_name, "The shot");
        let warnings = promo_timeline::validate::warnings(&meta);
        assert!(warnings.is_empty(), "{warnings:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// REVIEW A2's done-when: "make a show from these pictures" is one call
    /// headless — the wizard the apps ship, reached through a tool, its
    /// media copied in, the file validating clean.
    #[test]
    fn the_wizard_authors_a_show_for_agents() {
        let root = scratch();
        let (a, b) = (root.join("a.png"), root.join("b.png"));
        std::fs::write(&a, PNG_1X1).unwrap();
        std::fs::write(&b, PNG_1X1).unwrap();
        let dir = root.join("Show.promo");
        let answer = slideshow(
            &json!({"project": dir.to_string_lossy(), "slides": [
                {"file": a.to_string_lossy(), "caption": "One"},
                {"file": b.to_string_lossy()}
            ]}),
            Some(&root),
            &measured,
        )
        .unwrap();
        assert!(answer.contains("2 slide(s)"), "{answer}");
        let meta = read(&dir);
        let layers = meta.layers.as_ref().unwrap();
        assert_eq!(
            layers.len(),
            4,
            "background, two pictures, and a caption for the slide that had words"
        );
        assert_eq!(
            layers
                .iter()
                .filter(|l| l.kind == promo_model::ProjectLayerKind::Caption)
                .count(),
            1,
            "issue #7: a classic slide's caption is a layer"
        );
        assert_eq!(meta.min_reader_version, Some(meta.minimum_reader_version()));
        assert!(dir.join("Resources/a.png").exists() && dir.join("Resources/b.png").exists());
        let warnings = promo_timeline::validate::warnings(&meta);
        assert!(warnings.is_empty(), "{warnings:?}");

        // A store listing takes the STORE's canvas, not the default.
        let listing = root.join("Listing.promo");
        slideshow(
            &json!({"project": listing.to_string_lossy(), "kind": "appStore",
                    "device": "iPhone", "framing": "angled",
                    "slides": [{"file": a.to_string_lossy(), "caption": "Headline"}]}),
            Some(&root),
            &measured,
        )
        .unwrap();
        let store = read(&listing);
        assert!(
            store.composition_settings.canvas_height > store.composition_settings.canvas_width,
            "an iPhone listing is portrait"
        );

        let err = slideshow(
            &json!({"project": dir.to_string_lossy(), "slides": [{"file": a.to_string_lossy()}]}),
            Some(&root),
            &measured,
        )
        .unwrap_err();
        assert!(err.contains("never overwrites"), "{err}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// REVIEW A3: explain answers with the renderer's own numbers — a
    /// placed card's rect at the composition's midpoint, the keyframes
    /// bracketing the moment, why a not-yet-started layer is hidden — and
    /// diff reads the other author's turn in the format's terms.
    #[test]
    fn explain_and_diff_speak_the_renderers_numbers() {
        let root = scratch();
        let dir = root.join("Why.promo");
        let project = dir.to_string_lossy().to_string();
        init(
            &json!({"project": project, "canvas": "1920x1080"}),
            Some(&root),
        )
        .unwrap();
        let shot = root.join("shot.png");
        std::fs::write(&shot, PNG_1X1).unwrap();
        upsert_layer(
            &json!({"project": project, "kind": "image", "id": "card",
                    "file": shot.to_string_lossy(), "duration": 6,
                    "placement": {"height": 540, "anchor": "center"}}),
            Some(&root),
            &measured,
        )
        .unwrap();
        upsert_layer(
            &json!({"project": project, "kind": "caption", "id": "late",
                    "captionText": "later", "startTime": 5, "duration": 1}),
            Some(&root),
            &measured,
        )
        .unwrap();
        // A snapshot to diff against: the same folder, copied.
        let before = root.join("Before.promo");
        std::fs::create_dir_all(&before).unwrap();
        std::fs::copy(dir.join("metadata.json"), before.join("metadata.json")).unwrap();

        let text = explain(&json!({"project": project, "time": 3.0}), Some(&root)).unwrap();
        let doc: Value = serde_json::from_str(&text).unwrap();
        let card = doc["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == "card")
            .unwrap();
        assert_eq!(card["visible"], true);
        let rect = &card["rect"];
        assert!(
            (rect["height"].as_f64().unwrap() - 540.0).abs() < 1.0,
            "the placement rule's height IS the rect's: {rect}"
        );
        assert!(
            ((rect["x"].as_f64().unwrap() + rect["width"].as_f64().unwrap() / 2.0) - 960.0).abs()
                < 1.0,
            "centred: {rect}"
        );
        assert_eq!(card["keyframes"]["count"], 1);
        let late = doc["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["id"] == "late")
            .unwrap();
        assert_eq!(late["visible"], false);
        assert_eq!(late["whyHidden"], "not started yet");
        let err = explain(&json!({"project": project, "layer": "ghost"}), Some(&root)).unwrap_err();
        assert!(err.contains("promo_inspect"), "{err}");

        // Change something, then read the turn.
        upsert_keyframe(
            &json!({"project": project, "layer": "card", "id": "k1", "time": 6, "zoom": 1.2}),
            Some(&root),
        )
        .unwrap();
        apply(
            &json!({"project": project, "commands": [
                {"kind": "deleteLayer", "layerID": "late"},
                {"kind": "renameProject", "name": "Renamed"}
            ]}),
            Some(&root),
        )
        .unwrap();
        let report = diff(
            &json!({"project": project, "against": before.to_string_lossy()}),
            Some(&root),
        )
        .unwrap();
        assert!(report.contains("layer card: keyframe k1 added"), "{report}");
        assert!(report.contains("layer late: removed"), "{report}");
        assert!(report.contains("name:"), "{report}");
        let same = diff(
            &json!({"project": before.to_string_lossy(), "against": before.to_string_lossy()}),
            Some(&root),
        )
        .unwrap();
        assert_eq!(same, "no differences");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// One step means one step: a bad command anywhere in the batch leaves
    /// the file byte-identical.
    #[test]
    fn a_failing_batch_applies_nothing() {
        let root = scratch();
        let dir = root.join("Atomic.promo");
        let project = dir.to_string_lossy().to_string();
        init(
            &json!({"project": project, "canvas": "1280x720"}),
            Some(&root),
        )
        .unwrap();
        let before = std::fs::read(dir.join("metadata.json")).unwrap();
        let err = apply(
            &json!({"project": project, "commands": [
                {"kind": "renameProject", "name": "Renamed"},
                {"kind": "deleteLayer", "layerID": "ghost"}
            ]}),
            Some(&root),
        )
        .unwrap_err();
        assert!(err.contains("nothing applied"), "{err}");
        assert_eq!(std::fs::read(dir.join("metadata.json")).unwrap(), before);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The refusals that keep a script honest: no time on create, a typo'd
    /// easing (the renderer would silently degrade it to linear), a layer
    /// that is not there.
    #[test]
    fn keyframe_refusals_name_the_problem() {
        let root = scratch();
        let dir = root.join("No.promo");
        init(
            &json!({"project": dir.to_string_lossy(), "canvas": "1280x720"}),
            Some(&root),
        )
        .unwrap();
        let project = dir.to_string_lossy();
        let err = upsert_keyframe(
            &json!({"project": project, "layer": "bg", "zoom": 1.0}),
            Some(&root),
        )
        .unwrap_err();
        assert!(err.contains("`time` is required"), "{err}");
        let err = upsert_keyframe(
            &json!({"project": project, "layer": "bg", "time": 0, "easing": "easInOut"}),
            Some(&root),
        )
        .unwrap_err();
        assert!(err.contains("easeInOut"), "{err}");
        let err = upsert_keyframe(
            &json!({"project": project, "layer": "ghost", "time": 0}),
            Some(&root),
        )
        .unwrap_err();
        assert!(err.contains("promo_inspect"), "{err}");
        // The overshoot curves (issue #19) are easings like any other, and
        // `overshoot` is a share of the move.
        let err = upsert_keyframe(
            &json!({"project": project, "layer": "bg", "time": 1, "easing": "easeOutBack",
                    "overshoot": 3}),
            Some(&root),
        )
        .unwrap_err();
        assert!(err.contains("overshoot"), "{err}");
        upsert_keyframe(
            &json!({"project": project, "layer": "bg", "time": 1, "zoom": 1.2,
                    "easing": "easeOutBack", "overshoot": 0.2}),
            Some(&root),
        )
        .unwrap();
        let text = std::fs::read_to_string(dir.join("metadata.json")).unwrap();
        assert!(
            text.contains(r#""easing":"easeOutBack""#) && text.contains(r#""overshoot":0.2"#),
            "{text}"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}
