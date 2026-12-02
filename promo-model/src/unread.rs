//! Carrying what a lossy writer could not read (review 2026-09-27, P2-45).
//!
//! The Mac and iOS apps edit a Swift copy of the format and hand the core
//! its encoding after every edit — an encoding with no key the Swift model
//! does not read, and the fallback in place of every enum value it does not
//! know. The core document keeps what it read: [`ProjectMetadata::carry_unread_from`]
//! puts it back into the new copy — an `extra` key the new copy lacks, an
//! unknown enum value where the new copy wrote that enum's fallback.
//! Entities match by id (keyframes within their layer, cuts within their
//! resource, effects by position); a new entity carries nothing, and one
//! the new copy removed stays removed.
//!
//! [`ProjectMetadata::mirror_unread_from`] is the other direction: a file
//! another writer changed is the latest word on what the apps cannot see,
//! so its unread content replaces the document's — a key it removed goes.
//!
//! Some bag keys are not unread at all: the apps' model reads and writes
//! them ([`APP_PROJECT_KEYS`], [`APP_RESOURCE_KEYS`]). The apps' copy is
//! their authority — carrying one back would undo the app removing it.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::{
    LayerTransition, Placement, ProjectLayer, ProjectMetadata, ProjectResource, ResourceFrame,
    Tolerant,
};

/// Project keys this model keeps in its bag that the apps' Swift model
/// reads and writes: the author's handles, the list of languages.
pub const APP_PROJECT_KEYS: &[&str] = &["handles", "languages"];
/// Resource keys this model keeps in its bag that the apps' Swift model
/// reads and writes: a library reference, the theme plate, a resource's
/// own motion, where it came from, a narration's speech, a MIDI-sequenced
/// sound's `midi` block (MIDI.md §0), a vector's `svg` block
/// (`crate::vector`), each language's entries (`crate::localized`). Checked against the Swift coding keys on 2026-09-27
/// (no layer, keyframe, cut, export or settings key is one); the app's
/// suite fails when a key it writes lands in a bag unnamed here.
pub const APP_RESOURCE_KEYS: &[&str] = &[
    "libraryID",
    "localized",
    "midi",
    "motionKeyframes",
    "origin",
    "speech",
    "svg",
    "themePlateID",
];

/// Fill: put back what the new copy lacks. Mirror: take the source's
/// unread content as it is, removals included.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Fill,
    Mirror,
}

fn carry_map(into: &mut Map<String, Value>, from: &Map<String, Value>, app: &[&str], mode: Mode) {
    let unread = |key: &str| !app.contains(&key);
    if mode == Mode::Mirror {
        into.retain(|key, _| !unread(key) || from.contains_key(key));
    }
    for (key, value) in from {
        if !unread(key) {
            continue;
        }
        match mode {
            Mode::Fill => {
                into.entry(key.clone()).or_insert_with(|| value.clone());
            }
            Mode::Mirror => {
                into.insert(key.clone(), value.clone());
            }
        }
    }
}

/// Fill: an unknown value the lossy side rewrote as the fallback comes
/// back. Mirror: where both say the same thing to this build, the source's
/// exact value stands — its unknown value, or its explicit fallback.
fn keep<E: Tolerant>(into: &mut E, from: E, mode: Mode) {
    match mode {
        Mode::Fill if from.is_unknown() && *into == from.as_known() => *into = from,
        Mode::Mirror if into.as_known() == from.as_known() => *into = from,
        _ => {}
    }
}

fn keep_opt<E: Tolerant>(into: &mut Option<E>, from: Option<E>, mode: Mode) {
    if let (Some(value), Some(old)) = (into.as_mut(), from) {
        keep(value, old, mode);
    }
}

fn carry_transition(
    into: &mut Option<LayerTransition>,
    from: &Option<LayerTransition>,
    mode: Mode,
) {
    if let (Some(value), Some(old)) = (into.as_mut(), from.as_ref()) {
        keep(&mut value.kind, old.kind, mode);
        keep_opt(&mut value.from, old.from, mode);
        keep_opt(&mut value.easing, old.easing, mode);
    }
}

fn carry_placement(into: &mut Option<Placement>, from: &Option<Placement>, mode: Mode) {
    if let (Some(value), Some(old)) = (into.as_mut(), from.as_ref()) {
        keep_opt(&mut value.anchor, old.anchor, mode);
        keep_opt(&mut value.mode, old.mode, mode);
        carry_field(&mut value.on, &old.on, mode);
        carry_field(&mut value.at, &old.at, mode);
    }
}

fn carry_motion_path(
    into: &mut Option<crate::MotionPath>,
    from: &Option<crate::MotionPath>,
    mode: Mode,
) {
    if let (Some(path), Some(old)) = (into.as_mut(), from.as_ref()) {
        // Inline `points` wins over `pathResourceID`; only put old inline
        // points back when the writer did not point the path at a resource.
        if path.path_resource_id.is_empty() {
            carry_field(&mut path.points, &old.points, mode);
        }
    }
}

fn carry_frame(into: &mut Option<ResourceFrame>, from: &Option<ResourceFrame>, mode: Mode) {
    if let (Some(value), Some(old)) = (into.as_mut(), from.as_ref()) {
        keep(&mut value.kind, old.kind, mode);
        keep(&mut value.material, old.material, mode);
    }
}

