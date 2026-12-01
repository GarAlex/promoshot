//! Problems worth telling an author about, in the language they wrote.
//!
//! Not decode errors — those already come back from `ProjectMetadata::from_json`.
//! These are the silent corrections: a project that renders, but not the way
//! the file says. The renderer has always made them; nothing said so.

use crate::report::Report;
use crate::viewport;
use promo_model::{ProjectLayerKind, ProjectMetadata};

/// Ids are any string here — the engine never asks what shape they are, and
/// headless authors write "clip" where the apps write UUIDs. What an id must
/// be is UNIQUE: every reference resolves by it, and the apps' door mints
/// UUIDs for short ids BY VALUE, so two records sharing a spelling would
/// silently become one. Named here, where every other silent correction is.
fn duplicate_id_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let mut seen = std::collections::BTreeMap::<&str, u32>::new();
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        *seen.entry(resource.id.as_str()).or_default() += 1;
    }
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        *seen.entry(layer.id.as_str()).or_default() += 1;
        for keyframe in &layer.keyframes {
            *seen.entry(keyframe.id.as_str()).or_default() += 1;
        }
    }
    for (id, count) in seen {
        if count > 1 && !id.is_empty() {
            out.breaks(format!(
                "id \"{id}\" is used by {count} records — ids resolve references \
                 and must be unique; the app would fold these into one"
            ));
        }
    }
}

/// Every finding for `meta` that the document alone can show, in the order
/// an author would read the file, each marked with whether the project
/// still renders as written (a warning: the renderer adjusts something) or
/// not (a break: something written will not show, or does nothing where it
/// is). [`crate::report::report`] adds what needs more than the document —
/// the raw text for keys nothing reads, the folder for missing media, text
/// layout for captions against the frame.
///
/// Prose rather than codes: every caller prints it. The prefix convention —
/// `layer "NAME" at Ts: …` — matches the warnings the app already emits, so
/// the lists read as one.
pub fn findings(meta: &ProjectMetadata) -> Report {
    let mut out = Report::default();
    duplicate_id_warnings(meta, &mut out);
    duration_rule_warnings(meta, &mut out);
    palette_warnings(meta, &mut out);
    tilt_keyframe_warnings(meta, &mut out);
    material_binding_warnings(meta, &mut out);
    stage_layer_warnings(meta, &mut out);
    recipe_warnings(meta, &mut out);
    legacy_2_5d_warnings(meta, &mut out);
    morph_warnings(meta, &mut out);
    route_warnings(meta, &mut out);
    environment_warnings(meta, &mut out);
    particle_warnings(meta, &mut out);
    build_warnings(meta, &mut out);
    stage_warnings(meta, &mut out);
    placeholder_narration_warnings(meta, &mut out);
    trailing_blank_warnings(meta, &mut out);
    sound_resource_warnings(meta, &mut out);
    overshoot_warnings(meta, &mut out);
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        let honours_viewport = matches!(
            layer.kind,
            ProjectLayerKind::Image | ProjectLayerKind::Video
        );
        for keyframe in &layer.keyframes {
            let Some(window) = keyframe.viewport else {
                continue;
            };
            let at = format!("layer \"{}\" at {}s", layer.name, keyframe.time);
            if !honours_viewport {
                out.breaks(format!(
                    "{at}: viewport is ignored on a {:?} layer — only image and \
                     video layers show a window of their source",
                    layer.kind
                ));
                continue;
            }
            if let Some(slid) = viewport::out_of_bounds(window) {
                out.warn(format!(
                    "{at}: viewport {window:?} hangs outside the source — the \
                     renderer slides it back to {slid:?}, size first"
                ));
            }
        }
    }

    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        // A placement that positions or sizes an unmeasured source resolves
        // against a SQUARE — the schema says so, and now the validator does
        // too, instead of a centred 4:3 photo quietly hanging off-centre.
        // Said ONCE per layer: the guess is the resource's, however many
        // keyframes place it. (This check once sat in a second walk over
        // the layers, which repeated it once per layer in the project.)
        let placed = matches!(
            layer.kind,
            ProjectLayerKind::Image | ProjectLayerKind::Video
        ) && layer.keyframes.iter().any(|k| k.placement.is_some());
        if placed {
            let measured = layer
                .resource_id
                .as_ref()
                .and_then(|id| {
                    meta.resources
                        .as_deref()
                        .unwrap_or(&[])
                        .iter()
                        .find(|r| &r.id == id)
                })
                .is_some_and(|r| {
                    (r.pixel_width.is_some() && r.pixel_height.is_some())
                        || (r.video_natural_width.is_some() && r.video_natural_height.is_some())
                });
            if !measured {
                out.warn(format!(
                    "layer \"{}\": placement resolves against a SQUARE source — the \
                     resource stores no pixelWidth/pixelHeight (or videoNatural \
                     size), so anchoring and width use a guessed aspect",
                    layer.name
                ));
            }
        }

        // A caption placement reads anchor and offset only: the box's size
        // is the text at its fontSize plus padding, so a size field here is
        // a statement nothing reads.
        if let Some(rule) = layer
            .caption_style
            .as_ref()
            .and_then(|s| s.placement.as_ref())
        {
            if rule.sizes() {
                out.breaks(format!(
                    "layer \"{}\": captionStyle.placement sets height/width/mode — \
                     a caption's size is its fontSize; only anchor and offset are read",
                    layer.name
                ));
            }
        }
        // Two ways to say one thing, saying different things. The renderer
        // picks the richer one; nothing said so until now.
        for (side, rich, fade) in [
            ("transitionIn", &layer.transition_in, layer.fade_in),
            ("transitionOut", &layer.transition_out, layer.fade_out),
        ] {
            let shorthand = if side == "transitionIn" {
                "fadeIn"
            } else {
                "fadeOut"
            };
            if let (Some(rich), Some(seconds)) = (rich.as_ref(), fade) {
                out.breaks(format!(
                    "layer \"{}\": {shorthand} {seconds}s and {side} \"{}\" both set — \
                     {side} wins and the {shorthand} is ignored",
                    layer.name,
                    rich.kind.as_str()
                ));
            }
        }
        // A span below zero (an end word that resolved before the start
        // word, a script's subtraction gone the wrong way) is a layer that
        // never shows; the transitions' "never finishes arriving" was the
        // only hint, and without fades there was none.
        if let Some(span) = layer.duration.filter(|d| !d.is_finite() || *d < 0.0) {
            out.breaks(format!(
                "layer \"{}\": duration {span}s is negative — the layer never shows",
                layer.name
            ));
        }
        if let Some(span) = layer.duration.filter(|d| d.is_finite() && *d >= 0.0) {
            for (side, transition) in [
                ("transitionIn", crate::transition::incoming(layer)),
                ("transitionOut", crate::transition::outgoing(layer)),
            ] {
                if let Some(t) = transition {
                    if t.duration > span {
                        out.warn(format!(
                            "layer \"{}\": {side} lasts {}s but the layer is only {span}s — \
                             it never finishes arriving",
                            layer.name, t.duration
                        ));
                    }
                }
            }
        }
    }

    // A grade whose fields cannot act is a broken-looking feature: a tint
    // amount with no colour (or a colour with no amount) does nothing, and
    // a constant the keyframes override is dead weight.
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        if let Some(adjust) = &layer.adjustments {
            let has_amount = adjust.tint_amount.is_some_and(|a| a > 0.0)
                || layer.keyframes.iter().any(|k| k.tint_amount.is_some());
            if adjust.tint_hex.is_some() && !has_amount {
                out.breaks(format!(
                    "layer \"{}\": adjustments name a tintHex but no tintAmount — \
                     the gel is never applied",
                    layer.name
                ));
            }
            if has_amount && adjust.tint_hex.is_none() {
                out.breaks(format!(
                    "layer \"{}\": a tintAmount with no tintHex does nothing — \
                     name the gel's colour",
                    layer.name
                ));
            }
            let overridden = [
                (
                    adjust.saturation.is_some()
                        && layer.keyframes.iter().any(|k| k.saturation.is_some()),
                    "saturation",
                ),
                (
                    adjust.contrast.is_some()
                        && layer.keyframes.iter().any(|k| k.contrast.is_some()),
                    "contrast",
                ),
                (
                    adjust.brightness.is_some()
                        && layer.keyframes.iter().any(|k| k.brightness.is_some()),
                    "brightness",
                ),
                (
                    adjust.tint_amount.is_some()
                        && layer.keyframes.iter().any(|k| k.tint_amount.is_some()),
                    "tintAmount",
                ),
            ];
            for (both, name) in overridden {
                if both {
                    out.breaks(format!(
                        "layer \"{}\": has BOTH a constant {name} and keyframed \
                         {name} — the keyframes win and the constant is ignored",
                        layer.name
                    ));
                }
            }
        }
    }

    // A blend mode on a layer that draws no pixels does nothing.
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        if layer.blend_mode.is_some()
            && matches!(
                layer.kind,
                promo_model::ProjectLayerKind::Background | promo_model::ProjectLayerKind::Audio
            )
        {
            out.breaks(format!(
                "layer \"{}\": blendMode on a {:?} layer does nothing — only \
                 layers that draw pixels combine with anything",
                layer.name, layer.kind
            ));
        }
    }

    // A mask must point at a drawing with ink, an SVG, or a video (a
    // matte), on a layer that draws media.
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        let media = matches!(
            layer.kind,
            promo_model::ProjectLayerKind::Video | promo_model::ProjectLayerKind::Image
        );
        if let Some(rid) = layer.mask_resource_id.as_deref() {
            if !media {
                out.breaks(format!(
                    "layer \"{}\": maskResourceID on a {:?} layer does nothing — \
                     masks window video and image layers",
                    layer.name, layer.kind
                ));
            }
            match meta
                .resources
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|r| r.id == rid)
            {
                None => out.breaks(format!(
                    "layer \"{}\": maskResourceID \"{rid}\" names no resource — \
                     the layer renders unmasked",
                    layer.name
                )),
                // An SVG masks with its ink, as a drawing does.
                Some(resource) if resource.kind == promo_model::ProjectResourceKind::Vector => {}
                // A video is a MATTE: its brightness, frame by frame, keeps
                // the content — read at the content's own source time and
                // over the same frame, so it must have the content's shape.
                Some(mask) if mask.kind == promo_model::ProjectResourceKind::Video => {
                    let content = layer.resource_id.as_deref().and_then(|id| {
                        meta.resources
                            .as_deref()
                            .unwrap_or(&[])
                            .iter()
                            .find(|r| r.id == id)
                    });
                    let aspect = |r: &promo_model::ProjectResource| match (
                        r.video_natural_width.or(r.pixel_width),
                        r.video_natural_height.or(r.pixel_height),
                    ) {
                        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(w / h),
                        _ => None,
                    };
                    if let (Some(a), Some(b)) = (content.and_then(aspect), aspect(mask)) {
                        if (a / b - 1.0).abs() > 0.01 {
                            out.breaks(format!(
                                "layer \"{}\": matte \"{}\" is {:.3}:1 but the content is \
                                 {:.3}:1 — a matte is stretched over the content's own \
                                 frame, so the cut-out lands off the subject",
                                layer.name, mask.display_name, b, a
                            ));
                        }
                    }
                    let flies = layer.keyframes.iter().any(|k| {
                        k.mask_offset_x.is_some()
                            || k.mask_offset_y.is_some()
                            || k.mask_zoom.is_some()
                            || k.mask_rotation.is_some()
                    });
                    if flies {
                        out.breaks(format!(
                            "layer \"{}\": mask placement keyframes on a matte do \
                             nothing — a matte rides the content, it has no window to fly",
                            layer.name
                        ));
                    }
                }
                Some(resource) => match resource.drawing.as_ref() {
                    None => out.breaks(format!(
                        "layer \"{}\": mask resource \"{}\" is {:?}, not a drawing, an SVG \
                         or a video — the layer renders unmasked",
                        layer.name, resource.display_name, resource.kind
                    )),
                    Some(doc) if doc.shapes.is_empty() => out.breaks(format!(
                        "layer \"{}\": mask drawing \"{}\" has no shapes — no ink, \
                         no window, the layer renders unmasked",
                        layer.name, resource.display_name
                    )),
                    Some(_) => {}
                },
            }
        } else if layer.mask_inverted.is_some() {
            out.breaks(format!(
                "layer \"{}\": maskInverted without a maskResourceID does nothing",
                layer.name
            ));
        }
        // Placement keyframes fly the window; with no window they fly nothing.
        let flies = layer.keyframes.iter().any(|k| {
            k.mask_offset_x.is_some()
                || k.mask_offset_y.is_some()
                || k.mask_zoom.is_some()
                || k.mask_rotation.is_some()
        });
        if flies && layer.mask_resource_id.is_none() {
            out.breaks(format!(
                "layer \"{}\": mask placement keyframes without a maskResourceID \
                 do nothing — there is no window to fly",
                layer.name
            ));
        }
        for keyframe in &layer.keyframes {
            if keyframe.mask_zoom.is_some_and(|z| z <= 0.0) {
                out.breaks(format!(
                    "layer \"{}\": maskZoom {} at {}s — zero or negative collapses \
                     the window; the renderer clamps it to nearly nothing",
                    layer.name,
                    keyframe.mask_zoom.unwrap_or_default(),
                    keyframe.time
                ));
            }
        }
    }

    // Short ids stopped being a trap when the app grew its minting door:
    // every non-UUID id is swapped for a fresh UUID on adoption, references
    // remapped through one map. The warning that lived here — "the app will
    // refuse to open the project" — became FALSE that day, and a validator
    // that cries wolf teaches people to stop reading it. What remains true
    // is uniqueness, and duplicate_id_warnings above names that.

    // A shutter is a fraction of one frame interval, open (0, 1]. Zero or
    // negative does nothing, and more than 1 is a shutter open longer than
    // the frame it exposes — the engine clamps it, so say so here rather
    // than let two projects with different numbers render the same.
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        for keyframe in &layer.keyframes {
            if let Some(shutter) = keyframe.shutter {
                if !(0.0..=1.0).contains(&shutter) {
                    out.warn(format!(
                        "layer \"{}\": keyframe shutter {} is outside 0..1 — the \
                         renderer clamps it (0 = sharp, 1 = 360 degrees)",
                        layer.name, shutter
                    ));
                }
            }
        }
        if layer.motion_blur.is_some() && layer.keyframes.iter().any(|k| k.shutter.is_some()) {
            out.breaks(format!(
                "layer \"{}\": has BOTH motionBlur and keyframed shutters — the \
                 keyframes win and the constant is ignored",
                layer.name
            ));
        }
        if let Some(blur) = &layer.motion_blur {
            if blur.shutter <= 0.0 {
                out.breaks(format!(
                    "layer \"{}\": motionBlur shutter {} does nothing — use 0.5 \
                     for the classic 180 degrees, or drop the field",
                    layer.name, blur.shutter
                ));
            } else if blur.shutter > 1.0 {
                out.warn(format!(
                    "layer \"{}\": motionBlur shutter {} is longer than the frame \
                     — the renderer clamps it to 1 (360 degrees)",
                    layer.name, blur.shutter
                ));
            }
        }
    }

    // A reveal states its pace one way or the other. Both is not an error —
    // the total wins — but it is certainly not what the author meant.
    let mut reveal_conflict = |where_: String, reveal: &promo_model::TextReveal| {
        if let (Some(per), Some(total)) = (reveal.seconds_per, reveal.seconds) {
            out.breaks(format!(
                "{where_}: reveal states secondsPer {per} AND seconds {total} — \
                 the total wins and the rate is ignored"
            ));
        }
        // An arrival time on a mode that has no arrival is a setting that
        // does nothing, which reads as a broken feature rather than a
        // mode that was never changed.
        if reveal.unit_seconds.is_some() && !reveal.animates() {
            out.breaks(format!(
                "{where_}: reveal sets unitSeconds but mode {} has no arrival — \
                 use fade, rise or scale, or drop it",
                reveal.mode.as_str()
            ));
        }
        if reveal.rise.is_some() && reveal.mode != promo_model::RevealMode::Rise {
            out.breaks(format!(
                "{where_}: reveal sets rise but mode is {} — it only travels in \
                 rise mode",
                reveal.mode.as_str()
            ));
        }
    };
    if let Some(reveal) = meta.composition_settings.subtitle_reveal.as_ref() {
        reveal_conflict("compositionSettings.subtitleReveal".into(), reveal);
    }
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        if let Some(reveal) = layer
            .caption_style
            .as_ref()
            .and_then(|style| style.reveal.as_ref())
        {
            reveal_conflict(format!("layer \"{}\"", layer.name), reveal);
        }
    }
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        if let Some(reveal) = resource
            .caption_style
            .as_ref()
            .and_then(|style| style.reveal.as_ref())
        {
            reveal_conflict(format!("caption \"{}\"", resource.display_name), reveal);
        }
    }

    wrong_level_warnings(meta, &mut out);
    floor_warnings(meta, &mut out);
    transport_warnings(meta, &mut out);
    duck_warnings(meta, &mut out);
    framing_on_model_layers(meta, &mut out);
    swap_warnings(meta, &mut out);
    placement_no_ops(meta, &mut out);
    caption_cards(meta, &mut out);
    caption_no_ops(meta, &mut out);
    filename_no_ops(meta, &mut out);
    let required = meta.minimum_reader_version();
    match meta.min_reader_version {
        Some(declared) if declared >= required => {}
        Some(declared) => out.warn(format!(
            "this project declares \"minReaderVersion\": {declared} but uses \
             features that need {required} — an older reader would open it and \
             drop them on its next save"
        )),
        None if required > 1 => out.warn(format!(
            "this project uses features that need \"minReaderVersion\": \
             {required}, which it does not declare — an older reader would open \
             it and drop them on its next save"
        )),
        None => {}
    }
    if let Some(declared) = meta
        .min_reader_version
        .filter(|v| *v > promo_model::READER_VERSION)
    {
        out.warn(format!(
            "this project declares \"minReaderVersion\": {declared}, newer than this \
             build reads ({}) — it renders and inspects here, but only a newer build \
             may edit it, and what this build does not read is not drawn",
            promo_model::READER_VERSION
        ));
    }
    out
}

/// Every finding's message, breaks and warnings alike, in reading order —
/// the list the editor's banner shows and the older callers print.
/// A narration standing in as silence (`speech.placeholder`): its length
/// is an estimate and it exports SILENT until it is voiced — said, so
/// nobody ships a mute film thinking it speaks.
fn placeholder_narration_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        let Some(speech) = resource.extra.get("speech") else {
            continue;
        };
        if speech
            .get("placeholder")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            continue;
        }
        let provider = speech
            .get("provider")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("openai");
        out.warn(format!(
            "narration \"{}\" is a silent placeholder (estimated {:.1}s) — it exports silent \
             until voiced: add a {provider} key and run promo_speak (or generate it in the app)",
            resource.display_name,
            resource.duration.unwrap_or(0.0)
        ));
    }
}

/// An audio layer whose resource has no sound to give: an image, a
/// drawing, a caption… (a video's sound track plays, issue #17, and a
/// composition's sound is its layers'). Whether a video HAS a sound track
/// is the media's answer, not the file's — the CLI's open measures it
/// (`BeatGrids::silent_media`) and the report names a silent one.
fn sound_resource_warnings(meta: &ProjectMetadata, out: &mut Report) {
    use promo_model::ProjectResourceKind as R;
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for layer in promo_model::nesting::all_layers(meta) {
        if layer.kind != ProjectLayerKind::Audio {
            continue;
        }
        let Some(resource) = layer
            .resource_id
            .as_deref()
            .and_then(|id| resources.iter().find(|r| r.id == id))
        else {
            continue; // a missing resource is named elsewhere
        };
        if matches!(resource.kind, R::Audio | R::Video | R::Composition) {
            continue;
        }
        out.breaks(format!(
            "layer \"{}\" is an audio layer on \"{}\" (kind {}), which has no sound \
             — it plays nothing; an audio layer plays an audio or video resource",
            layer.name,
            resource.display_name,
            resource.kind.as_str()
        ));
    }
}

/// The project running on past everything it shows: the composition's end
/// (its stored length, or a background's) more than half a frame after the
/// last picture, caption or drawing ends — seconds of nothing, usually a
/// stored length from before the music re-timed the edit.
fn trailing_blank_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let layers = meta.layers.as_deref().unwrap_or(&[]);
    let visible = |l: &&promo_model::ProjectLayer| {
        l.is_enabled
            && l.generated_by.is_none()
            && !matches!(
                l.kind,
                ProjectLayerKind::Background | ProjectLayerKind::Audio
            )
    };
    // An open-ended picture lasts to the end, whatever the end is.
    if layers.iter().filter(visible).any(|l| l.duration.is_none()) {
        return;
    }
    let content = layers
        .iter()
        .filter(visible)
        .filter_map(|l| l.duration.map(|d| l.start_time + d))
        .fold(f64::NEG_INFINITY, f64::max);
    if !content.is_finite() {
        return;
    }
    let end = crate::composition_duration(meta);
    let half_frame = 0.5
        / meta
            .composition_settings
            .fps
            .filter(|f| *f > 0.0)
            .unwrap_or(30.0);
    if end <= content + half_frame {
        return;
    }
    // What holds the end out — each one has to come in for the project to
    // end with its content: the stored length, a background, the sound.
    let mut holding: Vec<String> = Vec::new();
    if meta.video_duration > content + half_frame {
        holding.push(format!(
            "videoDuration and trimEnd ({:.3} s) to {content:.3}",
            meta.video_duration
        ));
    }
    for layer in layers {
        let Some(d) = layer.duration else { continue };
        let ends = layer.start_time + d;
        // A generated layer (a beat flash) lasts as long as the project
        // does and follows it in; only what a person set holds the end.
        if !visible(&layer) && layer.generated_by.is_none() && ends > content + half_frame {
            let what = match layer.kind {
                ProjectLayerKind::Background => "background",
                ProjectLayerKind::Audio => "sound",
                _ => "layer",
            };
            holding.push(format!(
                "the {what} \"{}\" (ends {ends:.3} s) to end at {content:.3} — a duration of \
                 {:.3}",
                layer.name,
                (content - layer.start_time).max(0.0)
            ));
        }
    }
    out.warn(format!(
        "the project runs to {end:.2} s, but its last picture ends at {content:.2} s — {:.2} s \
         of nothing at the end; to end with the content set {}",
        end - content,
        if holding.is_empty() {
            "the end to it".to_string()
        } else {
            holding.join(", and ")
        }
    ));
}

/// Drawing builds (core-private docs/DRAWING-BUILDS.md): what the build
/// itself gets wrong, and what a layer showing it sets that it lacks — an
/// anchor the drawing does not declare, a value that is not seconds (a word
/// or a beat, which this build does not read yet), anchors on a drawing
/// that is no build — and a build used as a mask, which masks with its
/// finished picture.
fn build_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for resource in resources {
        if let Some(doc) = resource.drawing.as_ref() {
            for problem in doc.build_problems() {
                out.warn(format!("drawing \"{}\": {problem}", resource.display_name));
            }
        }
    }
    for layer in promo_model::nesting::all_layers(meta) {
        let doc = layer
            .resource_id
            .as_deref()
            .and_then(|id| resources.iter().find(|r| r.id == id))
            .and_then(|r| r.drawing.as_ref());
        if let Some(mask) = layer
            .mask_resource_id
            .as_deref()
            .and_then(|id| resources.iter().find(|r| r.id == id))
            .filter(|r| r.drawing.as_ref().is_some_and(|d| d.is_build()))
        {
            out.warn(format!(
                "layer \"{}\": its mask \"{}\" is a drawing build; a mask is its finished \
                 picture, every step shown",
                layer.name, mask.display_name
            ));
        }
        let Some(set) = layer.anchors.as_ref() else {
            continue;
        };
        let Some(doc) = doc.filter(|d| d.is_build()) else {
            out.warn(format!(
                "layer \"{}\": sets anchors, but what it shows is no drawing build; they do \
                 nothing",
                layer.name
            ));
            continue;
        };
        let declared: Vec<&str> = doc
            .anchors
            .iter()
            .flatten()
            .map(|a| a.name.as_str())
            .collect();
        for (name, value) in set {
            if !declared.contains(&name.as_str()) {
                out.warn(format!(
                    "layer \"{}\": sets anchor \"{name}\", which its drawing does not declare \
                     ({})",
                    layer.name,
                    if declared.is_empty() {
                        "it declares none".to_string()
                    } else {
                        declared.join(", ")
                    }
                ));
            } else if !value.is_number() {
                out.warn(format!(
                    "layer \"{}\": anchor \"{name}\" is {value}, not seconds — this build \
                     reads seconds only, so the drawing's own time stands",
                    layer.name
                ));
            }
        }
        let times = doc.build_times(&|n| promo_model::build::anchor_seconds(Some(set), n));
        if times.anchors.windows(2).any(|w| w[1].1 < w[0].1) {
            out.warn(format!(
                "layer \"{}\": its anchors put the drawing's moments out of order ({}); the \
                 steps play in time order",
                layer.name,
                times
                    .anchors
                    .iter()
                    .map(|(n, t)| format!("{n} {t:.2} s"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
}

pub fn warnings(meta: &ProjectMetadata) -> Vec<String> {
    findings(meta).messages()
}

/// Every layer a keyframe placement can place, with the canvas it places
/// on: the project's layers on the project canvas, a nested composition's
/// on its own. A layer standing in a stage is left out — inside a stage its
/// placement is ignored, which the stage checks already say.
fn placeable_layers(meta: &ProjectMetadata) -> Vec<(&promo_model::ProjectLayer, (f64, f64))> {
    let settings = &meta.composition_settings;
    let mut out: Vec<(&promo_model::ProjectLayer, (f64, f64))> = meta
        .layers
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|layer| layer.stage.is_none())
        .map(|layer| (layer, (settings.canvas_width, settings.canvas_height)))
        .collect();
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        if let Some(composition) = resource.composition.as_ref() {
            out.extend(
                composition
                    .layers
                    .iter()
                    .filter(|layer| layer.stage.is_none())
                    .map(|layer| (layer, (composition.canvas_width, composition.canvas_height))),
            );
        }
    }
    out
}

/// A placement's quiet losers (review 2026-09-27, P1-19; the app's
/// validate said some of this, the core's said none of it, so a CLI-only
/// agent met none of it). The rule decides the POSITION, so shifts beside
/// it do nothing; a rule that SIZES decides the zoom too; of height, width
/// and mode the first one given wins; and the numbers are canvas pixels,
/// so a height of 0.42 — a fraction, meant as 42% — draws nothing at all.
/// A card's paper and type (issue #42): a plate this build does not draw,
/// a fit that is not a fraction, and words written twice — runs and a
/// `captionText` that says something else, which is not drawn.
fn caption_cards(meta: &ProjectMetadata, out: &mut Report) {
    let styles = promo_model::nesting::all_layers(meta)
        .into_iter()
        .filter_map(|l| {
            Some((
                l.name.clone(),
                l.caption_style.as_ref()?,
                l.caption_text.as_deref(),
            ))
        })
        .chain(meta.resources.iter().flatten().filter_map(|r| {
            Some((
                r.display_name.clone(),
                r.caption_style.as_ref()?,
                r.caption_text.as_deref(),
            ))
        }))
        .collect::<Vec<_>>();
    for (name, style, text) in styles {
        if let Some(plate) = style.plate.as_deref() {
            if promo_text::Plate::parse(plate).is_none() {
                out.breaks(format!(
                    "caption \"{name}\": plate \"{plate}\" is not one — indexCard, tag or \
                     tape; the flat panel is drawn"
                ));
            }
        }
        if let Some(fit) = style.fit_width {
            if !(fit > 0.0 && fit <= 1.0) {
                out.breaks(format!(
                    "caption \"{name}\": fitWidth {fit} is a fraction of the canvas width, \
                     above 0 and at most 1; it is ignored"
                ));
            }
        }
        if let (Some(runs), Some(text)) = (style.runs_text(), text) {
            let said = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.trim().is_empty() && said(text) != said(&runs) {
                out.warn(format!(
                    "caption \"{name}\": its runs are what is drawn — captionText \
                     \"{text}\" is not; make it the same words or leave it out"
                ));
            }
        }
    }
}

fn placement_no_ops(meta: &ProjectMetadata, out: &mut Report) {
    for (layer, (canvas_width, canvas_height)) in placeable_layers(meta) {
        for keyframe in &layer.keyframes {
            let Some(rule) = keyframe.placement.as_ref() else {
                continue;
            };
            let at = format!("layer \"{}\" at {}s", layer.name, keyframe.time);
            // On another layer's art (issue #28): it must name a picture
            // layer and a point, or the box stays in canvas space.
            if rule.on.is_some() || rule.at.is_some() {
                let host = rule.on.as_deref().and_then(|id| {
                    promo_model::nesting::all_layers(meta)
                        .into_iter()
                        .find(|l| l.id == id)
                });
                let fault = match (&rule.on, rule.at, host) {
                    (None, _, _) => {
                        Some("`at` needs `on`, the scene layer it is a point of".into())
                    }
                    (Some(_), None, _) => {
                        Some("`on` needs `at`, a point of that layer's art".into())
                    }
                    (Some(id), _, None) => Some(format!("`on` names \"{id}\", which is no layer")),
                    (Some(_), _, Some(h)) if h.id == layer.id => {
                        Some("`on` names the layer itself".into())
                    }
                    (Some(_), _, Some(h))
                        if !matches!(h.kind, ProjectLayerKind::Image | ProjectLayerKind::Video) =>
                    {
                        Some(format!(
                            "`on` names \"{}\", a {} layer — only an image or video has art to \
                             sit on",
                            h.name,
                            h.kind.as_str()
                        ))
                    }
                    _ => None,
                };
                if let Some(fault) = fault {
                    out.breaks(format!("{at}: {fault}; the box stays in canvas space"));
                }
                if layer.kind == ProjectLayerKind::Caption {
                    out.breaks(format!(
                        "{at}: a caption does not sit on art — `on`/`at` do nothing on it"
                    ));
                }
            }
            match layer.kind {
                // A caption's keyframes place its box (anchor and offset,
                // blended between keyframes); its size is its fontSize.
                ProjectLayerKind::Caption => {
                    if rule.sizes() {
                        out.breaks(format!(
                            "{at}: a caption's placement reads anchor and offset only — its \
                             size is its fontSize, so height/width/mode do nothing"
                        ));
                    }
                    continue;
                }
                ProjectLayerKind::Background | ProjectLayerKind::Audio => {
                    out.breaks(format!(
                        "{at}: placement does nothing on a {} layer — nothing is drawn to place",
                        layer.kind.as_str()
                    ));
                    continue;
                }
                _ => {}
            }
            let given: Vec<&str> = [
                (rule.height.is_some(), "height"),
                (rule.width.is_some(), "width"),
                (rule.mode.is_some(), "mode"),
            ]
            .into_iter()
            .filter_map(|(set, name)| set.then_some(name))
            .collect();
            if given.len() > 1 {
                out.breaks(format!(
                    "{at}: placement gives {} — {} wins and the rest do nothing \
                     (height wins over width, width over mode)",
                    given.join(" and "),
                    given[0]
                ));
            }
            if keyframe.horizontal_shift.is_some() || keyframe.vertical_shift.is_some() {
                out.breaks(format!(
                    "{at}: horizontalShift/verticalShift beside a placement do nothing — the \
                     placement's anchor and offset place the layer"
                ));
            }
            if keyframe.zoom.is_some() && rule.sizes() {
                out.breaks(format!(
                    "{at}: zoom beside a placement that sets {} does nothing — the placement \
                     sizes the layer",
                    given[0]
                ));
            }
            for (name, value, span, extent) in [
                ("height", rule.height, canvas_height, "tall"),
                ("width", rule.width, canvas_width, "wide"),
            ] {
                let Some(value) = value else { continue };
                if value >= 1.0 {
                    continue;
                }
                let meant = if value > 0.0 {
                    format!(
                        "; for {}% of the canvas write {}",
                        (value * 100.0).round(),
                        (value * span).round()
                    )
                } else {
                    String::new()
                };
                out.breaks(format!(
                    "{at}: placement {name} {value} is in canvas pixels — the layer is drawn \
                     less than a pixel {extent}, which shows nothing{meant}"
                ));
            }
        }
    }
}

/// What a caption's keyframes cannot do. Shifts move a caption through its
/// MARGINS, and a caption with a placement — its style's or its
/// keyframes' — is not positioned by margins: `verticalShift` does nothing,
/// and `horizontalShift` only moves where the words wrap. A caption's
/// `zoom` is the old spelling of `fontSize` — points, not a factor — so
/// `zoom: 1.2` draws the words 1.2 pt tall.
fn caption_no_ops(meta: &ProjectMetadata, out: &mut Report) {
    for (layer, _) in placeable_layers(meta) {
        if layer.kind != ProjectLayerKind::Caption {
            continue;
        }
        let style = meta.caption_style_for(layer);
        let placed = style.as_ref().is_some_and(|s| s.placement.is_some())
            || layer.keyframes.iter().any(|k| k.placement.is_some());
        // The app pins a caption keyframe's margins to the style's own when
        // it creates one (a keyframe falls back to the BASE style, not to
        // the previous keyframe), so a keyed margin equal to the base says
        // nothing and is no finding. One that differs was meant to move it.
        let base = crate::caption::caption_style(style.as_ref(), &meta.composition_settings);
        let differs = |value: Option<f64>, base: f64| value.is_some_and(|v| (v - base).abs() > 0.5);
        if placed
            && layer
                .keyframes
                .iter()
                .any(|k| differs(k.vertical_shift, base.vertical_margin))
        {
            out.breaks(format!(
                "layer \"{}\": verticalShift moves a caption through its top margin, and its \
                 placement fixes the box — the shift does nothing; key the placement's offset",
                layer.name
            ));
        }
        if placed
            && layer
                .keyframes
                .iter()
                .any(|k| differs(k.horizontal_shift, base.left_margin))
        {
            out.warn(format!(
                "layer \"{}\": horizontalShift does not move a placed caption — it sets the \
                 left margin, which only decides where the words wrap; key the placement's \
                 offset to move it",
                layer.name
            ));
        }
        for keyframe in &layer.keyframes {
            let Some(zoom) = keyframe.zoom else { continue };
            if keyframe.font_size.is_none() && zoom < 6.0 {
                out.breaks(format!(
                    "layer \"{}\" at {}s: zoom on a caption is its font size in points (the old \
                     spelling of fontSize) — zoom {zoom} draws the words {zoom} pt tall; write \
                     fontSize",
                    layer.name, keyframe.time
                ));
            }
        }
    }
}

/// A filename is the bare name of a file in `Resources/`. Written with the
/// folder — `Resources/tone.wav` — it is looked for at
/// `Resources/Resources/tone.wav`, by the app and the CLI alike, and
/// whatever plays it renders nothing (review 2026-09-27: an agent's audio
/// and its images both vanished this way).
fn filename_no_ops(meta: &ProjectMetadata, out: &mut Report) {
    let bare = |name: &str| name.rsplit(['/', '\\']).next().unwrap_or(name).to_string();
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        if resource.filename.contains(['/', '\\']) {
            out.breaks(format!(
                "resource \"{}\": filename \"{}\" names a folder — a filename is the bare name \
                 of a file in Resources/ (\"{}\"); as written nothing finds it, and whatever \
                 plays it renders nothing",
                resource.display_name,
                resource.filename,
                bare(&resource.filename)
            ));
        }
        for cut in &resource.image_cuts {
            if cut.filename.contains(['/', '\\']) {
                out.breaks(format!(
                    "resource \"{}\": image cut filename \"{}\" names a folder — write the bare \
                     name (\"{}\"); as written the cut shows nothing",
                    resource.display_name,
                    cut.filename,
                    bare(&cut.filename)
                ));
            }
        }
    }
}

/// A floor word (rung 45) the vocabulary lacks is named with the words
/// that exist; a floor on a layer that is neither a stage layer nor a
/// flat stage's member does nothing, and is named so.
/// The consumer's transport (rung 47) on material that has no clock: a
/// still, a caption, a drawing, a background have nothing to pause or
/// seek, so the keyframe's `sourceTime` or `playback` does nothing there.
fn transport_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for layer in promo_model::nesting::all_layers(meta) {
        let clocked = matches!(
            layer.kind,
            promo_model::ProjectLayerKind::Video
                | promo_model::ProjectLayerKind::Audio
                | promo_model::ProjectLayerKind::Model
        ) || (layer.kind == promo_model::ProjectLayerKind::Image && {
            // A sprite sheet runs on the layer's clock, and so does a clip
            // or a composition an image layer swaps to.
            let resources = meta.resources.as_deref().unwrap_or(&[]);
            layer
                .resource_id
                .iter()
                .chain(
                    layer
                        .keyframes
                        .iter()
                        .filter_map(|k| k.resource_id.as_ref()),
                )
                .any(|id| {
                    resources.iter().any(|r| {
                        &r.id == id
                            && (r.sprite.is_some()
                                || matches!(
                                    r.kind,
                                    promo_model::ProjectResourceKind::Video
                                        | promo_model::ProjectResourceKind::Composition
                                ))
                    })
                })
        });
        if clocked {
            continue;
        }
        for k in &layer.keyframes {
            if k.source_time.is_some() || k.playback.is_some() {
                out.breaks(format!(
                    "layer \"{}\" keyframe at {}s carries sourceTime/playback, but a {:?} \
                     layer plays nothing with a clock — it is ignored; the transport is \
                     for a video, an audio, a clip or composition on a video or image \
                     layer, a sprite, or a model's screen",
                    layer.name, k.time, layer.kind
                ));
                break;
            }
        }
    }
}

/// A duck setting nothing reads (`duckDb`/`duckRamp` on a layer without
/// `audioFocus`), or one the mixer clamps.
fn duck_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for layer in promo_model::nesting::all_layers(meta) {
        if layer.duck_db.is_none() && layer.duck_ramp.is_none() {
            continue;
        }
        if !layer.is_audio_focused() {
            out.breaks(format!(
                "layer \"{}\" sets duckDb/duckRamp without \"audioFocus\": true — ignored; \
                 the duck belongs on the layer that ducks the others",
                layer.name
            ));
            continue;
        }
        if let Some(db) = layer.duck_db.filter(|d| !(-60.0..=0.0).contains(d)) {
            out.warn(format!(
                "layer \"{}\" duckDb {db} is clamped to -60…0 dB (a duck only lowers)",
                layer.name
            ));
        }
        if let Some(ramp) = layer.duck_ramp.filter(|r| !(0.0..=5.0).contains(r)) {
            out.warn(format!(
                "layer \"{}\" duckRamp {ramp} is clamped to 0…5 seconds",
                layer.name
            ));
        }
    }
}