/// A field this model types that the apps' model does not read yet (the
/// beat-sync fields, docs/BEAT-SYNC.md): Fill puts it back where the copy
/// lacks it, Mirror takes the source's as it is, absence included. The
/// project's `beatClock` and a resource's `beatGrid` are the apps' own since
/// slice 9 (their editors set and clear them), so neither is carried.
fn carry_field<T: Clone>(into: &mut Option<T>, from: &Option<T>, mode: Mode) {
    match mode {
        Mode::Fill => {
            if into.is_none() {
                into.clone_from(from);
            }
        }
        Mode::Mirror => into.clone_from(from),
    }
}

/// A reveal's `sync` (the apps' model does not read it), inside a style
/// both copies hold a reveal in.
fn carry_sync(into: &mut Option<crate::TextReveal>, from: &Option<crate::TextReveal>, mode: Mode) {
    if let (Some(reveal), Some(old)) = (into.as_mut(), from.as_ref()) {
        carry_field(&mut reveal.sync, &old.sync, mode);
    }
}

fn carry_style_sync(
    into: &mut Option<crate::SubtitleStyle>,
    from: &Option<crate::SubtitleStyle>,
    mode: Mode,
) {
    if let (Some(style), Some(old)) = (into.as_mut(), from.as_ref()) {
        carry_sync(&mut style.reveal, &old.reveal, mode);
        carry_placement(&mut style.placement, &old.placement, mode);
        carry_field(&mut style.runs, &old.runs, mode);
        carry_field(&mut style.plate, &old.plate, mode);
        carry_field(&mut style.fit_width, &old.fit_width, mode);
    }
}

fn carry_layer(into: &mut ProjectLayer, from: &ProjectLayer, mode: Mode) {
    carry_map(&mut into.extra, &from.extra, &[], mode);
    carry_field(&mut into.beat_clock, &from.beat_clock, mode);
    carry_field(&mut into.speech_clock, &from.speech_clock, mode);
    carry_field(&mut into.during, &from.during, mode);
    carry_field(&mut into.captions, &from.captions, mode);
    carry_style_sync(&mut into.caption_style, &from.caption_style, mode);
    carry_field(&mut into.after, &from.after, mode);
    carry_field(&mut into.pulse, &from.pulse, mode);
    carry_field(&mut into.shake, &from.shake, mode);
    carry_field(&mut into.generated_by, &from.generated_by, mode);
    keep_opt(&mut into.blend_mode, from.blend_mode, mode);
    carry_transition(&mut into.transition_in, &from.transition_in, mode);
    carry_transition(&mut into.transition_out, &from.transition_out, mode);
    for keyframe in &mut into.keyframes {
        let Some(old) = from.keyframes.iter().find(|k| k.id == keyframe.id) else {
            continue;
        };
        carry_map(&mut keyframe.extra, &old.extra, &[], mode);
        keep_opt(&mut keyframe.easing, old.easing, mode);
        carry_placement(&mut keyframe.placement, &old.placement, mode);
        carry_motion_path(&mut keyframe.motion_path, &old.motion_path, mode);
        carry_transition(&mut keyframe.transition, &old.transition, mode);
        if let (Some(camera), Some(old)) = (keyframe.camera.as_mut(), old.camera.as_ref()) {
            keep_opt(&mut camera.framing, old.framing, mode);
            carry_motion_path(&mut camera.motion_path, &old.motion_path, mode);
        }
    }
}

fn carry_resource(into: &mut ProjectResource, from: &ProjectResource, mode: Mode) {
    carry_map(&mut into.extra, &from.extra, APP_RESOURCE_KEYS, mode);
    carry_field(&mut into.provenance, &from.provenance, mode);
    // `transcript` is the app's own now (it times a recording's words), so
    // its edits — a cleared one included — stand.
    carry_field(&mut into.generated_by, &from.generated_by, mode);
    carry_style_sync(&mut into.caption_style, &from.caption_style, mode);
    if let (Some(particles), Some(old)) = (into.particles.as_mut(), from.particles.as_ref()) {
        carry_field(&mut particles.preset, &old.preset, mode);
    }
    if let (Some(drawing), Some(old)) = (into.drawing.as_mut(), from.drawing.as_ref()) {
        carry_map(&mut drawing.extra, &old.extra, &[], mode);
        if let (Some(anchors), Some(old_anchors)) = (drawing.anchors.as_mut(), old.anchors.as_ref())
        {
            for anchor in anchors {
                if let Some(prev) = old_anchors.iter().find(|a| a.name == anchor.name) {
                    carry_map(&mut anchor.extra, &prev.extra, &[], mode);
                }
            }
        }
        if let (Some(steps), Some(old_steps)) = (drawing.steps.as_mut(), old.steps.as_ref()) {
            for (step, prev) in steps.iter_mut().zip(old_steps) {
                carry_map(&mut step.extra, &prev.extra, &[], mode);
                carry_transition(&mut step.transition, &prev.transition, mode);
            }
        }
    }
    if let (Some(composition), Some(old)) = (into.composition.as_mut(), from.composition.as_ref()) {
        carry_field(&mut composition.beat_clock, &old.beat_clock, mode);
        carry_field(&mut composition.speech_clock, &old.speech_clock, mode);
        carry_field(&mut composition.sequence, &old.sequence, mode);
        carry_field(&mut composition.flash, &old.flash, mode);
    }
    carry_frame(&mut into.frame, &from.frame, mode);
    for cut in &mut into.media_cuts {
        if let Some(old) = from.media_cuts.iter().find(|c| c.id == cut.id) {
            carry_map(&mut cut.extra, &old.extra, &[], mode);
        }
    }
    if let (Some(effects), Some(old)) = (into.audio_effects.as_mut(), from.audio_effects.as_ref()) {
        for (effect, previous) in effects.iter_mut().zip(old) {
            keep(&mut effect.kind, previous.kind, mode);
        }
    }
}