/// A swap the layer would silently ignore: a keyframe `resourceID` naming a
/// resource of a kind this layer cannot show — a composition on an image
/// layer, a video on a video layer, a picture on a caption. Named here, so
/// a deck that never switches says why.
fn swap_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for layer in promo_model::nesting::all_layers(meta) {
        for k in &layer.keyframes {
            let Some(id) = k.resource_id.as_deref() else {
                continue;
            };
            let Some(named) = resources.iter().find(|r| r.id == id) else {
                continue; // a missing resource is named elsewhere
            };
            if crate::sprite::swappable(layer, id, resources).is_some() {
                continue;
            }
            let hint = match named.kind {
                promo_model::ProjectResourceKind::Video
                | promo_model::ProjectResourceKind::Image
                | promo_model::ProjectResourceKind::Composition => {
                    "; a picture — a video, an image or a composition — is swapped to by a video or image layer"
                }
                _ => "",
            };
            out.breaks(format!(
                "layer \"{}\" keyframe at {}s swaps to \"{}\" ({:?}), which a {:?} layer \
                 cannot show — the swap is ignored{hint}",
                layer.name, k.time, named.display_name, named.kind, layer.kind
            ));
        }
    }
}

fn floor_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for layer in promo_model::nesting::all_layers(meta) {
        let Some(word) = layer.floor.as_deref() else {
            continue;
        };
        if promo_model::Floor::parse(word).is_none() {
            out.breaks(format!(
                "layer \"{}\" has floor \"{word}\", which is not one — {}; none is used",
                layer.name,
                promo_model::Floor::NAMES.join(", ")
            ));
        }
        if layer.kind != promo_model::ProjectLayerKind::Stage && layer.stage.is_none() {
            out.breaks(format!(
                "layer \"{}\" has a floor but is not a stage; a floor is what a stage's \
                 bodies stand on and does nothing here",
                layer.name
            ));
        }
    }
}

/// A field written at the wrong level is not an error to the parser — it
/// survives as an unknown key and is ignored — so the picture it was meant
/// to change stays as it was and nothing says why. These are the ones a
/// model author reaches for: `materials` on the layer instead of the
/// resource, a `camera` on the layer instead of a keyframe.
const RESOURCE_ONLY: [&str; 3] = ["materials", "clips", "boundsRadius"];
const KEYFRAME_ONLY: [&str; 5] = ["camera", "light", "stageOffset", "depth", "clip"];
/// Keys a top-level layer's bag may hold that [`wrong_level_warnings`]
/// names in words written for them — the report's generic "not read here"
/// leaves these to it.
pub(crate) const LAYER_WRONG_LEVEL: [&str; 8] = [
    "materials",
    "clips",
    "boundsRadius",
    "camera",
    "light",
    "stageOffset",
    "depth",
    "clip",
];
/// The same, for a resource's bag.
pub(crate) const RESOURCE_WRONG_LEVEL: [&str; 6] =
    ["camera", "light", "stageOffset", "depth", "clip", "stage"];

fn wrong_level_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        for key in RESOURCE_ONLY {
            if layer.extra.contains_key(key) {
                out.breaks(format!(
                    "layer \"{}\" carries \"{key}\", which belongs on the model \
                     RESOURCE it plays (resources[].{key}) — nothing reads it here; \
                     the file keeps it, and it does nothing",
                    layer.name
                ));
            }
        }
        for key in KEYFRAME_ONLY {
            if layer.extra.contains_key(key) {
                out.breaks(format!(
                    "layer \"{}\" carries \"{key}\" at the layer level — it belongs \
                     on a KEYFRAME of the layer (keyframes[].{key}); nothing reads \
                     it here — the file keeps it, and it does nothing",
                    layer.name
                ));
            }
        }
    }
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        for key in KEYFRAME_ONLY {
            if resource.extra.contains_key(key) {
                out.breaks(format!(
                    "resource \"{}\" carries \"{key}\", which belongs on a keyframe \
                     of the layer that plays it (layers[].keyframes[].{key}) — nothing \
                     reads it here; the file keeps it, and it does nothing",
                    resource.display_name
                ));
            }
        }
        if resource.extra.contains_key("stage") {
            out.breaks(format!(
                "resource \"{}\" carries \"stage\", which belongs on the layer that \
                 plays it (layers[].stage) — nothing reads it here; the file keeps \
                 it, and it does nothing",
                resource.display_name
            ));
        }
    }
}

/// A duration rule wired to nothing does nothing, and says so here rather
/// than letting the author wonder why the slide never waits.
/// Colour references the palette does not define, and a palette resource
/// the settings copy has drifted from.
///
/// Walked over the SERIALIZED document rather than field by field, so it
/// cannot fall behind the model: every `*Hex` string the file writes is
/// checked, fields added since this was written included. The palette's own
/// entries are skipped — they are the definitions references point at, not
/// uses of a colour.
/// The one seam left in the slab bake (issue #6): every host draws the
/// device frame now, but at the resource's STORED tilt — only the apps
/// re-bake per frame when keyframes animate `tiltX`/`tiltY`. Layout follows
/// the keyframed angle everywhere, so a headless render of an animated
/// tilt holds one angle inside a moving box. Say so, before someone reads
/// it in pixels.
/// A stage (rung 30) is drawn by its FIRST member: that member must be a
/// model, image or video (the picture rides its quad; captions and drawings
/// stand as billboards); and the other members' own 2D transforms —
/// placement, zoom, shifts — are ignored inside the stage (their `depth`,
/// `stageOffset` and, for models, camera turn are what count).
fn stage_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let layers = meta.layers.as_deref().unwrap_or(&[]);
    let mut names: Vec<&str> = layers.iter().filter_map(|l| l.stage.as_deref()).collect();
    names.sort_unstable();
    names.dedup();
    for name in names {
        let mut members: Vec<&promo_model::ProjectLayer> = layers
            .iter()
            .filter(|l| l.stage.as_deref() == Some(name))
            .collect();
        members.sort_by_key(|l| l.sort_index);
        let Some(first) = members.first() else {
            continue;
        };
        out.warn(format!(
            "stage \"{name}\" is written in the flat form (layers sharing a stage name); \
             the one-layer form is canonical — a layer of kind \"stage\" with `members`, \
             the camera and light on its own keyframes — and the app and promo_apply \
             rewrite it so on open"
        ));
        if !matches!(
            first.kind,
            ProjectLayerKind::Model | ProjectLayerKind::Image | ProjectLayerKind::Video
        ) {
            out.breaks(format!(
                "stage \"{name}\": its first member \"{}\" is a {} layer — a stage is \
                 drawn through its first member, which must be a model, image or video",
                first.name,
                first.kind.as_str()
            ));
        }
        for member in members.iter().skip(1) {
            if member.keyframes.iter().any(|k| {
                k.placement.is_some()
                    || k.zoom.is_some() && member.kind == ProjectLayerKind::Model
                    || k.horizontal_shift.is_some()
                    || k.vertical_shift.is_some()
            }) {
                out.breaks(format!(
                    "stage \"{name}\": \"{}\" keys a placement or shift — inside a stage \
                     its depth and stageOffset (and a picture's zoom) place it; the first \
                     member's placement places the whole stage",
                    member.name
                ));
            }
        }
    }
}

/// A model's `materials` may bind a slot to a resource: an image, a video
/// or a composition (a screen that plays a document, rung 43) is drawn on
/// that surface; anything else — or a missing id — is a mistake worth
/// naming before it reads as "the screen stayed dark". A
/// finish outside 0…1, or bare numbers on a slot that shows a picture
/// (a picture is drawn unlit, so they do nothing), is named the same
/// way; a finish WORD the vocabulary lacks (rung 44) is named with the
/// words that exist, since the slot then shades from the file's numbers.
fn material_binding_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for model in resources
        .iter()
        .filter(|r| r.kind == promo_model::ProjectResourceKind::Model)
    {
        for (slot, binding) in model.materials.iter().flat_map(|m| m.iter()) {
            if let Some(word) = binding.finish_name() {
                if promo_model::Finish::parse(word).is_none() {
                    out.breaks(format!(
                        "model \"{}\": slot \"{slot}\" has finish \"{word}\", which is not \
                         one — {}; the file's own finish is used",
                        model.display_name,
                        promo_model::Finish::NAMES.join(", ")
                    ));
                }
            }
            let finish = [
                ("metallic", binding.metallic(), "0 dielectric … 1 metal"),
                ("roughness", binding.roughness(), "0 mirror … 1 matte"),
            ];
            for (name, value, scale) in finish {
                if let Some(v) = value {
                    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                        out.warn(format!(
                            "model \"{}\": slot \"{slot}\" has {name} {v}; a finish is \
                             0…1 ({scale}) — out of range it is clamped",
                            model.display_name
                        ));
                    }
                }
            }
            if let Some(name) = binding.mode_name() {
                if promo_model::SurfaceMode::parse(name).is_none() {
                    out.breaks(format!(
                        "model \"{}\": slot \"{slot}\" has mode \"{name}\", which is not one — \
                         `screen` (the picture unlit, as a display) or `surface` (the picture \
                         lit, as the slot's colour under the finish); screen is used",
                        model.display_name
                    ));
                }
            }
            let repeat = binding.repeat();
            if repeat.iter().any(|v| !v.is_finite() || *v <= 0.0) {
                out.breaks(format!(
                    "model \"{}\": slot \"{slot}\" has repeat [{}, {}]; both counts must be \
                     above zero ([1, 1] lays the picture once over the slot)",
                    model.display_name, repeat[0], repeat[1]
                ));
            }
            let Some(resource_id) = binding.resource_id() else {
                if binding.needs_rung_38() {
                    out.breaks(format!(
                        "model \"{}\": slot \"{slot}\" says how a picture is worn (mode, \
                         repeat or offset) but binds none; they do nothing without a \
                         resourceID",
                        model.display_name
                    ));
                }
                continue;
            };
            // A finish WORD on a screen is the coat over the picture —
            // `glass` on a phone — so only bare numbers are the mistake.
            if binding.mode() == promo_model::SurfaceMode::Screen
                && binding.finish().is_none()
                && (binding.metallic().is_some() || binding.roughness().is_some())
            {
                out.breaks(format!(
                    "model \"{}\": slot \"{slot}\" shows a picture AND carries a finish; a \
                     picture shown as a screen is drawn unlit, so its metallic/roughness are \
                     ignored — write \"mode\": \"surface\" to wear it under the light, or \
                     \"finish\": \"glass\" for the coat over the screen",
                    model.display_name
                ));
            }
            match resources.iter().find(|r| r.id == resource_id) {
                None => out.breaks(format!(
                    "model \"{}\": slot \"{slot}\" is bound to a resource the project \
                     does not have ({resource_id})",
                    model.display_name
                )),
                Some(r)
                    if matches!(
                        r.kind,
                        promo_model::ProjectResourceKind::Image
                            | promo_model::ProjectResourceKind::Video
                            | promo_model::ProjectResourceKind::Composition
                    ) => {}
                Some(r) => out.breaks(format!(
                    "model \"{}\": slot \"{slot}\" is bound to a {} resource; an image, \
                     a video or a composition is drawn on a surface",
                    model.display_name,
                    r.kind.as_str()
                )),
            }
        }
    }
}

/// A stage as one layer (rung 33) is drawn one depth deep: a member is
/// never itself a stage and names no stage, a stage layer plays no
/// resource of its own, an empty stage draws nothing, and `members` on any
/// other kind is ignored. Each is named before it reads as a blank stage.
fn stage_layer_warnings(meta: &ProjectMetadata, out: &mut Report) {
    use promo_model::ProjectLayerKind as Kind;
    for layer in promo_model::nesting::all_layers(meta) {
        if layer.kind != Kind::Stage {
            if layer.members.as_ref().is_some_and(|m| !m.is_empty()) {
                out.breaks(format!(
                    "layer \"{}\" carries `members` but is not a stage layer \
                     (`\"kind\": \"stage\"`) — they are ignored",
                    layer.name
                ));
            }
            continue;
        }
        if layer.resource_id.is_some() {
            out.breaks(format!(
                "stage layer \"{}\" names a resource; a stage plays nothing of its own — \
                 bind media on a member",
                layer.name
            ));
        }
        if layer.stage.is_some() {
            out.breaks(format!(
                "stage layer \"{}\" also names a stage; a stage layer is its own stage — \
                 drop the field",
                layer.name
            ));
        }
        let members = layer.members.as_deref().unwrap_or(&[]);
        if members.is_empty() {
            out.breaks(format!(
                "stage layer \"{}\" has no members; it draws nothing",
                layer.name
            ));
        }
        for member in members {
            if member.kind == Kind::Stage {
                out.breaks(format!(
                    "member \"{}\" of stage \"{}\" is itself a stage; one depth is drawn — \
                     flatten it into the stage",
                    member.name, layer.name
                ));
            }
            if member.stage.is_some() {
                out.breaks(format!(
                    "member \"{}\" of stage \"{}\" names a stage; a member belongs to the \
                     stage that holds it — drop the field",
                    member.name, layer.name
                ));
            }
            if matches!(member.kind, Kind::Background | Kind::Audio) {
                out.breaks(format!(
                    "member \"{}\" of stage \"{}\" is a layer of kind {}; a stage holds \
                     bodies and pictures — it is ignored",
                    member.name,
                    layer.name,
                    member.kind.as_str()
                ));
            }
            if member.keyframes.iter().any(|k| {
                k.placement.is_some()
                    || k.zoom.is_some() && member.kind == Kind::Model
                    || k.horizontal_shift.is_some()
                    || k.vertical_shift.is_some()
            }) {
                out.breaks(format!(
                    "member \"{}\" of stage \"{}\" keys a placement or shift — inside a \
                     stage its depth and stageOffset (and a picture's zoom) place it; the \
                     stage layer's placement places the whole stage",
                    member.name, layer.name
                ));
            }
        }
    }
}

/// A generated body (rung 34): its recipe must describe something — text
/// with glyphs, a depth and size above zero — and a body long enough to
/// strain one mesh is better as a line per body. A recipe beside a
/// filename is named: the recipe wins.
fn recipe_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for resource in meta.resources.as_deref().unwrap_or(&[]) {
        let Some(recipe) = resource.recipe.as_ref() else {
            continue;
        };
        if resource.kind != promo_model::ProjectResourceKind::Model {
            out.breaks(format!(
                "resource \"{}\" carries a recipe but is a {} resource; a recipe builds a \
                 MODEL — set \"kind\": \"model\"",
                resource.display_name,
                resource.kind.as_str()
            ));
        }
        if !resource.filename.is_empty() {
            out.breaks(format!(
                "resource \"{}\" carries both a recipe and a filename; the recipe is what \
                 renders and the file is ignored",
                resource.display_name
            ));
        }
        let body = match recipe {
            promo_model::BodyRecipe::Parts(parts) => {
                use promo_model::PartShape;
                if parts.is_empty() {
                    out.breaks(format!(
                        "resource \"{}\": the parts body has no parts",
                        resource.display_name
                    ));
                }
                for (i, part) in parts.iter().enumerate() {
                    let bad = match &part.shape {
                        PartShape::Box(b) => b
                            .size
                            .iter()
                            .any(|s| *s <= 0.0)
                            .then_some("a box needs a positive size"),
                        PartShape::Sphere(s) => {
                            (s.radius <= 0.0).then_some("a sphere needs a positive radius")
                        }
                        PartShape::Cylinder(c) => (c.radius <= 0.0 || c.height <= 0.0)
                            .then_some("a cylinder needs a positive radius and height"),
                        PartShape::Torus(t) => {
                            (t.radius <= 0.0 || t.tube <= 0.0 || t.tube >= t.radius).then_some(
                                "a torus needs a positive radius and a tube smaller than it",
                            )
                        }
                        PartShape::Lathe(l) => (l.profile.len() < 2)
                            .then_some("a lathe needs at least two profile points"),
                        PartShape::Extrude(e) => (e.path.len() < 3 || e.depth <= 0.0).then_some(
                            "an extrude needs at least three path points and a positive depth",
                        ),
                    };
                    if let Some(why) = bad {
                        out.breaks(format!(
                            "resource \"{}\": part {} ({}): {why}",
                            resource.display_name,
                            i + 1,
                            part.slot()
                        ));
                    }
                }
                continue;
            }
            promo_model::BodyRecipe::Device(device) => {
                if !device.is_known() {
                    out.breaks(format!(
                        "resource \"{}\": device recipe kind \"{}\" is not a body — phone, \
                         tablet, tablet-portrait or laptop",
                        resource.display_name, device.kind
                    ));
                }
                continue;
            }
            promo_model::BodyRecipe::Text(body) => body,
        };
        if body.text.trim().is_empty() {
            out.breaks(format!(
                "resource \"{}\": the text body's text is empty; it has no glyphs to extrude",
                resource.display_name
            ));
        }
        if body.text.chars().count() > 80 {
            out.warn(format!(
                "resource \"{}\": {} characters make a heavy body — a line per body, or a \
                 caption, reads better",
                resource.display_name,
                body.text.chars().count()
            ));
        }
        if body.depth() <= 0.0 {
            out.breaks(format!(
                "resource \"{}\": the text body's depth is {}; it is em along the body's Z and \
                 must be above zero (0.25 is the default)",
                resource.display_name,
                body.depth()
            ));
        }
        if body.size() <= 0.0 {
            out.breaks(format!(
                "resource \"{}\": the text body's size is {}; it is world units per em and \
                 must be above zero (1 is the default)",
                resource.display_name,
                body.size()
            ));
        }
    }
}

/// A particle system (rung 36): a recipe that emits something, with the
/// words the engine knows, played by a DRAWING layer.
fn particle_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for resource in resources {
        if resource.kind != promo_model::ProjectResourceKind::Particles {
            if resource.particles.is_some() {
                out.breaks(format!(
                    "resource \"{}\" carries `particles` but is a {} resource; a particle \
                     system is \"kind\": \"particles\"",
                    resource.display_name,
                    resource.kind.as_str()
                ));
            }
            continue;
        }
        let Some(recipe) = resource.particles.as_ref() else {
            out.warn(format!(
                "resource \"{}\" is a particles resource with no `particles` recipe; the \
                 defaults would draw a burst upward — say what you mean",
                resource.display_name
            ));
            continue;
        };
        if recipe.morph.is_none() && recipe.rate() <= 0.0 && recipe.burst() == 0 {
            out.breaks(format!(
                "resource \"{}\": rate 0 and no burst emit nothing",
                resource.display_name
            ));
        }
        if let Some(morph) = recipe.morph.as_ref() {
            for (which, id) in [("from", &morph.from), ("to", &morph.to)] {
                match resources.iter().find(|r| &r.id == id) {
                    None => out.breaks(format!(
                        "resource \"{}\": morph `{which}` names a resource the project does not \
                         have ({id})",
                        resource.display_name
                    )),
                    Some(r) if r.kind != promo_model::ProjectResourceKind::Model => {
                        out.breaks(format!(
                        "resource \"{}\": morph `{which}` names \"{}\", a {} resource; a morph \
                         flies between two BODIES (model resources)",
                        resource.display_name,
                        r.display_name,
                        r.kind.as_str()
                    ))
                    }
                    Some(_) => {}
                }
            }
            if morph
                .count
                .is_some_and(|c| c > promo_model::ParticleMorph::MAX_COUNT)
            {
                out.warn(format!(
                    "resource \"{}\": morph count {} is above the most a morph draws ({}); it is \
                     clamped",
                    resource.display_name,
                    morph.count.unwrap_or(0),
                    promo_model::ParticleMorph::MAX_COUNT
                ));
            }
            if morph.stagger.is_some_and(|s| !(0.0..=0.95).contains(&s)) {
                out.warn(format!(
                    "resource \"{}\": morph stagger {} is outside 0…0.95; it is clamped",
                    resource.display_name,
                    morph.stagger.unwrap_or(0.0)
                ));
            }
        }
        let life = recipe.life();
        if life[0] <= 0.0 || life[1] < life[0] {
            out.breaks(format!(
                "resource \"{}\": life {:?} must be [min, max] with min above zero",
                resource.display_name, life
            ));
        }
        if let Some(name) = recipe.preset.as_deref() {
            if recipe.preset().is_none() {
                out.breaks(format!(
                    "resource \"{}\": preset \"{name}\" is not one — {}; its own fields \
                     and the defaults draw it",
                    resource.display_name,
                    promo_model::ParticleRecipe::PRESETS.join(", ")
                ));
            }
        }
        if !promo_model::ParticleRecipe::SHAPES.contains(&recipe.shape()) {
            out.breaks(format!(
                "resource \"{}\": shape \"{}\" is not one — dot, square or streak",
                resource.display_name,
                recipe.shape()
            ));
        }
        if !promo_model::ParticleRecipe::SIZE_CURVES.contains(&recipe.size_over_life()) {
            out.breaks(format!(
                "resource \"{}\": sizeOverLife \"{}\" is not one — hold, shrink or grow",
                resource.display_name,
                recipe.size_over_life()
            ));
        }
        if !promo_model::ParticleRecipe::OPACITY_CURVES.contains(&recipe.opacity_over_life()) {
            out.breaks(format!(
                "resource \"{}\": opacityOverLife \"{}\" is not one — hold or fade",
                resource.display_name,
                recipe.opacity_over_life()
            ));
        }
        if recipe.rate() * recipe.life()[1] + recipe.burst() as f64 > 4000.0 {
            out.warn(format!(
                "resource \"{}\": rate × life keeps more than 4000 particles alive; the \
                 engine draws the first 4000",
                resource.display_name
            ));
        }
    }
    for layer in promo_model::nesting::all_layers(meta) {
        let plays_particles = layer
            .resource_id
            .as_deref()
            .and_then(|id| resources.iter().find(|r| r.id == id))
            .is_some_and(|r| r.kind == promo_model::ProjectResourceKind::Particles);
        if plays_particles && layer.kind != ProjectLayerKind::Drawing {
            out.breaks(format!(
                "layer \"{}\" plays a particles resource but is a {} layer; a DRAWING \
                 layer plays particles",
                layer.name,
                layer.kind.as_str()
            ));
        }
    }
}

/// A scene environment (rung 35) names a preset the pass has and an
/// intensity above zero; anything else falls back to the synthetic sky,
/// which is worth saying before chrome reads dark for no visible reason.
fn environment_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let Some(env) = meta.composition_settings.environment.as_ref() else {
        return;
    };
    if !env.is_known() {
        out.breaks(format!(
            "compositionSettings.environment names preset \"{}\", which is not one — \
             studio, sunset or night; the synthetic sky is used instead",
            env.preset
        ));
    }
    if env.intensity() <= 0.0 {
        out.breaks(format!(
            "compositionSettings.environment has intensity {}; it must be above zero \
             (1 is the default) or the environment lights nothing",
            env.intensity()
        ));
    }
    // A picture of the world (rung 46): an image the project has, best a
    // panorama twice as wide as tall.
    if let Some(id) = env.resource_id.as_deref() {
        let resources = meta.resources.as_deref().unwrap_or(&[]);
        match resources.iter().find(|r| r.id == id) {
            None => out.breaks(format!(
                "compositionSettings.environment names a picture the project does not have \
                 ({id}); the preset, or the synthetic sky, is mirrored instead"
            )),
            Some(r) if r.kind != promo_model::ProjectResourceKind::Image => out.breaks(format!(
                "compositionSettings.environment names \"{}\", which is not an image; a \
                 picture of the world is an image resource — an equirectangular panorama",
                r.display_name
            )),
            Some(r) => {
                if let (Some(w), Some(h)) = (r.pixel_width, r.pixel_height) {
                    if h > 0.0 && !(1.6..=2.4).contains(&(w / h)) {
                        out.warn(format!(
                            "compositionSettings.environment picture \"{}\" is {}×{}; a panorama \
                             is twice as wide as tall, and this one is stretched to fit",
                            r.display_name, w, h
                        ));
                    }
                }
            }
        }
    }
}

/// A route (rung 40) is a path resource's 3D points; a stage member's or
/// a camera's `motionPath` must name one, a route needs two points and
/// a known curve, and a camera's gaze must be a name it knows or a
/// member the stage has.
fn route_warnings(meta: &ProjectMetadata, out: &mut Report) {
    use promo_model::ProjectLayerKind as Kind;
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for resource in resources {
        let Some(route) = resource.route.as_ref() else {
            continue;
        };
        if resource.kind != promo_model::ProjectResourceKind::Path {
            out.breaks(format!(
                "resource \"{}\" carries a `route` but is a {} resource; a route lives on a \
                 \"kind\": \"path\" resource",
                resource.display_name,
                resource.kind.as_str()
            ));
        }
        if route.points.len() < 2 {
            out.breaks(format!(
                "resource \"{}\": a route needs at least two points",
                resource.display_name
            ));
        }
        if !promo_model::Route::CURVES.contains(&route.curve()) {
            out.breaks(format!(
                "resource \"{}\": route curve \"{}\" is not one — smooth or linear",
                resource.display_name,
                route.curve()
            ));
        }
    }
    // Stages live at the top level and inside a composition's own layers;
    // a route or a gaze is just as wrong in either.
    let top: Vec<&promo_model::ProjectLayer> = meta
        .layers
        .iter()
        .flatten()
        .chain(
            meta.resources
                .iter()
                .flatten()
                .filter_map(|r| r.composition.as_ref())
                .flat_map(|c| c.layers.iter()),
        )
        .collect();
    for stage in top.iter().filter(|l| l.kind == Kind::Stage) {
        let members = stage.members.as_deref().unwrap_or(&[]);
        let is_member = |id: &str| members.iter().any(|m| m.id == id);
        for member in members {
            for k in &member.keyframes {
                let Some(path) = k.motion_path.as_ref() else {
                    continue;
                };
                let has_route = resources
                    .iter()
                    .any(|r| r.id == path.path_resource_id && r.route.is_some());
                if !has_route {
                    out.breaks(format!(
                        "member \"{}\" of stage \"{}\" names a motionPath ({}) that is not a \
                         path resource with a `route`; in a stage a move follows a 3D route, \
                         so it goes straight instead",
                        member.name, stage.name, path.path_resource_id
                    ));
                }
            }
        }
        // A camera that aims or flies frames its own shot; one that only
        // orbits fits its bodies whatever the distance.
        let frames_itself = stage.keyframes.iter().any(|k| {
            k.camera
                .as_ref()
                .is_some_and(|c| c.target.is_some() || c.motion_path.is_some())
        });
        for k in &stage.keyframes {
            let Some(camera) = k.camera.as_ref() else {
                continue;
            };
            if let Some(word) = camera.framing {
                if camera.distance.is_some() {
                    out.breaks(format!(
                        "stage \"{}\": the keyframe at {}s states both `framing` \"{}\" and a \
                         `distance`; the distance is used and the word has no effect — keep one",
                        stage.name,
                        k.time,
                        word.as_str()
                    ));
                } else if !frames_itself {
                    out.breaks(format!(
                        "stage \"{}\": `framing` \"{}\" has no effect — this camera orbits, and an \
                         orbiting stage fits its bodies whatever the distance; give the camera a \
                         `target` (\"center\" or a member) so it frames its own shot",
                        stage.name,
                        word.as_str()
                    ));
                }
            }
            if let Some(path) = camera.motion_path.as_ref() {
                let has_route = resources
                    .iter()
                    .any(|r| r.id == path.path_resource_id && r.route.is_some());
                if !has_route {
                    out.breaks(format!(
                        "stage \"{}\": the camera's motionPath ({}) is not a path resource with \
                         a `route`; the camera moves on its orbit instead",
                        stage.name, path.path_resource_id
                    ));
                }
            }
            match camera.target.as_ref() {
                Some(promo_model::CameraTarget::Named(n))
                    if !promo_model::CameraTarget::NAMES.contains(&n.as_str()) =>
                {
                    out.breaks(format!(
                        "stage \"{}\": camera target \"{n}\" is not one — center, ahead, a \
                         member or a point; the centre is used",
                        stage.name
                    ));
                }
                Some(promo_model::CameraTarget::Member { member }) if !is_member(member) => {
                    out.breaks(format!(
                        "stage \"{}\": the camera looks at member {member}, which the stage does \
                         not have; the centre is used",
                        stage.name
                    ));
                }
                _ => {}
            }
        }
    }
}

/// A framing word on a model layer outside a stage: the layer's picture
/// is its body's box, fitted by `placement`/`zoom`, so the word sizes
/// nothing (3D plan §6½, R2).
fn framing_on_model_layers(meta: &ProjectMetadata, out: &mut Report) {
    for layer in meta
        .layers
        .iter()
        .flatten()
        .filter(|l| l.kind == promo_model::ProjectLayerKind::Model && l.stage.is_none())
    {
        if let Some(word) = layer
            .keyframes
            .iter()
            .find_map(|k| k.camera.as_ref().and_then(|c| c.framing))
        {
            out.breaks(format!(
                "layer \"{}\": `framing` \"{}\" has no effect on a model layer — its body is \
                 fitted by `placement`/`zoom` whatever the camera; size it with those, or put it \
                 in a stage whose camera has a `target`",
                layer.name,
                word.as_str()
            ));
        }
    }
}

/// A morph (rung 39) plays inside the stage its bodies are in, on a
/// drawing member whose keyframes carry `progress`: a morph on the
/// canvas draws nothing, and a `progress` anywhere else does nothing.
fn morph_warnings(meta: &ProjectMetadata, out: &mut Report) {
    use promo_model::ProjectLayerKind as Kind;
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    let is_morph = |id: Option<&str>| {
        resources
            .iter()
            .find(|r| Some(r.id.as_str()) == id)
            .is_some_and(|r| r.particles.as_ref().is_some_and(|p| p.morph.is_some()))
    };
    let top: Vec<&promo_model::ProjectLayer> = meta
        .layers
        .iter()
        .flatten()
        .chain(
            meta.resources
                .iter()
                .flatten()
                .filter_map(|r| r.composition.as_ref())
                .flat_map(|c| c.layers.iter()),
        )
        .collect();
    let mut members: Vec<&promo_model::ProjectLayer> = Vec::new();
    for layer in &top {
        if layer.kind == Kind::Stage {
            members.extend(layer.members.iter().flat_map(|m| m.iter()));
        }
    }
    for layer in &top {
        if layer.kind == Kind::Stage || layer.stage.is_some() {
            continue;
        }
        if is_morph(layer.resource_id.as_deref()) {
            out.breaks(format!(
                "layer \"{}\" plays a morph on the canvas; a morph is particles in a STAGE — \
                 make it a member of the stage its two bodies are in",
                layer.name
            ));
        }
    }
    for layer in promo_model::nesting::all_layers(meta) {
        let keyed = layer
            .keyframes
            .iter()
            .filter_map(|k| k.progress)
            .collect::<Vec<_>>();
        if keyed.is_empty() {
            continue;
        }
        let plays_morph = layer.kind == Kind::Drawing && is_morph(layer.resource_id.as_deref());
        if !plays_morph {
            out.breaks(format!(
                "layer \"{}\" keys `progress`, which only a stage member playing a morph \
                 reads; here it does nothing",
                layer.name
            ));
        }
        if keyed
            .iter()
            .any(|p| !p.is_finite() || !(0.0..=1.0).contains(p))
        {
            out.warn(format!(
                "layer \"{}\" keys a progress outside 0…1; it is clamped",
                layer.name
            ));
        }
    }
    let _ = members;
}