/// Every layer of a document by id: the project's, the stage members', and
/// the compositions' — ids are unique in the file.
fn layers_by_id(meta: &ProjectMetadata) -> HashMap<&str, &ProjectLayer> {
    crate::nesting::all_layers(meta)
        .into_iter()
        .map(|layer| (layer.id.as_str(), layer))
        .collect()
}

fn carry_layers(into: &mut [ProjectLayer], from: &HashMap<&str, &ProjectLayer>, mode: Mode) {
    for layer in into {
        if let Some(old) = from.get(layer.id.as_str()) {
            carry_layer(layer, old, mode);
        }
        if let Some(members) = layer.members.as_mut() {
            carry_layers(members, from, mode);
        }
    }
}

impl ProjectMetadata {
    /// Puts back what a lossy copy of `from` dropped: keys this model
    /// carries unread, and enum values it does not know that the copy
    /// rewrote as their fallback. `self` is the new copy; its own edits win.
    pub fn carry_unread_from(&mut self, from: &ProjectMetadata) {
        self.carry(from, Mode::Fill);
    }

    /// Takes `from`'s unread content as this document's, for every entity
    /// both hold: its unread keys exactly (a key it removed goes, a value it
    /// changed is its value) and its enum values where both mean the same
    /// to this build. What the apps' model reads is left alone.
    pub fn mirror_unread_from(&mut self, from: &ProjectMetadata) {
        self.carry(from, Mode::Mirror);
    }

    fn carry(&mut self, from: &ProjectMetadata, mode: Mode) {
        carry_map(&mut self.extra, &from.extra, APP_PROJECT_KEYS, mode);
        carry_map(
            &mut self.composition_settings.extra,
            &from.composition_settings.extra,
            &[],
            mode,
        );
        let settings = &mut self.composition_settings;
        let old = &from.composition_settings;
        carry_field(&mut settings.sequence, &old.sequence, mode);
        carry_field(&mut settings.speech_clock, &old.speech_clock, mode);
        carry_field(&mut settings.flash, &old.flash, mode);
        carry_sync(&mut settings.subtitle_reveal, &old.subtitle_reveal, mode);
        let old_layers = layers_by_id(from);
        carry_layers(
            self.layers.as_deref_mut().unwrap_or(&mut []),
            &old_layers,
            mode,
        );
        let old_resources: HashMap<&str, &ProjectResource> = from
            .resources
            .iter()
            .flatten()
            .map(|r| (r.id.as_str(), r))
            .collect();
        for resource in self.resources.iter_mut().flatten() {
            if let Some(old) = old_resources.get(resource.id.as_str()) {
                carry_resource(resource, old, mode);
            }
            if let Some(composition) = resource.composition.as_mut() {
                carry_layers(&mut composition.layers, &old_layers, mode);
            }
        }
        for marker in self.markers.iter_mut().flatten() {
            if let Some(old) = from.markers.iter().flatten().find(|m| m.id == marker.id) {
                keep(&mut marker.kind, old.kind, mode);
            }
        }
        for export in self.exports.iter_mut().flatten() {
            if let Some(old) = from.exports.iter().flatten().find(|e| e.id == export.id) {
                carry_map(&mut export.extra, &old.extra, &[], mode);
                keep(&mut export.kind, old.kind, mode);
            }
        }
    }
}

/// The wire schema, built once: what the format reads at every position.
fn schema() -> &'static Value {
    static SCHEMA: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    SCHEMA.get_or_init(crate::wire_schema)
}

/// The concrete shapes a schema node stands for: references followed,
/// unions opened.
fn shapes<'a>(node: &'a Value, out: &mut Vec<&'a Value>, depth: usize) {
    if depth > 12 {
        return;
    }
    if let Some(name) = node.get("$ref").and_then(Value::as_str) {
        let name = name
            .trim_start_matches("#/$defs/")
            .trim_start_matches("#/definitions/");
        let root = schema();
        if let Some(def) = root
            .get("$defs")
            .or_else(|| root.get("definitions"))
            .and_then(|d| d.get(name))
        {
            shapes(def, out, depth + 1);
        }
        return;
    }
    let mut union = false;
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(options) = node.get(key).and_then(Value::as_array) {
            union = true;
            for option in options {
                shapes(option, out, depth + 1);
            }
        }
    }
    if !union || node.get("properties").is_some() {
        out.push(node);
    }
}

/// The concrete shapes a position stands for: the union of every node
/// that describes it.
fn options_of<'a>(nodes: &[&'a Value]) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for node in nodes {
        shapes(node, &mut out, 0);
    }
    out
}

/// The keys the format reads in an object at this position.
fn known_keys<'a>(options: &[&'a Value]) -> Vec<&'a str> {
    options
        .iter()
        .filter_map(|o| o.get("properties").and_then(Value::as_object))
        .flat_map(|p| p.keys().map(String::as_str))
        .collect()
}

/// For a map (slot → binding, name → value), the shape of every value:
/// each key is the author's.
fn map_values<'a>(options: &[&'a Value]) -> Option<&'a Value> {
    options
        .iter()
        .find(|o| o.get("properties").is_none())
        .and_then(|o| o.get("additionalProperties"))
        .filter(|a| a.is_object())
}

/// Every shape that names `key` — a key two variants of a union spell
/// alike is read as either.
fn children<'a>(options: &[&'a Value], key: &str) -> Vec<&'a Value> {
    options
        .iter()
        .filter_map(|o| o.get("properties").and_then(|p| p.get(key)))
        .collect()
}

fn items<'a>(options: &[&'a Value]) -> Vec<&'a Value> {
    options.iter().filter_map(|o| o.get("items")).collect()
}

/// The apps' own keys at a position: the project's at the top, a
/// resource's wherever the shape is a resource's.
fn apps_at(known: &[&str], top: bool) -> &'static [&'static str] {
    if top {
        APP_PROJECT_KEYS
    } else if known.contains(&"kind") && known.contains(&"filename") {
        APP_RESOURCE_KEYS
    } else {
        &[]
    }
}

/// Puts back into `written` what `source` holds at the same place that the
/// format does not read there — an unknown key at ANY depth, below the
/// bags the model keeps in memory (review 2026-09-27, P3-44: the lossless
/// reader). Every writer calls it with the file it replaces, so a key a
/// newer build wrote inside a placement, a transition or a camera survives
/// an older build's save.
///
/// What it does not bring back: a field the format reads (absent means
/// the writer removed it), and the apps' own bag keys (the apps removed
/// them). Entities match by id, other array items by position, map values
/// by key.
///
/// Returns whether it put anything back — a caller re-encodes only then,
/// so a file with nothing unread keeps the writer's own key order.
pub fn keep_unread(written: &mut Value, source: &Value) -> bool {
    walk_unread(written, source, &[schema()], true)
}

fn walk_unread(written: &mut Value, source: &Value, nodes: &[&Value], top: bool) -> bool {
    let options = options_of(nodes);
    let mut kept = false;
    match (written, source) {
        (Value::Object(w), Value::Object(s)) => {
            let known = known_keys(&options);
            if known.is_empty() {
                if let Some(values) = map_values(&options) {
                    for (key, source_value) in s {
                        if let Some(value) = w.get_mut(key) {
                            kept |= walk_unread(value, source_value, &[values], false);
                        }
                    }
                }
                return kept;
            }
            let apps = apps_at(&known, top);
            for (key, source_value) in s {
                match w.get_mut(key) {
                    Some(value) => {
                        let child = children(&options, key);
                        if !child.is_empty() {
                            kept |= walk_unread(value, source_value, &child, false);
                        }
                    }
                    None => {
                        if !known.contains(&key.as_str()) && !apps.contains(&key.as_str()) {
                            w.insert(key.clone(), source_value.clone());
                            kept = true;
                        }
                    }
                }
            }
        }
        (Value::Array(w), Value::Array(s)) => {
            let item = items(&options);
            if item.is_empty() {
                return false;
            }
            // Entities by id — through an index, since a long layer can
            // hold thousands of keyframes.
            let by_id: HashMap<&str, &Value> = s
                .iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str).map(|id| (id, v)))
                .collect();
            for (index, value) in w.iter_mut().enumerate() {
                let matched = match value.get("id").and_then(Value::as_str) {
                    Some(id) => by_id.get(id).copied(),
                    None => s.get(index),
                };
                if let Some(source_value) = matched {
                    kept |= walk_unread(value, source_value, &item, false);
                }
            }
        }
        _ => {}
    }
    kept
}

/// Whether `written` holds anything this build does not read: a key the
/// format does not know at its place (other than the apps' own and an
/// editor's `$schema`), or a value a closed list does not name — exactly
/// what `keep_unread`, the bags and the tolerant enums put back.
pub fn carries_unread(written: &Value) -> bool {
    first_unread(written).is_some()
}

/// Where `written` first holds something this build does not read, as a
/// path (`layers[2].keyframes[0].placement.future`), or `None`.
pub fn first_unread(written: &Value) -> Option<String> {
    carries(written, &[schema()], true, "")
}

fn carries(value: &Value, nodes: &[&Value], top: bool, at: &str) -> Option<String> {
    let options = options_of(nodes);
    let here = |key: &str| {
        if at.is_empty() {
            key.to_string()
        } else {
            format!("{at}.{key}")
        }
    };
    match value {
        Value::Object(object) => {
            let known = known_keys(&options);
            if known.is_empty() {
                let values = map_values(&options)?;
                return object
                    .iter()
                    .find_map(|(key, v)| carries(v, &[values], false, &here(key)));
            }
            let apps = apps_at(&known, top);
            object.iter().find_map(|(key, v)| {
                if known.contains(&key.as_str()) {
                    carries(v, &children(&options, key), false, &here(key))
                } else if apps.contains(&key.as_str()) || (top && key == "$schema") {
                    None
                } else {
                    Some(here(key))
                }
            })
        }
        Value::Array(list) => {
            let item = items(&options);
            if item.is_empty() {
                return None;
            }
            list.iter()
                .enumerate()
                .find_map(|(index, v)| carries(v, &item, false, &format!("{at}[{index}]")))
        }
        Value::String(text) => unknown_value(&options, text).then(|| format!("{at} = \"{text}\"")),
        _ => None,
    }
}