/// The 2.5D tricks are LEGACY: a caption's `depth` (stacked copies under
/// the face) and its tilt, and a device FRAME (a box baked round a
/// picture). Each still renders as it did; each is named with what
/// replaced it — a text body and a device body, real bodies in a stage,
/// lit and finished like everything else there.
fn legacy_2_5d_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for layer in promo_model::nesting::all_layers(meta) {
        if layer.kind != ProjectLayerKind::Caption {
            continue;
        }
        let depth_on_layer = layer
            .caption_style
            .as_ref()
            .is_some_and(|s| s.depth.is_some());
        let depth_on_resource = layer
            .resource_id
            .as_ref()
            .and_then(|id| resources.iter().find(|r| &r.id == id))
            .and_then(|r| r.caption_style.as_ref())
            .is_some_and(|s| s.depth.is_some());
        if depth_on_layer || depth_on_resource {
            out.warn(format!(
                "caption \"{}\" uses 2.5D `depth` (stacked copies) — legacy; a title with a \
                 side is a TEXT BODY: a model resource with a recipe, standing in a stage \
                 under its light",
                layer.name
            ));
        }
        if layer
            .keyframes
            .iter()
            .any(|k| k.tilt_x.is_some() || k.tilt_y.is_some())
        {
            out.warn(format!(
                "caption \"{}\" keys a 2.5D tilt — legacy; a leaning title is a text body \
                 turned by its own `camera` in a stage",
                layer.name
            ));
        }
    }
    for resource in resources {
        if resource
            .frame
            .as_ref()
            .is_some_and(|f| f.kind == promo_model::ResourceFrameKind::Device)
        {
            out.warn(format!(
                "resource \"{}\" wears a device FRAME — legacy 2.5D; a device is a BODY \
                 (`promo device`, the app's + Body menu, `promo_device_model`) with the \
                 picture bound to its Screen slot",
                resource.display_name
            ));
        }
    }
}

/// `overshoot` where it shapes nothing — the easing into its keyframe is
/// not a Back curve — and an amount outside 0…1, which the curve clamps.
fn overshoot_warnings(meta: &ProjectMetadata, out: &mut Report) {
    for layer in promo_model::nesting::all_layers(meta) {
        for k in &layer.keyframes {
            let Some(amount) = k.overshoot else { continue };
            let easing = k.easing.unwrap_or(promo_model::Easing::Linear).known();
            let at = format!("layer \"{}\" keyframe at {}s", layer.name, k.time);
            if !easing.takes_overshoot() {
                out.breaks(format!(
                    "{at}: overshoot does nothing with easing \"{}\" — it shapes \
                     easeOutBack, easeInBack and easeInOutBack",
                    easing.as_str()
                ));
            } else if !(0.0..=promo_model::MAX_OVERSHOOT).contains(&amount) {
                out.warn(format!(
                    "{at}: overshoot {amount} is outside 0–{} — the curve uses {}",
                    promo_model::MAX_OVERSHOOT,
                    amount.clamp(0.0, promo_model::MAX_OVERSHOOT)
                ));
            }
        }
    }
}

fn tilt_keyframe_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let resources = meta.resources.as_deref().unwrap_or(&[]);
    for layer in meta.layers.as_deref().unwrap_or(&[]) {
        let wears_slab = layer
            .resource_id
            .as_ref()
            .and_then(|id| resources.iter().find(|r| &r.id == id))
            .and_then(|r| r.frame.as_ref())
            .is_some_and(|f| f.kind == promo_model::ResourceFrameKind::Device);
        if !wears_slab {
            continue;
        }
        if layer
            .keyframes
            .iter()
            .any(|k| k.tilt_x.is_some() || k.tilt_y.is_some())
        {
            out.warn(format!(
                "layer \"{}\": tilt keyframes on a device frame re-bake per frame \
                 only in the apps — a headless render (CLI/MCP) holds the frame's \
                 stored tilt",
                layer.name
            ));
        }
    }
}

fn palette_warnings(meta: &ProjectMetadata, out: &mut Report) {
    let settings = &meta.composition_settings;
    let defined: std::collections::BTreeSet<String> = settings
        .palette
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|entry| entry.name.to_lowercase())
        .collect();

    let Ok(document) = serde_json::to_value(meta) else {
        return;
    };
    let mut used = std::collections::BTreeSet::new();
    collect_colour_references(&document, &mut used);
    for name in used.difference(&defined) {
        out.breaks(format!(
            "colour \"@{name}\" is used but no palette entry defines it — an \
             unresolved name is NOT a fallback to the field's own default: it \
             is handed on unchanged, fails to parse as hex, and renders black"
        ));
    }

    // An entry is a DEFINITION, and a definition holding a reference is a
    // chain the engine does not follow: every use of that entry is handed
    // the literal "@other", fails to parse as hex, and renders black. The
    // walk above cannot see it — palette entries are rightly excluded as
    // uses — so it is named here or nowhere.
    let entries = settings
        .palette
        .as_deref()
        .unwrap_or_default()
        .iter()
        .chain(
            meta.resources
                .as_deref()
                .unwrap_or_default()
                .iter()
                .flat_map(|r| r.palette.as_deref().unwrap_or_default().iter()),
        );
    for entry in entries {
        if let Some(target) = entry.color_hex.strip_prefix('@') {
            out.breaks(format!(
                "palette entry \"{}\" holds \"@{target}\" — an entry is a \
                 definition, not a reference, and chains are not followed: \
                 every use of \"@{}\" renders black",
                entry.name, entry.name
            ));
        }
    }

    // The app materializes the selected resource into `settings.palette` on
    // open and save, so the two agreeing is the normal state. When they do
    // not, a render from the file AS IT STANDS — the CLI, or anything that
    // never opened it in the app — uses the settings copy.
    if let Some(id) = settings.palette_resource_id.as_deref() {
        match meta
            .resources
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|r| r.id == id)
        {
            None => out.warn(format!(
                "compositionSettings.paletteResourceID names \"{id}\", which is \
                 not a resource in this project — nothing materializes, and \
                 settings.palette stands as written"
            )),
            Some(resource) => {
                let entries = resource.palette.as_deref().unwrap_or_default();
                let same = entries.len() == settings.palette.as_deref().unwrap_or_default().len()
                    && entries
                        .iter()
                        .zip(settings.palette.as_deref().unwrap_or_default().iter())
                        .all(|(a, b)| {
                            a.name.eq_ignore_ascii_case(&b.name)
                                && a.color_hex.eq_ignore_ascii_case(&b.color_hex)
                        });
                if !same {
                    out.warn(format!(
                        "compositionSettings.palette differs from the palette \
                         resource \"{}\" it follows — the app rewrites it from \
                         the resource on open, so a render from this file as it \
                         stands uses the copy in settings",
                        resource.display_name
                    ));
                }
            }
        }
    }
}

/// Every `@name` a `*Hex` field in the document holds, lowercased.
fn collect_colour_references(
    node: &serde_json::Value,
    out: &mut std::collections::BTreeSet<String>,
) {
    match node {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                // Definitions, not uses — on the settings and on a palette
                // resource alike.
                if key == "palette" {
                    continue;
                }
                if key.ends_with("Hex") {
                    if let Some(name) = value.as_str().and_then(|s| s.strip_prefix('@')) {
                        out.insert(name.to_lowercase());
                    }
                } else {
                    collect_colour_references(value, out);
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_colour_references(item, out);
            }
        }
        _ => {}
    }
}