/// A string a closed list does not name: every option that takes a
/// string here lists its values, and none lists this one.
fn unknown_value(options: &[&Value], text: &str) -> bool {
    let mut closed = false;
    for option in options {
        if let Some(list) = option.get("enum").and_then(Value::as_array) {
            if list.iter().any(|v| v.as_str() == Some(text)) {
                return false;
            }
            closed = true;
        } else if let Some(constant) = option.get("const") {
            if constant.as_str() == Some(text) {
                return false;
            }
            closed = true;
        } else if takes_strings(option) {
            return false;
        }
    }
    closed
}

fn takes_strings(option: &Value) -> bool {
    match option.get("type") {
        None => true,
        Some(Value::String(kind)) => kind == "string",
        Some(Value::Array(kinds)) => kinds.iter().any(|k| k.as_str() == Some("string")),
        _ => false,
    }
}

/// Stamps `written` for a reader that keeps what it carries. When the
/// file it replaces was written for lossless readers (`source` declares
/// [`crate::LOSSLESS_READER`] or later) and `written` still carries
/// content this build does not read, `minReaderVersion` is raised to at
/// least the lossless reader: a reader before it would open the file and
/// drop that content on its next save. The features' own stamp stays the
/// floor otherwise, so a file whose unread content is gone comes back
/// down. Returns whether it raised the stamp.
pub fn floor_stamp(written: &mut Value, source: &Value) -> bool {
    let declared = |v: &Value| v.get("minReaderVersion").and_then(Value::as_i64);
    if declared(source).unwrap_or(0) < crate::LOSSLESS_READER
        || declared(written).unwrap_or(0) >= crate::LOSSLESS_READER
        || !carries_unread(written)
    {
        return false;
    }
    match written.as_object_mut() {
        Some(object) => {
            object.insert(
                "minReaderVersion".into(),
                Value::from(crate::LOSSLESS_READER),
            );
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn meta(value: Value) -> ProjectMetadata {
        ProjectMetadata::from_json(&value.to_string()).unwrap()
    }

    fn document(layer_extra: bool) -> Value {
        let mut layer = json!({
            "id": "L", "name": "L", "sortIndex": 0, "kind": "image", "isEnabled": true,
            "startTime": 0, "duration": 4, "resourceID": "R", "blendMode": "hue",
            "transitionIn": { "kind": "spiral", "duration": 0.5 },
            "keyframes": [{ "id": "K", "time": 0, "easing": "bounce",
                            "placement": { "anchor": "nowhere" }, "futureKeyframe": 1 }]
        });
        if layer_extra {
            layer["futureLayer"] = json!("kept");
        }
        json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded", "trimStart": 0,
            "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": { "futureSetting": true },
            "futureTop": [1],
            "markers": [{ "id": "M", "time": 1, "kind": "bookmark" }],
            "layers": [layer],
            "resources": [{ "id": "R", "kind": "image", "filename": "a.png", "displayName": "A",
                            "addedAt": 0, "futureResource": 2,
                            "frame": { "kind": "hologram", "material": "carbon" } }]
        })
    }

    /// What a lossy copy drops comes back from the document it was made
    /// from; the copy's own edits stand.
    #[test]
    fn a_lossy_copy_gets_back_what_it_could_not_read() {
        let original = meta(document(true));
        // The copy a model without those keys or values writes: extras
        // gone, unknown values replaced by their fallbacks, one real edit.
        let mut copy = document(false);
        copy.as_object_mut().unwrap().remove("futureTop");
        copy["compositionSettings"] = json!({});
        let layer = &mut copy["layers"][0];
        layer["name"] = json!("Renamed");
        layer["blendMode"] = json!("normal");
        layer["transitionIn"]["kind"] = json!("fade");
        let keyframe = &mut layer["keyframes"][0];
        keyframe.as_object_mut().unwrap().remove("futureKeyframe");
        keyframe["easing"] = json!("linear");
        keyframe["placement"]["anchor"] = json!("center");
        copy["markers"][0]["kind"] = json!("marker");
        copy["resources"][0]
            .as_object_mut()
            .unwrap()
            .remove("futureResource");
        copy["resources"][0]["frame"] = json!({ "kind": "none", "material": "spaceBlack" });

        let mut carried = meta(copy);
        carried.carry_unread_from(&original);
        let out: Value = serde_json::from_str(&carried.to_json().unwrap()).unwrap();
        assert_eq!(out["futureTop"], json!([1]));
        assert_eq!(out["compositionSettings"]["futureSetting"], true);
        let layer = &out["layers"][0];
        assert_eq!(layer["name"], "Renamed", "the copy's own edit stands");
        assert_eq!(layer["futureLayer"], "kept");
        assert_eq!(layer["blendMode"], "hue");
        assert_eq!(layer["transitionIn"]["kind"], "spiral");
        assert_eq!(layer["keyframes"][0]["futureKeyframe"], 1);
        assert_eq!(layer["keyframes"][0]["easing"], "bounce");
        assert_eq!(layer["keyframes"][0]["placement"]["anchor"], "nowhere");
        assert_eq!(out["markers"][0]["kind"], "bookmark");
        assert_eq!(out["resources"][0]["futureResource"], 2);
        assert_eq!(out["resources"][0]["frame"]["kind"], "hologram");
        assert_eq!(out["resources"][0]["frame"]["material"], "carbon");
    }

    /// A value the copy CHANGED to something other than the fallback is an
    /// edit, and stands; an entity the copy removed stays removed.
    #[test]
    fn an_edit_or_a_removal_is_not_undone() {
        let original = meta(document(true));
        let mut copy = document(false);
        copy["layers"][0]["blendMode"] = json!("multiply");
        copy["layers"][0]["keyframes"] = json!([]);
        copy["markers"] = json!([]);
        let mut carried = meta(copy);
        carried.carry_unread_from(&original);
        let out: Value = serde_json::from_str(&carried.to_json().unwrap()).unwrap();
        assert_eq!(out["layers"][0]["blendMode"], "multiply");
        assert_eq!(out["layers"][0]["keyframes"], json!([]));
        assert!(out.get("markers").is_none() || out["markers"] == json!([]));
    }

    /// What the apps' model reads is the apps' to remove: a narration's
    /// speech the app deleted, the handles it rewrote, stay as the app
    /// wrote them — the carry is only for what the app cannot see.
    #[test]
    fn the_apps_own_keys_are_theirs() {
        let mut with = document(true);
        with["handles"] = json!({ "L": "card" });
        with["resources"][0]["speech"] = json!({ "text": "hi" });
        let original = meta(with.clone());
        let mut copy = with;
        copy["handles"] = json!({ "L": "deck" });
        copy["resources"][0]
            .as_object_mut()
            .unwrap()
            .remove("speech");
        let mut carried = meta(copy);
        carried.carry_unread_from(&original);
        let out: Value = serde_json::from_str(&carried.to_json().unwrap()).unwrap();
        assert!(
            out["resources"][0].get("speech").is_none(),
            "the app removed it: {}",
            out["resources"][0]
        );
        assert_eq!(out["handles"], json!({ "L": "deck" }));
        assert_eq!(out["resources"][0]["futureResource"], 2, "still carried");
    }

    /// A file another writer changed is the latest word on the unread
    /// content: a key it removed goes, a value it changed is its value, an
    /// unknown value it set to the fallback is the fallback — and what the
    /// apps read is left to the apps.
    #[test]
    fn a_mirror_takes_the_files_unread_content() {
        let mut with_speech = document(true);
        with_speech["resources"][0]["speech"] = json!({ "text": "mine" });
        let mut doc = meta(with_speech);
        let mut file = document(false);
        file["layers"][0]["keyframes"][0]["futureKeyframe"] = json!(2);
        file["layers"][0]["blendMode"] = json!("normal");
        file["layers"][0]["transitionIn"]["kind"] = json!("wipe");
        file["resources"][0]["frame"]["kind"] = json!("bezel");
        file["compositionSettings"] = json!({ "otherSetting": 1 });
        doc.mirror_unread_from(&meta(file));
        let out: Value = serde_json::from_str(&doc.to_json().unwrap()).unwrap();
        let layer = &out["layers"][0];
        assert!(
            layer.get("futureLayer").is_none(),
            "removed by the file: {layer}"
        );
        assert_eq!(layer["keyframes"][0]["futureKeyframe"], 2);
        assert_eq!(layer["blendMode"], "normal", "the file's explicit fallback");
        assert_eq!(
            layer["transitionIn"]["kind"], "spiral",
            "a known value differs from the document's: the apps' sync decides it"
        );
        assert_eq!(out["compositionSettings"]["otherSetting"], 1);
        assert!(out["compositionSettings"].get("futureSetting").is_none());
        assert_eq!(
            out["resources"][0]["speech"]["text"], "mine",
            "the apps' key"
        );
        assert_eq!(
            out["resources"][0]["frame"]["kind"], "bezel",
            "both unknown to this build, so both mean the fallback: the file's own value"
        );
    }

    /// A key a newer build wrote DEEP inside the document — in a
    /// keyframe's placement, a transition, a camera, a slot binding —
    /// survives a writer that does not read it; a field the format reads
    /// that the writer removed stays removed; the apps' own key the app
    /// removed stays removed; entities are matched by id.
    #[test]
    fn a_writer_keeps_what_it_does_not_read_at_any_depth() {
        let source = json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded", "trimStart": 0,
            "trimEnd": 0, "videoDuration": 0, "subtitles": [], "futureTop": 1,
            "compositionSettings": {},
            "resources": [{ "id": "R", "kind": "model", "filename": "", "displayName": "M",
                            "addedAt": 0, "speech": { "text": "x" },
                            "materials": { "Screen": { "colorHex": "FF0000", "futureSlot": 2 } } }],
            "layers": [
                { "id": "B", "name": "B", "sortIndex": 0, "kind": "background", "isEnabled": true,
                  "startTime": 0, "keyframes": [] },
                { "id": "L", "name": "L", "sortIndex": 1, "kind": "image", "isEnabled": true,
                  "startTime": 0, "duration": 2, "fadeIn": 0.5,
                  "transitionIn": { "kind": "wipe", "duration": 0.5, "futureCurve": "spring" },
                  "keyframes": [{ "id": "K", "time": 0, "transitionDuration": 0.5,
                                  "placement": { "anchor": "center", "futureInset": 12 },
                                  "camera": { "yaw": 10, "futureLens": "wide" } }] }
            ]
        });
        // What a writer that reads none of the future keys wrote: layers in
        // another order, the fade removed on purpose, the speech removed
        // by the app.
        let mut written: Value =
            serde_json::from_str(&meta(source.clone()).to_json().unwrap()).unwrap();
        written["layers"].as_array_mut().unwrap().reverse();
        let layer = written["layers"][0].as_object_mut().unwrap();
        layer.remove("fadeIn");
        written["resources"][0]
            .as_object_mut()
            .unwrap()
            .remove("speech");
        assert!(keep_unread(&mut written, &source), "it put keys back");
        let layer = &written["layers"][0];
        assert_eq!(layer["id"], "L");
        assert_eq!(layer["transitionIn"]["futureCurve"], "spring");
        assert_eq!(layer["keyframes"][0]["placement"]["futureInset"], 12);
        assert_eq!(layer["keyframes"][0]["camera"]["futureLens"], "wide");
        assert_eq!(
            written["resources"][0]["materials"]["Screen"]["futureSlot"],
            2
        );
        assert_eq!(written["futureTop"], 1);
        assert!(
            layer.get("fadeIn").is_none(),
            "a read field the writer removed stays removed"
        );
        assert!(
            written["resources"][0].get("speech").is_none(),
            "the app's key, the app's call"
        );
    }

    /// Rung 48: a file written for lossless readers that still carries
    /// what this build does not read keeps a pre-48 reader out — it would
    /// open the file and drop that on its next save. From a source before
    /// 48, or once nothing unread is left, the features' stamp stands.
    #[test]
    fn the_stamp_keeps_a_reader_that_would_drop_it_out() {
        let base = json!({ "id": "P", "name": "P", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": {}, "minReaderVersion": 1,
            "layers": [{ "id": "L", "name": "L", "sortIndex": 0, "kind": "image",
                         "isEnabled": true, "startTime": 0, "duration": 2, "keyframes": [
                            { "id": "K", "time": 0, "transitionDuration": 0.5,
                              "placement": { "anchor": "center", "future": 7 } }] }] });
        let mut source = base.clone();
        source["minReaderVersion"] = json!(48);
        assert_eq!(
            first_unread(&base).as_deref(),
            Some("layers[0].keyframes[0].placement.future")
        );

        let mut written = base.clone();
        assert!(floor_stamp(&mut written, &source));
        assert_eq!(written["minReaderVersion"], 48);

        let mut older = source.clone();
        older["minReaderVersion"] = json!(47);
        let mut written = base.clone();
        assert!(
            !floor_stamp(&mut written, &older),
            "a pre-48 source promised nothing"
        );
        assert_eq!(written["minReaderVersion"], 1);

        let mut plain = base.clone();
        plain["layers"][0]["keyframes"][0]["placement"]
            .as_object_mut()
            .unwrap()
            .remove("future");
        let mut written = plain.clone();
        assert!(
            !floor_stamp(&mut written, &source),
            "nothing unread left: back down"
        );
        assert_eq!(written["minReaderVersion"], 1);

        // A value a closed list does not name is unread too.
        let mut written = plain.clone();
        written["layers"][0]["blendMode"] = json!("futureBlend");
        assert_eq!(
            first_unread(&written).as_deref(),
            Some("layers[0].blendMode = \"futureBlend\"")
        );
        assert!(floor_stamp(&mut written, &source));
        // The apps' own keys and an editor's hint are not.
        let mut written = plain.clone();
        written["handles"] = json!({ "x": "deck" });
        written["$schema"] = json!("https://example.invalid/promo.json");
        assert_eq!(first_unread(&written), None);
    }

    /// A file with nothing unread gives nothing back, so the writer's own
    /// encoding stands byte for byte (no re-sorted keys on every save).
    #[test]
    fn nothing_unread_means_nothing_put_back() {
        let source = json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded", "trimStart": 0,
            "trimEnd": 0, "videoDuration": 0, "subtitles": [], "compositionSettings": {},
            "layers": [{ "id": "L", "name": "L", "sortIndex": 0, "kind": "image",
                         "isEnabled": true, "startTime": 0, "duration": 2, "fadeIn": 0.5,
                         "keyframes": [{ "id": "K", "time": 0, "transitionDuration": 0.5,
                                         "placement": { "anchor": "center" } }] }]
        });
        let mut written: Value =
            serde_json::from_str(&meta(source.clone()).to_json().unwrap()).unwrap();
        written["layers"][0]
            .as_object_mut()
            .unwrap()
            .remove("fadeIn");
        let before = written.clone();
        assert!(!keep_unread(&mut written, &source));
        assert_eq!(written, before);
    }

    /// Typed v0.8+ fields the apps' Swift models do not edit — art-space
    /// `placement.on`/`at`, paper-card `runs`/`plate`/`fitWidth`, particle
    /// `preset`, and inline `motionPath.points` — survive a lossy app save.
    #[test]
    fn lossy_app_save_keeps_v08_typed_fields() {
        let source = meta(json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": {},
            "resources": [
                {
                    "id": "R1", "kind": "particles", "filename": "", "displayName": "Confetti",
                    "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
                    "particles": { "preset": "confetti", "seed": 7 }
                },
                {
                    "id": "R2", "kind": "caption", "filename": "", "displayName": "Card",
                    "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
                    "captionText": "Hello",
                    "captionStyle": {
                        "runs": [{ "text": "BIG", "fontSize": 64 }],
                        "plate": "indexCard",
                        "fitWidth": 0.8,
                        "placement": { "on": "L0", "at": [0.25, 0.75] }
                    }
                }
            ],
            "layers": [
                {
                    "id": "L1", "name": "Badge", "sortIndex": 0, "kind": "image",
                    "isEnabled": true, "startTime": 0, "duration": 2,
                    "keyframes": [
                        {
                            "id": "K1", "time": 0, "transitionDuration": 0.5,
                            "placement": { "on": "L0", "at": [0.4, 0.6], "offset": [10, -5] },
                            "motionPath": { "pathResourceID": "", "points": [[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]] },
                            "camera": {
                                "yaw": 10,
                                "motionPath": { "pathResourceID": "", "points": [[0.0, 0.0], [1.0, 1.0]] }
                            }
                        },
                        {
                            "id": "K2", "time": 1, "transitionDuration": 0.5,
                            "motionPath": { "pathResourceID": "", "points": [[0.0, 0.0], [0.2, 0.8], [1.0, 0.0]] }
                        }
                    ]
                }
            ]
        }));

        // What a lossy Swift writer writes back: the v0.8+ fields omitted, and
        // K2 explicitly re-pointed at a path resource by the user.
        let mut from_app = meta(json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": {},
            "resources": [
                {
                    "id": "R1", "kind": "particles", "filename": "", "displayName": "Confetti",
                    "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
                    "particles": { "seed": 7 }
                },
                {
                    "id": "R2", "kind": "caption", "filename": "", "displayName": "Card",
                    "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
                    "captionText": "Hello",
                    "captionStyle": { "placement": {} }
                }
            ],
            "layers": [
                {
                    "id": "L1", "name": "Badge", "sortIndex": 0, "kind": "image",
                    "isEnabled": true, "startTime": 0, "duration": 2,
                    "keyframes": [
                        {
                            "id": "K1", "time": 0, "transitionDuration": 0.5,
                            "placement": { "offset": [10, -5] },
                            "motionPath": { "pathResourceID": "" },
                            "camera": {
                                "yaw": 10,
                                "motionPath": { "pathResourceID": "" }
                            }
                        },
                        {
                            "id": "K2", "time": 1, "transitionDuration": 0.5,
                            "motionPath": { "pathResourceID": "PATH_RES" }
                        }
                    ]
                }
            ]
        }));

        from_app.carry_unread_from(&source);

        let resources = from_app.resources.as_ref().unwrap();
        assert_eq!(
            resources[0].particles.as_ref().unwrap().preset.as_deref(),
            Some("confetti")
        );
        let style = resources[1].caption_style.as_ref().unwrap();
        assert_eq!(style.plate.as_deref(), Some("indexCard"));
        assert_eq!(style.fit_width, Some(0.8));
        assert_eq!(style.runs.as_ref().unwrap().len(), 1);
        assert_eq!(style.placement.as_ref().unwrap().on.as_deref(), Some("L0"));
        assert_eq!(style.placement.as_ref().unwrap().at, Some([0.25, 0.75]));

        let kf = &from_app.layers.as_ref().unwrap()[0].keyframes;
        assert_eq!(kf[0].placement.as_ref().unwrap().on.as_deref(), Some("L0"));
        assert_eq!(kf[0].placement.as_ref().unwrap().at, Some([0.4, 0.6]));
        assert_eq!(
            kf[0].motion_path.as_ref().unwrap().points,
            Some(vec![[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]])
        );
        assert_eq!(
            kf[0]
                .camera
                .as_ref()
                .unwrap()
                .motion_path
                .as_ref()
                .unwrap()
                .points,
            Some(vec![[0.0, 0.0], [1.0, 1.0]])
        );
        assert_eq!(
            kf[1].motion_path.as_ref().unwrap().points,
            None,
            "picking a path resource must not be overridden by old inline points"
        );
    }

    #[test]
    fn lossy_app_save_keeps_drawing_build_extras() {
        let source = meta(json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": {},
            "resources": [{
                "id": "D1", "kind": "drawing", "filename": "", "displayName": "Diagram",
                "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
                "drawing": {
                    "shapes": [],
                    "futureDocKey": 1,
                    "anchors": [{ "name": "a", "at": 1.0, "futureAnchorKey": "x" }],
                    "steps": [{
                        "at": "a",
                        "show": [],
                        "transition": { "kind": "futureTransition", "duration": 0.5 },
                        "futureStepKey": true
                    }]
                }
            }]
        }));
        let mut from_app = meta(json!({
            "id": "P", "name": "P", "createdAt": 0, "state": "recorded",
            "trimStart": 0, "trimEnd": 0, "videoDuration": 0, "subtitles": [],
            "compositionSettings": {},
            "resources": [{
                "id": "D1", "kind": "drawing", "filename": "", "displayName": "Diagram",
                "addedAt": 0, "imageCuts": [], "disabledAudioTrackIndices": [],
                "drawing": {
                    "shapes": [],
                    "anchors": [{ "name": "a", "at": 1.0 }],
                    "steps": [{
                        "at": "a",
                        "show": [],
                        "transition": { "kind": "fade", "duration": 0.5 }
                    }]
                }
            }]
        }));
        from_app.carry_unread_from(&source);
        let drawing = from_app.resources.as_ref().unwrap()[0]
            .drawing
            .as_ref()
            .unwrap();
        assert_eq!(drawing.extra.get("futureDocKey"), Some(&json!(1)));
        assert_eq!(
            drawing.anchors.as_ref().unwrap()[0]
                .extra
                .get("futureAnchorKey"),
            Some(&json!("x"))
        );
        let step = &drawing.steps.as_ref().unwrap()[0];
        assert_eq!(step.extra.get("futureStepKey"), Some(&json!(true)));
        assert_eq!(
            serde_json::to_value(step.transition.as_ref().unwrap().kind).unwrap(),
            json!("futureTransition")
        );
    }
}