fn duration_rule_warnings(meta: &ProjectMetadata, out: &mut Report) {
    use promo_model::{DurationRuleKind, TimingReference};
    let layers = meta.layers.as_deref().unwrap_or(&[]);
    let resources = meta.resources.as_deref().unwrap_or(&[]);

    let mut order: Vec<usize> = (0..layers.len()).collect();
    order.sort_by(|&a, &b| {
        layers[a]
            .sort_index
            .cmp(&layers[b].sort_index)
            .then_with(|| a.cmp(&b))
    });

    for (position, &index) in order.iter().enumerate() {
        let layer = &layers[index];
        let Some(rule) = layer.duration_rule else {
            continue;
        };
        match rule.kind {
            DurationRuleKind::FitContent => {
                let has_content = layer
                    .resource_id
                    .as_ref()
                    .and_then(|id| resources.iter().find(|r| &r.id == id))
                    .and_then(|r| r.duration)
                    .is_some_and(|d| d > 0.0);
                if layer.resource_id.is_none() {
                    out.breaks(format!(
                        "layer \"{}\": durationRule fitContent has no resource to fit — \
                         the stored duration stands",
                        layer.name
                    ));
                } else if !has_content {
                    out.warn(format!(
                        "layer \"{}\": durationRule fitContent — the resource's length is \
                         not known yet (no file, or no measured duration); the stored \
                         duration stands until it is",
                        layer.name
                    ));
                }
                if layer.timing.as_ref().is_some_and(|t| t.end.is_some()) {
                    out.breaks(format!(
                        "layer \"{}\": durationRule and an END anchor are two producers \
                         for one number — the anchor wins and the rule does nothing",
                        layer.name
                    ));
                }
            }
            DurationRuleKind::FitDependents => {
                // A dependent is a layer whose START is anchored to this
                // layer's start — containment, mirroring the resolver.
                let has_dependent = order.iter().enumerate().any(|(other, &oi)| {
                    layers[oi]
                        .timing
                        .as_ref()
                        .and_then(|t| t.start.as_ref())
                        .is_some_and(|a| match a.from {
                            TimingReference::PreviousStart => other == position + 1,
                            TimingReference::NextStart => other + 1 == position,
                            _ => false,
                        })
                });
                if !has_dependent {
                    out.breaks(format!(
                        "layer \"{}\": durationRule fitDependents, but no layer's start \
                         is anchored to it — nothing to fit, the stored duration stands",
                        layer.name
                    ));
                }
                if layer.timing.as_ref().is_some_and(|t| t.end.is_some()) {
                    out.breaks(format!(
                        "layer \"{}\": durationRule and an END anchor are two producers \
                         for one number — the anchor wins and the rule does nothing",
                        layer.name
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A silent stand-in narration warns that it exports silent; a voiced
    /// one (placeholder mark gone) says nothing.
    #[test]
    fn a_placeholder_narration_warns_that_it_is_silent() {
        let doc = |placeholder: bool| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"n","createdAt":0,"state":"recorded","trimStart":0,
                "trimEnd":0,"videoDuration":0,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":180}},
                "resources":[{{"id":"V","kind":"audio","filename":"v.mp3","displayName":"Intro",
                  "addedAt":0,"duration":2.5,
                  "speech":{{"text":"Hello","provider":"openai","voiceID":"alloy"{}}}}}],
                "layers":[]}}"#,
                if placeholder {
                    r#","placeholder":true"#
                } else {
                    ""
                }
            ))
            .unwrap()
        };
        let found = warnings(&doc(true));
        assert!(
            found.iter().any(|w| w
                .contains("narration \"Intro\" is a silent placeholder (estimated 2.5s)")
                && w.contains("openai key")),
            "{found:?}"
        );
        assert!(!warnings(&doc(false))
            .iter()
            .any(|w| w.contains("placeholder")));
    }

    use super::*;

    /// Issue #21: a negative duration is a layer that never shows — a
    /// break, with or without fades, and the fades' arrival warnings are
    /// not what says so.
    #[test]
    fn a_negative_duration_breaks() {
        let doc = |duration: f64, fades: &str| {
            project(
                &format!(
                    r#"{{"id":"neg","name":"neg","sortIndex":0,"kind":"caption","isEnabled":true,
                     "captionText":"x","startTime":1,"duration":{duration}{fades},"keyframes":[]}}"#
                ),
                "",
            )
        };
        for fades in ["", r#","fadeIn":0.05,"fadeOut":0.22"#] {
            let report = findings(&doc(-1.1728, fades));
            let broken: Vec<&str> = report
                .findings
                .iter()
                .filter(|f| matches!(f.severity, crate::report::Severity::Breaks))
                .map(|f| f.message.as_str())
                .collect();
            assert!(
                broken
                    .iter()
                    .any(|m| m.contains("duration -1.1728s is negative — the layer never shows")),
                "{fades}: {broken:?}"
            );
            assert!(
                !report
                    .findings
                    .iter()
                    .any(|f| f.message.contains("never finishes arriving")),
                "{fades}"
            );
        }
        assert!(!findings(&doc(2.0, ""))
            .findings
            .iter()
            .any(|f| f.message.contains("negative")));
    }

    fn project(layers: &str, extra: &str) -> ProjectMetadata {
        ProjectMetadata::from_json(&format!(
            r#"{{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v","createdAt":0,
                 "state":"recorded","trimStart":0,"trimEnd":0,"videoDuration":0,
                 "subtitles":[],
                 "compositionSettings":{{"canvasWidth":1920,"canvasHeight":1080}}
                 {extra},"layers":[{layers}]}}"#
        ))
        .expect("fixture")
    }
    fn layer(kind: &str, keyframe: &str) -> String {
        format!(
            r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A03","name":"Clip","sortIndex":0,"kind":"{kind}","isEnabled":true,
                 "startTime":0,"duration":4,
                 "keyframes":[{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A04","time":2,"transitionDuration":0{keyframe}}}]}}"#
        )
    }

    #[test]
    fn a_model_field_at_the_wrong_level_is_named() {
        // The mistake a fresh agent made on demo 27: `materials` on the
        // layer, where it is an unknown key, so the sphere stayed grey.
        let meta = project(
            r#"{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A05","name":"Sphere","sortIndex":1,"kind":"model",
                "isEnabled":true,"startTime":0,"duration":2,"resourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A06",
                "materials":{"Body":"@accent"},"camera":{"yaw":10},"keyframes":[]}"#,
            r#","resources":[{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A06","kind":"model","filename":"s.glb",
                "displayName":"Sphere","addedAt":0,"stage":"bench","light":{"yaw":1}}],"minReaderVersion":31"#,
        );
        let warnings = warnings(&meta);
        let has = |needle: &str| warnings.iter().any(|w| w.contains(needle));
        assert!(
            has("layer \"Sphere\" carries \"materials\""),
            "{warnings:?}"
        );
        assert!(has("resources[].materials"), "{warnings:?}");
        assert!(has("carries \"camera\" at the layer level"), "{warnings:?}");
        assert!(has("resource \"Sphere\" carries \"light\""), "{warnings:?}");
        assert!(has("resource \"Sphere\" carries \"stage\""), "{warnings:?}");
    }

    #[test]
    fn a_window_hanging_past_the_edge_is_named_with_its_keyframe() {
        let meta = project(
            &layer("video", r#","viewport":[0.55,0.1,0.6,0.4]"#),
            r#","minReaderVersion":6"#,
        );
        let warnings = warnings(&meta);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("layer \"Clip\" at 2s"),
            "{}",
            warnings[0]
        );
        assert!(warnings[0].contains("slides it back"), "{}", warnings[0]);
    }

    #[test]
    fn a_window_inside_the_frame_says_nothing() {
        let meta = project(
            &layer("video", r#","viewport":[0.2,0.2,0.5,0.5]"#),
            r#","minReaderVersion":6"#,
        );
        assert!(warnings(&meta).is_empty(), "{:?}", warnings(&meta));
    }

    /// A viewport on a caption is not clamped, it is dropped — a different
    /// silence, and worth a different sentence.
    #[test]
    fn a_window_on_a_layer_that_cannot_use_one_is_named_too() {
        let meta = project(
            &layer("caption", r#","viewport":[0,0,0.5,0.5]"#),
            r#","minReaderVersion":6"#,
        );
        let warnings = warnings(&meta);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("ignored"), "{}", warnings[0]);
    }

    /// One line per LAYER. Not one per placement keyframe, and not — the
    /// bug this pins — one per layer in the PROJECT: the check once sat
    /// inside a second walk over `meta.layers`, so a three-layer project
    /// named each unmeasured layer three times (the app's findings banner
    /// showed seven lines, six of them copies).
    #[test]
    fn an_unmeasured_placement_is_named_once_per_layer() {
        let meta = project(
            r#"{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A10","name":"Phone","sortIndex":0,"kind":"image",
                "isEnabled":true,"startTime":0,"duration":4,"resourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A20",
                "keyframes":[
                  {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A11","time":0,"transitionDuration":0,
                   "placement":{"height":900,"anchor":"center"}},
                  {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A12","time":1,"transitionDuration":0,
                   "placement":{"height":700,"anchor":"topLeft"}},
                  {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A13","time":2,"transitionDuration":0,
                   "placement":{"width":500,"anchor":"bottom"}}]},
               {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A14","name":"Tablet","sortIndex":1,"kind":"video",
                "isEnabled":true,"startTime":0,"duration":4,"resourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A21",
                "keyframes":[
                  {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A15","time":0,"transitionDuration":0,
                   "placement":{"height":600}},
                  {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A16","time":2,"transitionDuration":0,
                   "placement":{"height":400}}]},
               {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A17","name":"Backdrop","sortIndex":2,"kind":"background",
                "isEnabled":true,"startTime":0,"duration":4,"keyframes":[]}"#,
            r#","resources":[
                {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A20","kind":"image","filename":"p.png",
                 "displayName":"Phone shot","addedAt":0},
                {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A21","kind":"video","filename":"t.mov",
                 "displayName":"Tablet clip","addedAt":0}],
               "minReaderVersion":18"#,
        );
        let found = warnings(&meta);
        let square: Vec<&String> = found
            .iter()
            .filter(|w| w.contains("resolves against a SQUARE source"))
            .collect();
        assert_eq!(square.len(), 2, "{found:?}");
        for name in ["Phone", "Tablet"] {
            let line = format!("layer \"{name}\": placement resolves against a SQUARE source");
            assert_eq!(
                square.iter().filter(|w| w.starts_with(&line)).count(),
                1,
                "{found:?}"
            );
        }
    }

    /// A framing word sizes the subject only where the camera frames
    /// its own shot: on an orbiting stage, beside an explicit distance,
    /// or on a model layer it does nothing, and says so.
    #[test]
    fn a_framing_word_that_does_nothing_is_named() {
        let stage = |camera: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"P","createdAt":0,"state":"recorded","trimStart":0,
                   "trimEnd":2,"videoDuration":2,"subtitles":[],"minReaderVersion":48,
                   "compositionSettings":{{}},
                   "layers":[{{"id":"S","name":"Desk","sortIndex":0,"kind":"stage",
                     "isEnabled":true,"startTime":0,"duration":2,"members":[],
                     "keyframes":[{{"id":"k","time":0,"transitionDuration":0,
                       "camera":{camera}}}]}}]}}"#
            ))
            .expect("fixture")
        };
        let said = |meta: &ProjectMetadata| warnings(meta).join("\n");
        let orbit = said(&stage(r#"{"framing":"wide"}"#));
        assert!(orbit.contains("this camera orbits"), "{orbit}");
        let both = said(&stage(
            r#"{"framing":"wide","distance":5,"target":"center"}"#,
        ));
        assert!(both.contains("the distance is used"), "{both}");
        let fine = said(&stage(r#"{"framing":"wide","target":"center"}"#));
        assert!(!fine.contains("framing"), "{fine}");
        let model = ProjectMetadata::from_json(
            r#"{"id":"P","name":"P","createdAt":0,"state":"recorded","trimStart":0,
               "trimEnd":2,"videoDuration":2,"subtitles":[],"minReaderVersion":48,
               "compositionSettings":{},"resources":[{"id":"m","kind":"model",
               "filename":"m.glb","displayName":"M","addedAt":0}],
               "layers":[{"id":"L","name":"Phone","sortIndex":0,"kind":"model",
                 "isEnabled":true,"startTime":0,"duration":2,"resourceID":"m",
                 "keyframes":[{"id":"k","time":0,"transitionDuration":0,
                   "camera":{"framing":"closeUp"}}]}]}"#,
        )
        .expect("fixture");
        let on_model = said(&model);
        assert!(
            on_model.contains("no effect on a model layer"),
            "{on_model}"
        );
    }

    #[test]
    fn a_project_that_understates_its_reader_version_is_told() {
        let meta = project(&layer("video", r#","viewport":[0,0,0.5,0.5]"#), "");
        let warnings = warnings(&meta);
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("minReaderVersion") && w.contains('6')),
            "{warnings:?}"
        );
    }

    /// A file for a newer reader than this build says so: it renders here,
    /// but only a newer build may edit it. One this build reads does not.
    #[test]
    fn a_project_for_a_newer_reader_is_told_this_build_cannot_edit_it() {
        let newer = format!(r#","minReaderVersion":{}"#, promo_model::READER_VERSION + 1);
        let told = warnings(&project(&layer("video", ""), &newer));
        assert!(
            told.iter()
                .any(|w| w.contains("only a newer build may edit it")),
            "{told:?}"
        );
        let current = format!(r#","minReaderVersion":{}"#, promo_model::READER_VERSION);
        let quiet = warnings(&project(&layer("video", ""), &current));
        assert!(
            !quiet.iter().any(|w| w.contains("newer build")),
            "{quiet:?}"
        );
    }

    /// A knob that does nothing is worse than a missing one: it reads as a
    /// broken feature. Both new reveal fields belong to particular modes.
    #[test]
    fn a_reveal_setting_its_mode_does_not_have_is_named() {
        let caption = |reveal: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A01","name":"Words","sortIndex":0,"kind":"caption",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "captionText":"one two","captionStyle":{{"reveal":{reveal}}},
                     "keyframes":[]}}"#
            )
        };
        // Declared, because a reveal now claims rung 9 and an undeclared
        // one would warn about that instead of about the field under test.
        let warned =
            |reveal: &str| warnings(&project(&caption(reveal), r#","minReaderVersion":9"#));

        // That claim itself: a reveal an older reader would silently drop.
        assert!(
            warnings(&project(&caption(r#"{"by":"word","mode":"wipe"}"#), ""))
                .iter()
                .any(|w| w.contains("minReaderVersion") && w.contains("9")),
            "an undeclared reveal is named, because a save would destroy it",
        );

        assert!(
            warned(r#"{"by":"word","mode":"wipe","unitSeconds":0.3}"#)
                .iter()
                .any(|w| w.contains("unitSeconds") && w.contains("no arrival")),
            "a type-on has no arrival to time",
        );
        assert!(
            warned(r#"{"by":"word","mode":"fade","rise":1.5}"#)
                .iter()
                .any(|w| w.contains("rise") && w.contains("only travels")),
            "and only a rise travels",
        );
        assert!(
            warned(r#"{"by":"word","mode":"rise","unitSeconds":0.3,"rise":1.5}"#).is_empty(),
            "a rise that states both is exactly what those fields are for",
        );
    }

    /// A shutter outside (0, 1] is either a no-op or quietly clamped —
    /// both worth a sentence, neither worth guessing at.
    #[test]
    fn a_useless_or_clamped_shutter_is_named() {
        let clip = |blur: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A02","name":"Clip","sortIndex":0,"kind":"video",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "motionBlur":{blur},"keyframes":[]}}"#
            )
        };
        let warned = |blur: &str| warnings(&project(&clip(blur), r#","minReaderVersion":10"#));
        assert!(warned(r#"{"shutter":0}"#)
            .iter()
            .any(|w| w.contains("does nothing")));
        assert!(warned(r#"{"shutter":1.5}"#)
            .iter()
            .any(|w| w.contains("clamps")));
        assert!(
            warned(r#"{"shutter":0.5}"#).is_empty(),
            "the 180-degree default is exactly right"
        );
        assert!(
            warnings(&project(&clip(r#"{"shutter":0.5}"#), ""))
                .iter()
                .any(|w| w.contains("minReaderVersion")),
            "and an undeclared one is named, because a save would destroy it",
        );
    }

    /// The doctrine REVERSED with the app's minting door: a short id is
    /// first-class now — the app swaps it for a UUID on adoption, every
    /// reference remapped — so validate must NOT cry wolf over "clip". The
    /// warning this test replaces said "the app will refuse to open"; it
    /// was true when written, and false the day the door landed.
    #[test]
    fn a_short_id_validates_clean() {
        let short = r#"{"id":"cap","name":"Words","sortIndex":0,"kind":"caption",
                      "isEnabled":true,"startTime":0,"duration":4,
                      "captionText":"hi","keyframes":[]}"#;
        assert!(
            !warnings(&project(short, ""))
                .iter()
                .any(|w| w.contains("UUID")),
            "a short id is the headless spelling, not a mistake",
        );
    }

    /// Issue #6's remaining seam, named before pixels: tilt keyframes on a
    /// device-framed layer re-bake only in the apps, so validate says so —
    /// and stays quiet for a static tilt, which every host now bakes.
    #[test]
    fn animated_tilt_on_a_slab_is_named_and_static_tilt_is_not() {
        let framed = |keyframe_extra: &str| {
            let layers = format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A03","name":"Shot",
                     "sortIndex":0,"kind":"image","isEnabled":true,
                     "startTime":0,"duration":4,
                     "resourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A01",
                     "keyframes":[{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A04",
                       "time":2,"transitionDuration":0{keyframe_extra}}}]}}"#
            );
            let extra = r#","resources":[{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A01",
                "kind":"image","filename":"a.png","displayName":"A","addedAt":0,
                "imageCuts":[],"disabledAudioTrackIndices":[],
                "frame":{"kind":"device","material":"spaceBlack","tiltY":10}}]"#;
            warnings(&project(&layers, extra))
        };
        assert!(
            framed(r#","tiltY":25"#)
                .iter()
                .any(|w| w.contains("stored tilt")),
            "an animated tilt is named"
        );
        assert!(
            !framed("").iter().any(|w| w.contains("stored tilt")),
            "a static tilt bakes everywhere and earns no warning"
        );
    }

    /// Keyframed shutters: out-of-range values are named, and so is a
    /// constant the keyframes silently override.
    #[test]
    fn keyframed_shutter_conflicts_and_ranges_are_named() {
        let clip = |extra_layer: &str, extra_kf: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A05","name":"Clip",
                     "sortIndex":0,"kind":"video","isEnabled":true,
                     "startTime":0,"duration":4{extra_layer},
                     "keyframes":[{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A06",
                       "time":2,"transitionDuration":1{extra_kf}}}]}}"#
            )
        };
        let warned = |layer: &str, kf: &str| {
            warnings(&project(&clip(layer, kf), r#","minReaderVersion":10"#))
        };
        assert!(warned("", r#","shutter":2.0"#)
            .iter()
            .any(|w| w.contains("outside 0..1")));
        assert!(
            warned(r#","motionBlur":{"shutter":0.5}"#, r#","shutter":0.7"#)
                .iter()
                .any(|w| w.contains("keyframes win"))
        );
        assert!(
            warned("", r#","shutter":0.7"#).is_empty(),
            "a ramp on its own is exactly right"
        );
    }

    /// A tint needs both halves, and a constant the keyframes shadow gets
    /// named — the same honesty the shutter's warnings give.
    #[test]
    fn a_half_stated_tint_and_a_shadowed_constant_are_named() {
        let clip = |adjust: &str, kf: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A07","name":"Clip",
                     "sortIndex":0,"kind":"video","isEnabled":true,
                     "startTime":0,"duration":4,"adjustments":{adjust},
                     "keyframes":[{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A08",
                       "time":2,"transitionDuration":1{kf}}}]}}"#
            )
        };
        let warned = |adjust: &str, kf: &str| {
            warnings(&project(&clip(adjust, kf), r#","minReaderVersion":11"#))
        };
        assert!(warned(r#"{"tintHex":"FF8000"}"#, "")
            .iter()
            .any(|w| w.contains("never applied")));
        assert!(warned(r#"{"tintAmount":0.5}"#, "")
            .iter()
            .any(|w| w.contains("no tintHex")));
        assert!(warned(r#"{"saturation":0.5}"#, r#","saturation":0"#)
            .iter()
            .any(|w| w.contains("keyframes win")));
        assert!(
            warned(r#"{"saturation":0.5}"#, "").is_empty(),
            "a plain constant grade is exactly right"
        );
    }

    /// Blend on a background or audio layer is a knob wired to nothing.
    #[test]
    fn a_blend_mode_that_cannot_act_is_named() {
        let bg = r#"{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A09","name":"BG",
                     "sortIndex":0,"kind":"background","isEnabled":true,
                     "startTime":0,"duration":4,"blendMode":"screen","keyframes":[]}"#;
        assert!(warnings(&project(bg, r#","minReaderVersion":12"#))
            .iter()
            .any(|w| w.contains("does nothing")));
        let clip = r#"{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A10","name":"Glow",
                       "sortIndex":0,"kind":"image","isEnabled":true,
                       "startTime":0,"duration":4,"blendMode":"screen","keyframes":[]}"#;
        assert!(
            warnings(&project(clip, r#","minReaderVersion":12"#)).is_empty(),
            "screen on an image is exactly what the mode is for"
        );
    }

    /// Every way a mask can silently not act gets a voice: a missing
    /// resource, a resource of the wrong kind, an inkless drawing, a layer
    /// kind masks skip, and an invert with nothing to flip.
    #[test]
    fn a_mask_that_cannot_act_is_named() {
        let masked = |kind: &str, mask: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A20","name":"Shot",
                     "sortIndex":0,"kind":"{kind}","isEnabled":true,
                     "startTime":0,"duration":4{mask},"keyframes":[]}}"#
            )
        };
        let resources = r#","minReaderVersion":13,"resources":[
            {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A21","kind":"drawing",
             "filename":"m.json","displayName":"Oval","addedAt":0,
             "drawing":{"shapes":[{"id":"S","kind":"oval",
                 "points":[[0.0,0.0],[10.0,10.0]],"strokeColorHex":"FFFFFF",
                 "strokeWidth":1.0,"fillColorHex":"FFFFFF",
                 "arrowStart":false,"arrowEnd":false}]}},
            {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A22","kind":"drawing",
             "filename":"e.json","displayName":"Empty","addedAt":0,
             "drawing":{"shapes":[]}},
            {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A23","kind":"image",
             "filename":"a.png","displayName":"Pic","addedAt":0}]"#;
        let mask =
            |rid: &str| format!(r#","maskResourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A{rid}""#);

        // The happy path stays silent.
        assert!(
            warnings(&project(&masked("image", &mask("21")), resources)).is_empty(),
            "a drawing mask on an image layer is the feature"
        );
        let vector = r#","minReaderVersion":51,"resources":[
            {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A24","kind":"vector",
             "filename":"logo.svg","displayName":"Logo","addedAt":0}]"#;
        assert!(
            warnings(&project(&masked("image", &mask("24")), vector)).is_empty(),
            "an SVG masks with its ink"
        );
        assert!(warnings(&project(&masked("image", &mask("99")), resources))
            .iter()
            .any(|w| w.contains("names no resource")));
        assert!(warnings(&project(&masked("image", &mask("23")), resources))
            .iter()
            .any(|w| w.contains("not a drawing")));
        assert!(warnings(&project(&masked("image", &mask("22")), resources))
            .iter()
            .any(|w| w.contains("no shapes")));
        assert!(
            warnings(&project(&masked("caption", &mask("21")), resources))
                .iter()
                .any(|w| w.contains("masks window video and image layers"))
        );
        assert!(warnings(&project(
            &masked("image", r#","maskInverted":true"#),
            resources
        ))
        .iter()
        .any(|w| w.contains("without a maskResourceID")));
    }

    /// Flying a window that does not exist, and collapsing one that does.
    #[test]
    fn a_flightless_or_collapsed_mask_is_named() {
        let flier = |mask: &str, keyframe: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A30","name":"Shot",
                     "sortIndex":0,"kind":"image","isEnabled":true,
                     "startTime":0,"duration":4{mask},
                     "keyframes":[{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A31",
                        "time":1,"transitionDuration":0{keyframe}}}]}}"#
            )
        };
        let resources = r#","minReaderVersion":14,"resources":[
            {"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A21","kind":"drawing",
             "filename":"m.json","displayName":"Oval","addedAt":0,
             "drawing":{"shapes":[{"id":"S","kind":"oval",
                 "points":[[0.0,0.0],[10.0,10.0]],"strokeColorHex":"FFFFFF",
                 "strokeWidth":1.0,"fillColorHex":"FFFFFF",
                 "arrowStart":false,"arrowEnd":false}]}}]"#;
        let mask = r#","maskResourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A21""#;

        assert!(
            warnings(&project(&flier(mask, r#","maskRotation":45"#), resources)).is_empty(),
            "a flying window over a real mask is the feature"
        );
        assert!(
            warnings(&project(&flier("", r#","maskOffsetX":40"#), resources))
                .iter()
                .any(|w| w.contains("no window to fly"))
        );
        assert!(
            warnings(&project(&flier(mask, r#","maskZoom":0"#), resources))
                .iter()
                .any(|w| w.contains("collapses"))
        );
    }

    /// A video mask is a matte: silent when it has the content's shape,
    /// named when it does not, and placement keyframes on it fly nothing.
    #[test]
    fn a_video_matte_is_checked_for_shape() {
        let layer = |keyframe: &str| {
            format!(
                r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A40","name":"Comment",
                     "sortIndex":0,"kind":"video","isEnabled":true,
                     "startTime":0,"duration":4,
                     "resourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A41",
                     "maskResourceID":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A42",
                     "keyframes":[{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A43",
                        "time":0,"transitionDuration":0{keyframe}}}]}}"#
            )
        };
        let resources = |matte_w: u32, matte_h: u32| {
            format!(
                r#","minReaderVersion":13,"resources":[
                {{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A41","kind":"video",
                 "filename":"c.mov","displayName":"Camera","addedAt":0,
                 "videoNaturalWidth":1280,"videoNaturalHeight":720}},
                {{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A42","kind":"video",
                 "filename":"m.mp4","displayName":"Matte","addedAt":0,
                 "videoNaturalWidth":{matte_w},"videoNaturalHeight":{matte_h}}}]"#
            )
        };
        assert!(
            warnings(&project(&layer(""), &resources(640, 360))).is_empty(),
            "a half-size matte of the same shape is the feature"
        );
        assert!(warnings(&project(&layer(""), &resources(720, 1280)))
            .iter()
            .any(|w| w.contains("lands off the subject")));
        assert!(warnings(&project(
            &layer(r#","maskOffsetX":40"#),
            &resources(640, 360)
        ))
        .iter()
        .any(|w| w.contains("on a matte do nothing")));
    }
    /// A finish (rung 32) outside 0…1 is named with its scale, and a
    /// finish on a slot that shows a picture is named as ignored — the
    /// picture is drawn unlit. A finish in range on a colour slot says
    /// nothing.
    #[test]
    fn a_finish_out_of_range_or_on_a_picture_is_named() {
        let meta = project(
            "",
            r#","resources":[
                {"id":"S","kind":"image","filename":"s.png","displayName":"Shot","addedAt":0},
                {"id":"M","kind":"model","filename":"b.glb","displayName":"Body","addedAt":0,
                 "materials":{"Body":{"colorHex":"@accent","metallic":1.4},
                              "Screen":{"resourceID":"S","roughness":0.3},
                              "Base":{"roughness":0.2}}}]"#,
        );
        let warnings = warnings(&meta);
        let has = |needle: &str| warnings.iter().any(|w| w.contains(needle));
        assert!(has("slot \"Body\" has metallic 1.4"), "{warnings:?}");
        assert!(has("0 dielectric … 1 metal"), "{warnings:?}");
        assert!(
            has("slot \"Screen\" shows a picture AND carries a finish"),
            "{warnings:?}"
        );
        assert!(!has("slot \"Base\""), "{warnings:?}");
        assert_eq!(meta.minimum_reader_version(), 32);

        // A finish WORD (rung 44): a known one on a colour slot or on a
        // screen says nothing (on a screen it is the coat over the
        // picture); a word the vocabulary lacks is named with the words
        // that exist.
        let meta = project(
            "",
            r#","resources":[
                {"id":"S","kind":"image","filename":"s.png","displayName":"Shot","addedAt":0},
                {"id":"M","kind":"model","filename":"b.glb","displayName":"Body","addedAt":0,
                 "materials":{"Body":{"colorHex":"@accent","finish":"brushed"},
                              "Screen":{"resourceID":"S","finish":"glass"},
                              "Base":{"finish":"chrom"}}}]"#,
        );
        let found = super::warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(!has("slot \"Body\""), "{found:?}");
        assert!(!has("slot \"Screen\""), "{found:?}");
        assert!(has("slot \"Base\" has finish \"chrom\""), "{found:?}");
        assert!(has("chrome, brushed, anodized"), "{found:?}");
        assert_eq!(meta.minimum_reader_version(), 44);
    }

    /// A floor word (rung 45): a known one on a stage says nothing; an
    /// unknown one is named with the words that exist; one on a plain
    /// layer is named as doing nothing.
    #[test]
    fn a_floor_is_checked() {
        let meta = project(
            r#"{"id":"S","name":"bench","sortIndex":0,"kind":"stage","floor":"glossy","isEnabled":true,
                "startTime":0,"duration":4,"members":[],"keyframes":[]},
               {"id":"T","name":"table","sortIndex":1,"kind":"stage","floor":"wood","isEnabled":true,
                "startTime":0,"duration":4,"members":[],"keyframes":[]},
               {"id":"C","name":"cap","sortIndex":2,"kind":"caption","floor":"matte","isEnabled":true,
                "startTime":0,"duration":4,"captionText":"Hi","keyframes":[]}"#,
            "",
        );
        let found = super::warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(
            !has("\"bench\" has floor") && !has("\"bench\" has a floor"),
            "{found:?}"
        );
        assert!(has("layer \"table\" has floor \"wood\""), "{found:?}");
        assert!(has("none, matte, satin, glossy, mirror"), "{found:?}");
        assert!(
            has("layer \"cap\" has a floor but is not a stage"),
            "{found:?}"
        );
        assert_eq!(meta.minimum_reader_version(), 45);
    }

    /// The consumer's transport (rung 47): a pause on a video layer and a
    /// composition swap on a video layer say nothing and lift the ladder;
    /// a seek on a caption (nothing to seek) and a composition swap on an
    /// image layer (which cannot show one) are each named.
    #[test]
    fn a_duck_is_checked() {
        let meta = project(
            r#"{"id":"V","name":"voice","sortIndex":0,"kind":"audio","isEnabled":true,"startTime":0,"duration":4,
                "audioFocus":true,"duckDb":-9,"duckRamp":0.3,"keyframes":[]},
               {"id":"B","name":"bed","sortIndex":1,"kind":"audio","isEnabled":true,"startTime":0,"duration":4,
                "duckDb":-9,"keyframes":[]},
               {"id":"W","name":"loud","sortIndex":2,"kind":"audio","isEnabled":true,"startTime":0,"duration":4,
                "audioFocus":true,"duckDb":6,"duckRamp":9,"keyframes":[]}"#,
            "",
        );
        let found = super::warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(!has("\"voice\""), "{found:?}");
        assert!(
            has("layer \"bed\" sets duckDb/duckRamp without \"audioFocus\""),
            "{found:?}"
        );
        assert!(has("\"loud\" duckDb 6 is clamped"), "{found:?}");
        assert!(has("\"loud\" duckRamp 9 is clamped"), "{found:?}");
        assert_eq!(meta.minimum_reader_version(), promo_model::LOSSLESS_READER);
    }

    #[test]
    fn a_transport_is_checked() {
        let meta = project(
            r#"{"id":"V","name":"deck","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":8,"resourceID":"CA",
                "keyframes":[{"id":"K0","time":1,"playback":"pause","transitionDuration":0},
                             {"id":"K1","time":3,"resourceID":"CB","sourceTime":0,"transitionDuration":0}]},
               {"id":"C","name":"cap","sortIndex":1,"kind":"caption","isEnabled":true,"startTime":0,"duration":4,"captionText":"Hi",
                "keyframes":[{"id":"K2","time":1,"sourceTime":2,"transitionDuration":0}]},
               {"id":"I","name":"still","sortIndex":2,"kind":"image","isEnabled":true,"startTime":0,"duration":4,"resourceID":"CA",
                "keyframes":[{"id":"K3","time":2,"resourceID":"CB","transitionDuration":0}]}"#,
            r#","resources":[{"id":"CA","kind":"composition","filename":"","displayName":"A","addedAt":0,"duration":8,"pixelWidth":80,"pixelHeight":50,
                "composition":{"canvasWidth":80,"canvasHeight":50,"layers":[]},"imageCuts":[],"disabledAudioTrackIndices":[]},
               {"id":"CB","kind":"composition","filename":"","displayName":"B","addedAt":0,"duration":8,"pixelWidth":80,"pixelHeight":50,
                "composition":{"canvasWidth":80,"canvasHeight":50,"layers":[]},"imageCuts":[],"disabledAudioTrackIndices":[]}]"#,
        );
        let found = super::warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(!has("\"deck\" keyframe"), "{found:?}");
        assert!(
            has("layer \"cap\" keyframe at 1s carries sourceTime/playback"),
            "{found:?}"
        );
        assert!(
            !has("layer \"still\" keyframe"),
            "an image layer swaps to a composition too: {found:?}"
        );
        assert_eq!(meta.minimum_reader_version(), 47);
    }

    /// A route (rung 40): a good one says nothing; a route with one point,
    /// a member's motionPath naming a flat stroke, a camera looking at a
    /// member the stage lacks and an unknown gaze are each named.
    #[test]
    fn a_route_is_checked() {
        let meta = project(
            r#"{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
                "keyframes":[{"id":"K0","time":0,"camera":{"yaw":0},"transitionDuration":0},
                             {"id":"K1","time":4,"camera":{"yaw":90,"motionPath":{"pathResourceID":"H"},"target":{"member":"GHOST"}},"transitionDuration":4},
                             {"id":"K2","time":5,"camera":{"target":"sideways"},"transitionDuration":0}],
                "members":[
                  {"id":"A","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"CUBE",
                   "keyframes":[{"id":"M0","time":0,"stageOffset":[0,0],"transitionDuration":0},
                                {"id":"M1","time":4,"stageOffset":[1,0],"motionPath":{"pathResourceID":"FLAT"},"transitionDuration":4}]}]}"#,
            r#","resources":[
                {"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
                 "recipe":{"parts":[{"slot":"Cube","shape":{"box":{"size":[1,1,1]}}}]}},
                {"id":"H","kind":"path","filename":"","displayName":"Helix","addedAt":0,
                 "route":{"points":[[0,0,0],[1,1,1]]}},
                {"id":"ONE","kind":"path","filename":"","displayName":"Dot","addedAt":0,
                 "route":{"points":[[0,0,0]],"curve":"wavy"}},
                {"id":"FLAT","kind":"path","filename":"","displayName":"Stroke","addedAt":0,
                 "path":{"start":[0,0],"end":[1,1],"controls":[]}}]"#,
        );
        let found = warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(
            has("resource \"Dot\": a route needs at least two points"),
            "{found:?}"
        );
        assert!(has("route curve \"wavy\" is not one"), "{found:?}");
        assert!(
            has("member \"Cube\" of stage \"Stage\" names a motionPath (FLAT)"),
            "{found:?}"
        );
        assert!(has("looks at member GHOST"), "{found:?}");
        assert!(has("camera target \"sideways\" is not one"), "{found:?}");
        assert!(
            !has("motionPath (H)"),
            "a real route says nothing: {found:?}"
        );
        assert_eq!(meta.minimum_reader_version(), 40);
    }

    /// A morph (rung 39): a good one says nothing; a morph on the canvas, a
    /// morph naming a picture as a body, a progress on an ordinary layer
    /// and a progress past 1 are each named.
    #[test]
    fn a_morph_is_checked() {
        let meta = project(
            r#"{"id":"L","name":"Loose","sortIndex":0,"kind":"drawing","isEnabled":true,
                "startTime":0,"duration":4,"resourceID":"M","keyframes":[]},
               {"id":"C","name":"Cap","sortIndex":1,"kind":"caption","isEnabled":true,
                "startTime":0,"duration":4,"captionText":"Hi",
                "keyframes":[{"id":"K","time":0,"progress":0.5,"transitionDuration":0}]},
               {"id":"S","name":"Stage","sortIndex":2,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
                "keyframes":[],"members":[
                  {"id":"A","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"CUBE","keyframes":[]},
                  {"id":"P","name":"Points","sortIndex":1,"kind":"drawing","isEnabled":true,"startTime":0,"duration":4,"resourceID":"M",
                   "keyframes":[{"id":"P0","time":0,"progress":0,"transitionDuration":0},{"id":"P1","time":4,"progress":1.4,"transitionDuration":4}]}]}"#,
            r#","resources":[
                {"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
                 "recipe":{"parts":[{"slot":"Cube","shape":{"box":{"size":[1,1,1],"faces":true}}}]}},
                {"id":"S1","kind":"image","filename":"s.png","displayName":"Shot","addedAt":0},
                {"id":"M","kind":"particles","filename":"","displayName":"Points","addedAt":0,
                 "particles":{"morph":{"from":"CUBE","to":"S1","count":9000}}}]"#,
        );
        let found = warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(
            has("layer \"Loose\" plays a morph on the canvas"),
            "{found:?}"
        );
        assert!(has("layer \"Cap\" keys `progress`"), "{found:?}");
        assert!(
            has("layer \"Points\" keys a progress outside 0…1"),
            "{found:?}"
        );
        assert!(!has("layer \"Points\" keys `progress`"), "{found:?}");
        assert!(
            has("morph `to` names \"Shot\", a image resource"),
            "{found:?}"
        );
        assert!(has("morph count 9000 is above"), "{found:?}");
        assert!(
            !has("rate 0 and no burst"),
            "a morph has no emitter: {found:?}"
        );
        assert_eq!(meta.minimum_reader_version(), 39);
    }

    /// A picture WORN by its slot (rung 38) takes a finish without
    /// complaint; an unknown mode, a repeat of zero, and wear on a slot
    /// with no picture are each named.
    #[test]
    fn a_worn_picture_is_lit_and_its_wear_is_checked() {
        let meta = project(
            "",
            r#","resources":[
                {"id":"S","kind":"image","filename":"s.png","displayName":"Label","addedAt":0},
                {"id":"M","kind":"model","filename":"b.glb","displayName":"Body","addedAt":0,
                 "materials":{"Body":{"resourceID":"S","mode":"surface","roughness":0.3,"repeat":[3,1]},
                              "Lid":{"resourceID":"S","mode":"glossy"},
                              "Base":{"resourceID":"S","mode":"surface","repeat":[0,1]},
                              "Foot":{"colorHex":"@accent","mode":"surface"}}}]"#,
        );
        let found = warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(
            !has("slot \"Body\""),
            "a worn picture wears its finish: {found:?}"
        );
        assert!(has("slot \"Lid\" has mode \"glossy\""), "{found:?}");
        assert!(has("slot \"Base\" has repeat [0, 1]"), "{found:?}");
        assert!(has("slot \"Foot\" says how a picture is worn"), "{found:?}");
        assert_eq!(meta.minimum_reader_version(), 38);
    }
    /// A stage as one layer (rung 33) is checked one depth deep: a nested
    /// stage, a member naming a stage, a resource on the stage layer, a
    /// sound or plate member, an empty stage, and `members` on a plain
    /// layer are each named.
    #[test]
    fn a_stage_layer_is_checked_one_depth_deep() {
        let meta = project(
            r#"{"id":"S","name":"bench","sortIndex":0,"kind":"stage","isEnabled":true,
                "startTime":0,"duration":4,"resourceID":"X","keyframes":[],
                "members":[
                  {"id":"A","name":"Inner","sortIndex":0,"kind":"stage","isEnabled":true,
                   "startTime":0,"duration":4,"keyframes":[],"members":[]},
                  {"id":"B","name":"Named","sortIndex":1,"kind":"caption","isEnabled":true,
                   "startTime":0,"duration":4,"stage":"other","captionText":"x","keyframes":[]},
                  {"id":"C","name":"Sound","sortIndex":2,"kind":"audio","isEnabled":true,
                   "startTime":0,"duration":4,"keyframes":[]}]},
               {"id":"E","name":"Empty","sortIndex":1,"kind":"stage","isEnabled":true,
                "startTime":0,"duration":4,"keyframes":[],"members":[]},
               {"id":"P","name":"Plain","sortIndex":2,"kind":"caption","isEnabled":true,
                "startTime":0,"duration":4,"captionText":"x","keyframes":[],
                "members":[{"id":"Q","name":"Q","sortIndex":0,"kind":"caption","isEnabled":true,
                            "startTime":0,"duration":4,"captionText":"y","keyframes":[]}]}"#,
            "",
        );
        let warnings = warnings(&meta);
        let has = |needle: &str| warnings.iter().any(|w| w.contains(needle));
        assert!(
            has("stage layer \"bench\" names a resource"),
            "{warnings:?}"
        );
        assert!(
            has("member \"Inner\" of stage \"bench\" is itself a stage"),
            "{warnings:?}"
        );
        assert!(
            has("member \"Named\" of stage \"bench\" names a stage"),
            "{warnings:?}"
        );
        assert!(
            has("member \"Sound\" of stage \"bench\" is a layer of kind audio"),
            "{warnings:?}"
        );
        assert!(has("stage layer \"Empty\" has no members"), "{warnings:?}");
        assert!(
            has("layer \"Plain\" carries `members` but is not a stage layer"),
            "{warnings:?}"
        );
        assert_eq!(meta.minimum_reader_version(), 33);
    }

    /// The flat form is named as legacy, and a member of a stage layer that
    /// keys a placement is told where placement lives.
    #[test]
    fn the_flat_stage_form_is_named_legacy_and_a_member_placement_is_named() {
        let flat = project(
            r#"{"id":"A","name":"Left","sortIndex":0,"kind":"model","isEnabled":true,"stage":"bench",
                "startTime":0,"duration":4,"resourceID":"M","keyframes":[]},
               {"id":"B","name":"Right","sortIndex":1,"kind":"model","isEnabled":true,"stage":"bench",
                "startTime":0,"duration":4,"resourceID":"M","keyframes":[]}"#,
            r#","resources":[{"id":"M","kind":"model","filename":"b.glb","displayName":"Body","addedAt":0}]"#,
        );
        let flat_warnings = warnings(&flat);
        assert!(
            flat_warnings
                .iter()
                .any(|w| w.contains("stage \"bench\" is written in the flat form")),
            "{flat_warnings:?}"
        );
        let nested = project(
            r#"{"id":"S","name":"bench","sortIndex":0,"kind":"stage","isEnabled":true,
                "startTime":0,"duration":4,"keyframes":[],
                "members":[{"id":"A","name":"Left","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":4,"resourceID":"M",
                  "keyframes":[{"id":"K","time":0,"transitionDuration":0,
                    "placement":{"height":300,"anchor":"center"}}]}]}"#,
            r#","resources":[{"id":"M","kind":"model","filename":"b.glb","displayName":"Body","addedAt":0}]"#,
        );
        let nested_warnings = warnings(&nested);
        assert!(
            nested_warnings
                .iter()
                .any(|w| w.contains("member \"Left\" of stage \"bench\" keys a placement")),
            "{nested_warnings:?}"
        );
        assert!(
            !nested_warnings.iter().any(|w| w.contains("flat form")),
            "{nested_warnings:?}"
        );
    }
    /// A text body's recipe is checked: empty text, a depth or size at zero,
    /// a recipe beside a filename, and an over-long line are each named; a
    /// sound recipe says nothing and lifts the rung to 34.
    #[test]
    fn a_text_body_recipe_is_checked() {
        let bad = project(
            "",
            r#","resources":[
                {"id":"A","kind":"model","filename":"old.glb","displayName":"Empty","addedAt":0,
                 "recipe":{"text":{"text":"  ","depth":0}}},
                {"id":"B","kind":"model","filename":"","displayName":"Long","addedAt":0,
                 "recipe":{"text":{"text":"The quick brown fox jumps over the lazy dog and keeps on running far past the fence","size":0}}}]"#,
        );
        let found = warnings(&bad);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(
            has("\"Empty\" carries both a recipe and a filename"),
            "{found:?}"
        );
        assert!(has("\"Empty\": the text body's text is empty"), "{found:?}");
        assert!(has("\"Empty\": the text body's depth is 0"), "{found:?}");
        assert!(
            has("\"Long\": 83 characters make a heavy body"),
            "{found:?}"
        );
        assert!(has("\"Long\": the text body's size is 0"), "{found:?}");
        let good = project(
            "",
            r#","resources":[{"id":"T","kind":"model","filename":"","displayName":"Title","addedAt":0,
                 "recipe":{"text":{"text":"Hello","bold":true}}}]"#,
        );
        let quiet = warnings(&good);
        assert!(!quiet.iter().any(|w| w.contains("\"Title\"")), "{quiet:?}");
        assert_eq!(good.minimum_reader_version(), 34);
        let odd = project(
            "",
            r#","resources":[{"id":"W","kind":"model","filename":"","displayName":"Watch","addedAt":0,
                 "recipe":{"device":{"kind":"watch"}}}]"#,
        );
        let found = warnings(&odd);
        assert!(
            found
                .iter()
                .any(|w| w.contains("device recipe kind \"watch\" is not a body")),
            "{found:?}"
        );
        let parts = project(
            "",
            r#","resources":[{"id":"S","kind":"model","filename":"","displayName":"Stand","addedAt":0,
                 "recipe":{"parts":[{"shape":{"cylinder":{"radius":0,"height":1}}},
                                    {"slot":"Ring","shape":{"torus":{"radius":0.2,"tube":0.5}}},
                                    {"shape":{"box":{"size":[1,0.2,0.5]}}}]}}]"#,
        );
        let found = warnings(&parts);
        assert!(
            found
                .iter()
                .any(|w| w.contains("part 1 (Body): a cylinder needs")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|w| w.contains("part 2 (Ring): a torus needs")),
            "{found:?}"
        );
        assert!(!found.iter().any(|w| w.contains("part 3")), "{found:?}");
        assert_eq!(parts.minimum_reader_version(), 37);
    }
    /// The 2.5D tricks are named as legacy with their replacement: a
    /// caption's depth and tilt, and a device frame on a resource.
    #[test]
    fn the_2_5d_tricks_are_named_legacy() {
        let meta = project(
            r#"{"id":"C","name":"Title","sortIndex":0,"kind":"caption","isEnabled":true,
                "startTime":0,"duration":4,"captionText":"Hi",
                "captionStyle":{"depth":{"count":6,"offset":[2,2]}},
                "keyframes":[{"id":"K","time":0,"transitionDuration":0,"tiltY":30}]},
               {"id":"P","name":"Phone","sortIndex":1,"kind":"image","isEnabled":true,
                "startTime":0,"duration":4,"resourceID":"S","keyframes":[]}"#,
            r#","resources":[{"id":"S","kind":"image","filename":"s.png","displayName":"Shot","addedAt":0,
                 "frame":{"kind":"device","material":"spaceBlack"}}]"#,
        );
        let found = warnings(&meta);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(has("caption \"Title\" uses 2.5D `depth`"), "{found:?}");
        assert!(has("caption \"Title\" keys a 2.5D tilt"), "{found:?}");
        assert!(has("resource \"Shot\" wears a device FRAME"), "{found:?}");
    }
    /// An environment preset the pass does not have, or a zero intensity,
    /// is named; a known preset says nothing and lifts the rung to 35.
    #[test]
    fn a_scene_environment_is_checked() {
        let mut odd = project("", "");
        odd.composition_settings.environment = Some(promo_model::SceneEnvironment {
            preset: "cathedral".into(),
            resource_id: None,
            intensity: Some(0.0),
            rotation: None,
        });
        let found = warnings(&odd);
        assert!(
            found
                .iter()
                .any(|w| w.contains("names preset \"cathedral\"")),
            "{found:?}"
        );
        assert!(
            found.iter().any(|w| w.contains("has intensity 0")),
            "{found:?}"
        );
        let mut fine = project("", "");
        fine.composition_settings.environment = Some(promo_model::SceneEnvironment {
            preset: "studio".into(),
            resource_id: None,
            intensity: None,
            rotation: Some(90.0),
        });
        let quiet = warnings(&fine);
        assert!(
            !quiet.iter().any(|w| w.contains("environment")),
            "{quiet:?}"
        );
        assert_eq!(fine.minimum_reader_version(), 35);

        // A picture of the world (rung 46): a panorama the project has says
        // nothing; a missing one, a non-image, and a square one are named.
        let mut room = project(
            "",
            r#","resources":[
                {"id":"PANO","kind":"image","filename":"room.jpg","displayName":"Room","addedAt":0,
                 "pixelWidth":2048,"pixelHeight":1024},
                {"id":"SQ","kind":"image","filename":"sq.jpg","displayName":"Square","addedAt":0,
                 "pixelWidth":1024,"pixelHeight":1024},
                {"id":"V","kind":"video","filename":"v.mp4","displayName":"Clip","addedAt":0}]"#,
        );
        let picture = |id: &str| promo_model::SceneEnvironment {
            preset: String::new(),
            resource_id: Some(id.into()),
            intensity: None,
            rotation: None,
        };
        room.composition_settings.environment = Some(picture("PANO"));
        let quiet = warnings(&room);
        assert!(
            !quiet.iter().any(|w| w.contains("environment")),
            "{quiet:?}"
        );
        assert_eq!(room.minimum_reader_version(), 46);
        room.composition_settings.environment = Some(picture("GHOST"));
        assert!(warnings(&room)
            .iter()
            .any(|w| w.contains("does not have (GHOST)")));
        room.composition_settings.environment = Some(picture("V"));
        assert!(warnings(&room)
            .iter()
            .any(|w| w.contains("which is not an image")));
        room.composition_settings.environment = Some(picture("SQ"));
        assert!(warnings(&room)
            .iter()
            .any(|w| w.contains("twice as wide as tall")));
    }
    /// A particle recipe is checked: a rate of zero with no burst, a bad
    /// life, an unknown shape, and the wrong layer kind are each named; a
    /// confetti burst on a drawing layer says nothing and lifts the rung.
    #[test]
    fn a_particle_system_is_checked() {
        let odd = project(
            r#"{"id":"L","name":"Sparks","sortIndex":0,"kind":"image","isEnabled":true,
                "startTime":0,"duration":4,"resourceID":"P","keyframes":[]}"#,
            r#","resources":[{"id":"P","kind":"particles","filename":"","displayName":"Sparks","addedAt":0,
                 "particles":{"rate":0,"life":[2,1],"shape":"star"}}]"#,
        );
        let found = warnings(&odd);
        let has = |needle: &str| found.iter().any(|w| w.contains(needle));
        assert!(
            has("\"Sparks\": rate 0 and no burst emit nothing"),
            "{found:?}"
        );
        assert!(has("\"Sparks\": life [2.0, 1.0]"), "{found:?}");
        assert!(has("shape \"star\" is not one"), "{found:?}");
        assert!(
            has("layer \"Sparks\" plays a particles resource but is a image layer"),
            "{found:?}"
        );
        let fine = project(
            r#"{"id":"L","name":"Confetti","sortIndex":0,"kind":"drawing","isEnabled":true,
                "startTime":1,"duration":3,"resourceID":"P","keyframes":[]}"#,
            r#","resources":[{"id":"P","kind":"particles","filename":"","displayName":"Confetti","addedAt":0,
                 "particles":{"burst":120,"rate":0,"shape":"square","colors":["@accent","FFFFFF"]}}]"#,
        );
        let quiet = warnings(&fine);
        assert!(!quiet.iter().any(|w| w.contains("Confetti")), "{quiet:?}");
        assert_eq!(fine.minimum_reader_version(), 36);
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    /// `settings` and `resources`/`layers` fragments, spliced into a file.
    fn project(settings: &str, resources: &str, layers: &str) -> ProjectMetadata {
        ProjectMetadata::from_json(&format!(
            // Declares 17 throughout: a palette RESOURCE needs that rung,
            // and an under-declared file warns about it, which would drown
            // out what these tests are actually looking at.
            r#"{{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v","createdAt":0,
                 "state":"recorded","trimStart":0,"trimEnd":0,"videoDuration":0,
                 "subtitles":[],"minReaderVersion":17,
                 "compositionSettings":{{"canvasWidth":1920,"canvasHeight":1080{settings}}},
                 "resources":[{resources}],"layers":[{layers}]}}"#
        ))
        .expect("fixture")
    }

    const PALETTE: &str = r#","palette":[{"name":"text","colorHex":"FFFFFF"}]"#;

    fn caption(colour: &str) -> String {
        format!(
            r#"{{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A03","name":"C","sortIndex":0,
                 "kind":"caption","isEnabled":true,"startTime":0,"keyframes":[],
                 "captionStyle":{{"textColorHex":"{colour}"}}}}"#
        )
    }

    #[test]
    fn an_undefined_name_is_named() {
        let warnings = warnings(&project(PALETTE, "", &caption("@brand")));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("\"@brand\"") && w.contains("renders black")),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_defined_name_says_nothing() {
        assert!(warnings(&project(PALETTE, "", &caption("@text"))).is_empty());
    }

    /// Every fenced ```json block in the quick schema is a COMPLETE
    /// project the doc tells people to copy — so each must decode with the
    /// renderers' own parser and validate without a single warning. This
    /// is what keeps a recipe from rotting as the format moves: break a
    /// spelling anywhere and the doc's own examples fail here first.
    #[test]
    fn every_quick_schema_recipe_validates_clean() {
        let doc = promo_model::SCHEMA_QUICK;
        let recipes = promo_model::quick_schema_recipes();
        assert_eq!(recipes.len(), 6, "six recipes, as promised");
        for (index, recipe) in recipes.iter().enumerate() {
            let meta = promo_model::ProjectMetadata::from_json(recipe)
                .unwrap_or_else(|e| panic!("recipe {index} does not decode: {e}"));
            // A sequenced recipe's slides sit where its song's beats put
            // them, so how its end meets its content is checked once the
            // beats are measured (beat_cut_recipe_validates_and_renders).
            let sequenced = meta.composition_settings.sequence.is_some();
            let found: Vec<String> = warnings(&meta)
                .into_iter()
                .filter(|w| !(sequenced && w.contains("of nothing at the end")))
                // The narrated recipe's take is an honest placeholder.
                .filter(|w| !w.contains("is a silent placeholder"))
                .collect();
            assert!(
                found.is_empty(),
                "recipe {index} ({}) warns: {found:?}",
                meta.name
            );
            // Each recipe carries the stamp an agent copies with it: 34,
            // even where its fields need less — never less than they need
            // (the beat-cut recipe's musical times need the musical reader).
            let stamp = meta.minimum_reader_version().max(34);
            assert_eq!(meta.min_reader_version, Some(stamp), "recipe {index} stamp");
        }
        let prose_lines = doc[..doc.find("```json").unwrap()].lines().count();
        assert!(
            prose_lines <= 90,
            "the subset stayed readable once; keep it that way ({prose_lines} lines)"
        );
        assert!(
            doc.contains("promo_schema_full"),
            "and it names the full door"
        );
    }

    /// A caption's size is its fontSize; a placement that also states
    /// height/width/mode is saying something nothing reads.
    #[test]
    fn a_sizing_caption_placement_is_named() {
        let layers = r#"{"id":"C","name":"Headline","sortIndex":0,"kind":"caption",
            "isEnabled":true,"startTime":0,"captionText":"words",
            "captionStyle":{"placement":{"height":300,"anchor":"bottom"}},
            "keyframes":[]}"#;
        let found = warnings(&project("", "", layers));
        assert!(
            found
                .iter()
                .any(|w| w.contains("only anchor and offset are read")),
            "{found:?}"
        );
    }

    /// Two records wearing one id would be folded into ONE by the apps'
    /// door — short ids are minted into UUIDs by value — so the collision
    /// is named before it becomes a merge.
    #[test]
    fn a_shared_id_is_named() {
        let layers = r#"{"id":"clip","name":"A","sortIndex":0,"kind":"image",
            "isEnabled":true,"startTime":0,"keyframes":[]},
            {"id":"clip","name":"B","sortIndex":1,"kind":"image",
            "isEnabled":true,"startTime":0,"keyframes":[]}"#;
        let found = warnings(&project("", "", layers));
        assert!(
            found.iter().any(|w| w.contains(r#""clip" is used by 2"#)),
            "{found:?}"
        );
    }

    /// A palette entry is a DEFINITION. Its own name is not a USE — but a
    /// definition holding a reference is a chain the engine does not
    /// follow, and that is said out loud instead of rendering black in
    /// silence.
    #[test]
    fn the_palettes_own_entries_are_definitions_not_uses() {
        let defs = r#","palette":[{"name":"text","colorHex":"@text"}]"#;
        let found = warnings(&project(defs, "", ""));
        assert!(
            !found.iter().any(|w| w.contains("no palette entry defines")),
            "its own name is not a use: {found:?}"
        );
        assert!(
            found
                .iter()
                .any(|w| w.contains("definition, not a reference")),
            "but the chain is named: {found:?}"
        );
    }

    /// The reason the walk runs over the SERIALIZED document: these two
    /// fields are resolved by the engine but were invisible to the app's
    /// hand-written colour walk for as long as it existed. A field-by-field
    /// validator would have the same blind spot.
    #[test]
    fn deep_fields_are_walked_too() {
        let tinted = r#"{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A04","name":"L","sortIndex":0,
             "kind":"image","isEnabled":true,"startTime":0,"keyframes":[],
             "adjustments":{"tintHex":"@warm","tintAmount":0.5}}"#;
        let reveal = r#"{"id":"D65E2A61-33DD-4BA1-B1F6-9F2E5C8B0A05","name":"K","sortIndex":1,
             "kind":"caption","isEnabled":true,"startTime":0,"keyframes":[],
             "captionStyle":{"reveal":{"mode":"highlight","highlightColorHex":"@pop"}}}"#;
        let found = warnings(&project(PALETTE, "", &format!("{tinted},{reveal}")));
        assert!(found.iter().any(|w| w.contains("@warm")), "{found:?}");
        assert!(found.iter().any(|w| w.contains("@pop")), "{found:?}");
    }

    /// The CLI renders the file as it stands. When the settings copy has
    /// drifted from the resource it follows, that is what it draws.
    #[test]
    fn a_stale_settings_copy_is_named() {
        let settings = concat!(
            r#","palette":[{"name":"text","colorHex":"000000"}]"#,
            r#","paletteResourceID":"CCCCCCCC-0000-4000-8000-000000000041""#
        );
        let resource = r#"{"id":"CCCCCCCC-0000-4000-8000-000000000041","kind":"palette",
             "filename":"","displayName":"Studio Dark","addedAt":0,
             "palette":[{"name":"text","colorHex":"FFFFFF"}]}"#;
        let found = warnings(&project(settings, resource, ""));
        assert!(
            found.iter().any(|w| w.contains("differs from the palette")),
            "{found:?}"
        );

        // Agreeing says nothing.
        let agreeing = concat!(
            r#","palette":[{"name":"text","colorHex":"FFFFFF"}]"#,
            r#","paletteResourceID":"CCCCCCCC-0000-4000-8000-000000000041""#
        );
        let quiet = warnings(&project(agreeing, resource, ""));
        assert!(quiet.is_empty(), "{quiet:?}");
    }

    #[test]
    fn a_selection_naming_nothing_is_named() {
        let settings = r#","paletteResourceID":"CCCCCCCC-0000-4000-8000-0000000000FF""#;
        let found = warnings(&project(settings, "", ""));
        assert!(
            found.iter().any(|w| w.contains("not a resource")),
            "{found:?}"
        );
    }
}

#[cfg(test)]
mod trailing_blank_tests {
    use super::*;

    fn project(video_duration: f64) -> ProjectMetadata {
        ProjectMetadata::from_json(
            &serde_json::json!({
                "id": "P", "name": "P", "createdAt": 0, "state": "recorded",
                "trimStart": 0, "trimEnd": video_duration, "videoDuration": video_duration,
                "subtitles": [],
                "compositionSettings": {"canvasWidth": 160, "canvasHeight": 90, "fps": 30},
                "layers": [
                    {"id": "bg", "name": "Ground", "sortIndex": 0, "kind": "background",
                     "isEnabled": true, "startTime": 0, "duration": video_duration,
                     "keyframes": []},
                    {"id": "a", "name": "A", "sortIndex": 1, "kind": "caption",
                     "isEnabled": true, "startTime": 0, "duration": 3,
                     "captionText": "x", "keyframes": []}
                ]
            })
            .to_string(),
        )
        .unwrap()
    }

    /// The project running past everything it shows is named, with the
    /// gap and where to end; one that ends with its content says nothing.
    #[test]
    fn a_blank_tail_is_named() {
        let said = warnings(&project(3.57));
        assert!(
            said.iter().any(|w| w.contains(
                "the project runs to 3.57 s, but its last picture ends at 3.00 s — 0.57 s of \
                 nothing at the end"
            )),
            "{said:?}"
        );
        assert!(
            !warnings(&project(3.01))
                .iter()
                .any(|w| w.contains("of nothing")),
            "within half a frame"
        );
        // The suggestion names everything holding the end out — the stored
        // length AND the background — and doing what it says ends it.
        let said = warnings(&project(3.57))
            .into_iter()
            .find(|w| w.contains("of nothing"))
            .unwrap();
        assert!(
            said.contains("videoDuration and trimEnd (3.570 s) to 3.000"),
            "{said}"
        );
        assert!(
            said.contains("the background \"Ground\" (ends 3.570 s)"),
            "{said}"
        );
        let mut fixed = project(3.57);
        fixed.video_duration = 3.0;
        fixed.trim_end = 3.0;
        fixed.layers.as_mut().unwrap()[0].duration = Some(3.0);
        assert!(
            !warnings(&fixed).iter().any(|w| w.contains("of nothing")),
            "the suggestion works"
        );
    }

    /// Issue #19: the overshoot curves validate clean; `overshoot` beside an
    /// easing it does not shape is a value with no effect, and one outside
    /// 0…1 is named with what the curve uses.
    #[test]
    fn overshoot_easings_validate_and_a_stray_overshoot_is_named() {
        let meta = ProjectMetadata::from_json(
            r#"{"id":"P","name":"Pop","createdAt":0,"state":"recorded","trimStart":0,
                "trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{"canvasWidth":320,"canvasHeight":320},
                "resources":[],
                "layers":[{"id":"L","name":"bg","sortIndex":0,"kind":"background","isEnabled":true,
                  "startTime":0,"duration":4,"keyframes":[
                  {"id":"A","time":0,"zoom":0,"transitionDuration":0},
                  {"id":"B","time":1,"zoom":1,"transitionDuration":1,"easing":"easeOutBack","overshoot":0.2},
                  {"id":"C","time":2,"rotation":10,"transitionDuration":1,"easing":"easeOutElastic"},
                  {"id":"D","time":3,"zoom":2,"transitionDuration":1,"easing":"easeOutBounce"},
                  {"id":"E","time":3.5,"rotation":0,"transitionDuration":0.5,"easing":"easeInOut","overshoot":0.2},
                  {"id":"F","time":4,"zoom":1,"transitionDuration":0.5,"easing":"easeInBack","overshoot":3}]}]}"#,
        )
        .unwrap();
        let said = warnings(&meta);
        let about: Vec<&String> = said.iter().filter(|w| w.contains("overshoot")).collect();
        assert_eq!(about.len(), 2, "{said:?}");
        assert!(
            about
                .iter()
                .any(|w| w.contains("at 3.5s: overshoot does nothing with easing \"easeInOut\"")),
            "{about:?}"
        );
        assert!(
            about
                .iter()
                .any(|w| w.contains("at 4s: overshoot 3 is outside 0–1 — the curve uses 1")),
            "{about:?}"
        );
        assert!(
            !said.iter().any(|w| w.contains("not read here")),
            "{said:?}"
        );
    }
}
