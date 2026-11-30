//! Audio volume math — keyframed gain resolution and ramp-segment building
//! (`AVMutableAudioMixInputParameters` feeding), plus focus-ducking spans.
//! Values are `f32` exactly where Swift uses `Float`, so results are
//! bit-identical with the Swift implementation.

use crate::mapping::ExtendedPause;
use promo_model::{
    ProjectLayer, ProjectLayerKind, ProjectMetadata, ProjectResourceKind, VideoTrimRange,
};

/// Anchor tuple from Swift `volumeAnchors(defaultGain:)`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct VolumeAnchor {
    time: f64,
    value: f32,
    transition: f64,
}

fn volume_anchors(layer: &ProjectLayer, default_gain: f32) -> Vec<VolumeAnchor> {
    let mut anchors: Vec<VolumeAnchor> = {
        let mut keyed: Vec<_> = layer
            .keyframes
            .iter()
            .filter(|k| k.gain.is_some())
            .collect();
        keyed.sort_by(|a, b| {
            a.time
                .partial_cmp(&b.time)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        keyed
            .iter()
            .map(|k| VolumeAnchor {
                time: k.time,
                value: k.gain.unwrap_or(default_gain),
                transition: k.transition_duration,
            })
            .collect()
    };
    if anchors.is_empty() {
        return anchors;
    }
    if anchors[0].time > 0.0001 {
        anchors.insert(
            0,
            VolumeAnchor {
                time: 0.0,
                value: default_gain,
                transition: 0.0,
            },
        );
    }
    anchors
}

/// Swift `ProjectLayer.gain(atLocalTime:defaultGain:)` — the resolved volume
/// at a local time, hold-then-ease between anchors.
pub fn layer_gain(layer: &ProjectLayer, local_time: f64, default_gain: f32) -> f32 {
    let anchors = volume_anchors(layer, default_gain);
    let (Some(first), Some(last)) = (anchors.first(), anchors.last()) else {
        return default_gain;
    };
    if local_time <= first.time {
        return first.value;
    }
    if local_time >= last.time {
        return last.value;
    }
    for pair in anchors.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if local_time >= a.time && local_time <= b.time {
            let gap = b.time - a.time;
            let effective_transition = b.transition.min(gap);
            let transition_start = b.time - effective_transition;
            if local_time < transition_start {
                return a.value;
            }
            let progress: f32 = if effective_transition > 0.0 {
                ((local_time - transition_start) / effective_transition) as f32
            } else {
                1.0
            };
            return a.value + (b.value - a.value) * progress;
        }
    }
    first.value
}

/// Swift `ProjectLayer.GainRampSegment`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GainRampSegment {
    pub start_time: f64,
    pub end_time: f64,
    pub start_value: f32,
    pub end_value: f32,
}

/// Swift `ProjectLayer.gainRampSegments(defaultGain:)` — layer-local ramps;
/// empty when the layer has no gain keyframes.
pub fn gain_ramp_segments(layer: &ProjectLayer, default_gain: f32) -> Vec<GainRampSegment> {
    let anchors = volume_anchors(layer, default_gain);
    if anchors.is_empty() {
        return Vec::new();
    }
    if anchors.len() == 1 {
        return vec![GainRampSegment {
            start_time: 0.0,
            end_time: 0.0,
            start_value: anchors[0].value,
            end_value: anchors[0].value,
        }];
    }

    let mut segments = Vec::new();
    for pair in anchors.windows(2) {
        let (prev, curr) = (pair[0], pair[1]);
        let gap = curr.time - prev.time;
        if gap < 0.001 {
            continue;
        }
        let ease_window = curr.transition.min(gap);

        // Hold prev's value during the pre-ease window.
        let hold_end = curr.time - ease_window;
        if hold_end > prev.time + 0.001 {
            segments.push(GainRampSegment {
                start_time: prev.time,
                end_time: hold_end,
                start_value: prev.value,
                end_value: prev.value,
            });
        }

        if ease_window > 0.001 {
            segments.push(GainRampSegment {
                start_time: hold_end,
                end_time: curr.time,
                start_value: prev.value,
                end_value: curr.value,
            });
        } else {
            // Instantaneous step: anchor curr's value at curr.time.
            segments.push(GainRampSegment {
                start_time: curr.time,
                end_time: curr.time,
                start_value: curr.value,
                end_value: curr.value,
            });
        }
    }
    segments
}

/// Swift `RecordingProject.audioFocusIntervals()` — output-time spans during
/// which any enabled, audio-focused layer plays (raw, unmerged), in
/// `orderedLayers` order.
pub fn audio_focus_intervals(project: &ProjectMetadata) -> Vec<(f64, f64)> {
    let mut layers: Vec<&ProjectLayer> = project.layers.as_deref().unwrap_or(&[]).iter().collect();
    layers.sort_by_key(|l| l.sort_index);
    layers
        .iter()
        .filter_map(|layer| {
            if !layer.is_enabled || !layer.is_audio_focused() {
                return None;
            }
            let start = layer.start_time.max(0.0);
            let end = start + layer.duration.unwrap_or(0.0).max(0.0);
            (end > start).then_some((start, end))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Mix-graph math (Swift `AudioTimelineBuilder` twins): the per-track
// amplitude automation that AVFoundation (today) or the PCM mixer (core)
// executes. All f32 exactly where Swift uses Float.

/// A volume breakpoint on the output timeline. Consecutive points with
/// different volumes describe a linear ramp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumePoint {
    pub time: f64,
    pub volume: f32,
}

/// Swift `AudioTimelineBuilder.amplitude(forFraction:)` — perceptual taper:
/// squared fraction (50% ≈ −12 dB, 10% ≈ −40 dB).
pub fn amplitude_for_fraction(fraction: f32) -> f32 {
    let f = fraction.clamp(0.0, 1.0);
    f * f
}

/// Swift `mergeIntervals` — sorted, disjoint union of (start, end) spans.
pub fn merge_intervals(intervals: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut sorted: Vec<(f64, f64)> = intervals.iter().copied().filter(|(a, b)| b > a).collect();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut iter = sorted.into_iter();
    let Some(mut current) = iter.next() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for interval in iter {
        if interval.0 <= current.1 {
            current.1 = current.1.max(interval.1);
        } else {
            result.push(current);
            current = interval;
        }
    }
    result.push(current);
    result
}

/// Swift `duckGate(at:mergedFocus:duckFactor:ramp:)` — linear-amplitude duck
/// multiplier: 1 outside any focus interval, `duck_factor` fully inside,
/// `ramp`-second linear fades on the edges.
pub fn duck_gate(t: f64, merged_focus: &[(f64, f64)], duck_factor: f32, ramp: f64) -> f32 {
    for &(f0, f1) in merged_focus {
        if t <= f0 - ramp || t >= f1 + ramp {
            continue;
        }
        if t >= f0 && t <= f1 {
            return duck_factor;
        }
        if t < f0 {
            let p = if ramp > 0.0 {
                ((t - (f0 - ramp)) / ramp) as f32
            } else {
                1.0
            };
            return 1.0 + (duck_factor - 1.0) * p;
        }
        let p = if ramp > 0.0 {
            (((f1 + ramp) - t) / ramp) as f32
        } else {
            1.0
        };
        return 1.0 + (duck_factor - 1.0) * p;
    }
    1.0
}

/// Swift `sampleAutomation(at:points:)` — linear interpolation over a sorted
/// fraction-domain curve, clamped outside its range.
pub fn sample_automation(t: f64, points: &[VolumePoint]) -> f32 {
    let Some(first) = points.first() else {
        return 1.0;
    };
    if t <= first.time {
        return first.volume;
    }
    let Some(last) = points.last() else {
        return first.volume;
    };
    if t >= last.time {
        return last.volume;
    }
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t >= a.time && t <= b.time {
            let span = b.time - a.time;
            let p = if span > 0.0 {
                ((t - a.time) / span) as f32
            } else {
                1.0
            };
            return a.volume + (b.volume - a.volume) * p;
        }
    }
    last.volume
}

/// One focused layer's duck on the output timeline: while it plays
/// (`start..end`), every other sound is multiplied by `duck_factor`, faded
/// in over `ramp` seconds before and out over `ramp` after.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FocusSpan {
    pub start: f64,
    pub end: f64,
    pub duck_factor: f32,
    pub ramp: f64,
}

impl FocusSpan {
    /// `layer`'s duck (its `duckDb` and `duckRamp`) over `start..end`.
    pub fn of(layer: &ProjectLayer, start: f64, end: f64) -> FocusSpan {
        FocusSpan {
            start,
            end,
            duck_factor: layer.duck_factor(),
            ramp: layer.duck_ramp_seconds(),
        }
    }
}

/// Swift `levelPoints(...)` — the final per-track amplitude breakpoints:
/// user automation through the perceptual taper, multiplied by the focus
/// duck gate. Empty when the result is constant full amplitude.
#[allow(clippy::too_many_arguments)]
pub fn level_points(
    automation: &[VolumePoint],
    track_start: f64,
    track_end: f64,
    focus_intervals: &[(f64, f64)],
    is_focused: bool,
    duck_factor: f32,
    ramp: f64,
) -> Vec<VolumePoint> {
    let spans: Vec<FocusSpan> = focus_intervals
        .iter()
        .map(|&(start, end)| FocusSpan {
            start,
            end,
            duck_factor,
            ramp,
        })
        .collect();
    level_points_ducked(automation, track_start, track_end, &spans, is_focused)
}

/// [`level_points`] with each focus span carrying its own depth and ramp
/// (layer `duckDb` / `duckRamp`). Spans of one depth and ramp merge as
/// before; where ducks of different settings overlap, the deepest wins.
pub fn level_points_ducked(
    automation: &[VolumePoint],
    track_start: f64,
    track_end: f64,
    focus: &[FocusSpan],
    is_focused: bool,
) -> Vec<VolumePoint> {
    if track_end <= track_start {
        return Vec::new();
    }
    let Some(first_auto) = automation.first() else {
        return Vec::new();
    };
    // One merged list per (depth, ramp): the gate of each, the lowest wins.
    type Group = (f32, f64, Vec<(f64, f64)>);
    let mut groups: Vec<Group> = Vec::new();
    if !is_focused {
        for span in focus {
            let lo = span.start.max(track_start);
            let hi = span.end.min(track_end);
            if hi <= lo {
                continue;
            }
            match groups
                .iter_mut()
                .find(|g| g.0 == span.duck_factor && g.1 == span.ramp)
            {
                Some(group) => group.2.push((lo, hi)),
                None => groups.push((span.duck_factor, span.ramp, vec![(lo, hi)])),
            }
        }
        for group in groups.iter_mut() {
            group.2 = merge_intervals(&group.2);
        }
    }
    let gate = |t: f64| {
        groups
            .iter()
            .map(|(factor, ramp, merged)| duck_gate(t, merged, *factor, *ramp))
            .fold(1.0f32, f32::min)
    };

    let mut times = vec![track_start, track_end];
    for p in automation {
        if p.time > track_start && p.time < track_end {
            times.push(p.time);
        }
    }
    for (_, ramp, merged) in &groups {
        for &(lo, hi) in merged {
            for edge in [lo - ramp, lo, hi, hi + ramp] {
                if edge > track_start && edge < track_end {
                    times.push(edge);
                }
            }
        }
    }
    // Millisecond quantization + dedup + sort (Swift: Set of rounded values).
    let mut sorted_times: Vec<f64> = times
        .iter()
        .map(|t| (t * 1000.0).round() / 1000.0)
        .collect();
    sorted_times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sorted_times.dedup();

    let mut points: Vec<VolumePoint> = Vec::new();
    for t in sorted_times {
        let frac = if automation.len() == 1 {
            first_auto.volume
        } else {
            sample_automation(t, automation)
        };
        let amp = amplitude_for_fraction(frac) * gate(t);
        if let Some(last) = points.last_mut() {
            if (last.time - t).abs() < 0.000_1 {
                *last = VolumePoint {
                    time: t,
                    volume: amp,
                };
                continue;
            }
        }
        points.push(VolumePoint {
            time: t,
            volume: amp,
        });
    }
    if points.iter().all(|p| (p.volume - 1.0).abs() < 0.000_1) {
        return Vec::new();
    }
    points
}

// ---------------------------------------------------------------------------
// The mix graph's INPUTS (Swift `AudioTimelineBuilder.audioInputs`,
// `placedSegments`, `scaledSegments`): which layers make sound, which slice
// of their file plays where on the output timeline, and at what level. The
// executor differs per host — AVFoundation in the apps, `mix_chunk` in the
// CLI — but the graph they execute is decided here, once.

/// While any focused layer plays, every other audible track is ducked to
/// this fraction of its amplitude (≈ −14 dB). Swift `duckFactor`.
pub const DUCK_FACTOR: f32 = 0.2;
/// Seconds of linear fade into and out of a duck, so it never clicks.
/// Swift `duckRamp`.
pub const DUCK_RAMP: f64 = 0.1;

/// One source slice placed on the output timeline. Swift `PlacedSegment`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedSegment {
    pub source_start: f64,
    pub duration: f64,
    pub output_start: f64,
}

/// Swift `placedSegments`: lay a layer's trim `ranges` end to end from
/// `start_output`, stopping once `layer_limit` output seconds are consumed
/// (the last range truncated to fit). Extended pauses open silent gaps at
/// their media time and push everything after them later. Empty or inverted
/// ranges are skipped. Pure — no media is touched.
pub fn placed_segments(
    ranges: &[VideoTrimRange],
    start_output: f64,
    layer_limit: f64,
    extended_pauses: &[ExtendedPause],
) -> Vec<PlacedSegment> {
    if layer_limit <= 0.0 {
        return Vec::new();
    }
    struct MediaPause {
        media_time: f64,
        duration: f64,
    }
    let mut sorted: Vec<&ExtendedPause> = extended_pauses
        .iter()
        .filter(|p| p.duration > 0.000_1 && p.start_time < layer_limit)
        .collect();
    sorted.sort_by(|a, b| {
        a.start_time
            .partial_cmp(&b.start_time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut inserted = 0.0;
    let media_pauses: Vec<MediaPause> = sorted
        .iter()
        .map(|p| {
            let pause = MediaPause {
                media_time: (p.start_time - inserted).max(0.0),
                duration: p.duration,
            };
            inserted += p.duration;
            pause
        })
        .collect();

    let mut result = Vec::new();
    let mut media_cursor = 0.0;
    'ranges: for r in ranges.iter().filter(|r| r.end > r.start) {
        let media_end = media_cursor + (r.end - r.start);
        let cuts: Vec<f64> = media_pauses
            .iter()
            .map(|p| p.media_time)
            .filter(|&t| t > media_cursor + 0.000_1 && t < media_end - 0.000_1)
            .collect();
        let mut boundaries = vec![media_cursor];
        boundaries.extend(cuts);
        boundaries.push(media_end);
        for pair in boundaries.windows(2) {
            let (piece_start, piece_end) = (pair[0], pair[1]);
            let pause_offset: f64 = media_pauses
                .iter()
                .filter(|p| p.media_time <= piece_start + 0.000_1)
                .map(|p| p.duration)
                .sum();
            let local_output_start = piece_start + pause_offset;
            if local_output_start >= layer_limit {
                break 'ranges;
            }
            let segment_duration = (piece_end - piece_start).min(layer_limit - local_output_start);
            if segment_duration <= 0.0 {
                continue;
            }
            result.push(PlacedSegment {
                source_start: r.start + (piece_start - media_cursor),
                duration: segment_duration,
                output_start: start_output + local_output_start,
            });
        }
        media_cursor = media_end;
    }
    result
}

/// A `PlacedSegment` on the TIMELINE clock: the source slice is unchanged,
/// where it lands and how long it occupies the timeline are divided by the
/// playback speed. Swift `ScaledSegment`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScaledSegment {
    pub source_start: f64,
    pub source_duration: f64,
    pub output_start: f64,
    pub output_duration: f64,
}

/// Swift `scaledSegments`: the concatenation walk runs on the source-side 1x
/// clock (ranges, pauses and the length cap all in source seconds), and only
/// the OUTPUT placement is divided by `speed` at the end. `layer_limit` is
/// timeline seconds, converted to source seconds on the way in.
pub fn scaled_segments(
    ranges: &[VideoTrimRange],
    start_output: f64,
    layer_limit: f64,
    extended_pauses: &[ExtendedPause],
    speed: f64,
) -> Vec<ScaledSegment> {
    let clamped = if speed.is_finite() {
        speed.clamp(0.1, 10.0)
    } else {
        1.0
    };
    placed_segments(ranges, 0.0, layer_limit * clamped, extended_pauses)
        .into_iter()
        .map(|seg| ScaledSegment {
            source_start: seg.source_start,
            source_duration: seg.duration,
            output_start: start_output + seg.output_start / clamped,
            output_duration: seg.duration / clamped,
        })
        .collect()
}

/// Where an input's sound comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioSource {
    /// A declared resource's file (by resource id).
    Resource(String),
    /// A caption's narration clip, by filename under `Resources/`.
    VoiceClip(String),
}

/// One audible layer's fully resolved contribution. Swift `AudioInput`,
/// minus the URL — resolving files is the host's job; the graph is not.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioInput {
    pub layer_id: String,
    pub source: AudioSource,
    /// Source-time slices to include. None means the whole asset; an empty
    /// list means the person excluded everything.
    pub included_ranges: Option<Vec<VideoTrimRange>>,
    /// Where the layer begins on the output timeline (may be negative; the
    /// executor clamps).
    pub start_time: f64,
    /// Output-time length cap (`layer.duration`).
    pub duration_cap: Option<f64>,
    /// Held-frame spans on this video layer's output timeline.
    pub extended_pauses: Vec<ExtendedPause>,
    /// Constant playback volume 0…1, used when `volume_points` is None.
    pub volume: f32,
    /// Volume automation in OUTPUT time, fraction domain; None = constant.
    pub volume_points: Option<Vec<VolumePoint>>,
    /// Zero-based source audio tracks to omit (multi-track video).
    pub disabled_audio_track_indices: Vec<i64>,
    /// Use only the first source audio track (sound layers, narration).
    pub single_track: bool,
    /// Ducks every other input while it plays; never ducked itself.
    pub is_focused: bool,
    /// Playback rate; the audio is time-stretched with pitch preserved.
    pub speed: f64,
}

/// Swift `audioInputs`: every enabled, renderable layer that makes sound,
/// with the focus spans the ducking runs on. `is_renderable` is the host's
/// "its media is still there" answer (Swift `renderableLayers`) — a layer
/// whose file is gone contributes nothing rather than an asset that fails
/// to load. Layers are walked in `sortIndex` order, as the apps do.
/// A layer's gain automation as absolute volume points — the ramps of
/// `gain_ramp_segments` placed on the timeline at the layer's start, with
/// a step's pre-point pulled 1 ms early so a step stays a step.
fn automation_points(layer: &ProjectLayer, base: f32) -> Option<Vec<VolumePoint>> {
    let segments = gain_ramp_segments(layer, base);
    let first = segments.first()?;
    let offset = layer.start_time.max(0.0);
    let frac = |v: f32| v.clamp(0.0, 1.0);
    let mut points = vec![VolumePoint {
        time: offset + first.start_time,
        volume: frac(first.start_value),
    }];
    for s in &segments {
        points.push(VolumePoint {
            time: offset + s.end_time,
            volume: frac(s.end_value),
        });
    }
    // A step (a keyframe with no ramp into it) arrives as two points at
    // one time. Consecutive points describe a ramp, so left as they are
    // the step smeared back to the previous breakpoint — a gain cut to
    // 25% at 6s faded from 4s. Pull the pre-step point one millisecond
    // early: the mix now holds until the keyframe, as `layer_gain` says.
    for i in 1..points.len() {
        if (points[i].time - points[i - 1].time).abs() < 0.000_1 {
            let floor = if i >= 2 { points[i - 2].time } else { f64::MIN };
            let early = points[i].time - 0.001;
            if early > floor {
                points[i - 1].time = early;
            }
        }
    }
    Some(points)
}

/// An audio layer's level as absolute volume points: its gain keyframes
/// times the envelope its `fadeIn` / `fadeOut` (or `transitionIn` /
/// `transitionOut`) draws on its edges — the same curve its picture would
/// fade by, and on a layer that is only sound, the one thing a fade can
/// mean (issue #44). Other kinds keep their gain alone: a clip's dissolve
/// is a picture's.
fn sound_points(layer: &ProjectLayer, base: f32) -> Option<Vec<VolumePoint>> {
    let keyed = automation_points(layer, base);
    if layer.kind != ProjectLayerKind::Audio {
        return keyed;
    }
    let mut edges = Vec::new();
    if let Some(t) = crate::transition::incoming(layer).filter(|t| t.duration > 0.0) {
        edges.push((layer.start_time, layer.start_time + t.duration));
    }
    if let (Some(span), Some(t)) = (
        layer.duration,
        crate::transition::outgoing(layer).filter(|t| t.duration > 0.0),
    ) {
        let end = layer.start_time + span;
        edges.push((end - t.duration, end));
    }
    if edges.is_empty() {
        return keyed;
    }
    let curve = keyed.unwrap_or_else(|| {
        vec![VolumePoint {
            time: layer.start_time.max(0.0),
            volume: base.clamp(0.0, 1.0),
        }]
    });
    // Breakpoints: the gain's own, and each edge sampled finely enough
    // that an eased fade is its curve rather than a straight line.
    const STEPS: usize = 24;
    let mut times: Vec<f64> = curve.iter().map(|p| p.time).collect();
    for (from, to) in edges {
        for i in 0..=STEPS {
            times.push(from + (to - from) * i as f64 / STEPS as f64);
        }
    }
    times.retain(|t| t.is_finite());
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    Some(
        times
            .into_iter()
            .map(|time| VolumePoint {
                time,
                volume: sample_automation(time, &curve)
                    * crate::transition::effect(layer, time)
                        .opacity
                        .clamp(0.0, 1.0) as f32,
            })
            .collect(),
    )
}

/// The sound of a composition placed as a clip by `parent`: every
/// sound-making layer inside, with its window moved onto the parent's
/// clock — offset by the parent's start, scaled by the parent's speed,
/// clipped to the part of the composition the parent plays (trims, cut)
/// — and a start that lands mid-clip expressed as a source offset in the
/// nested resource's included ranges. Nested compositions recurse to the
/// depth the model allows. v1 leaves a nested caption's narration and the
/// parent's loop and extended pauses out; a nested clip's own pauses are
/// not offset by a parent trim.
/// The consumer's transport (rung 47) on a layer's sound: the material is
/// heard only while the layer plays it, from where its clock has it. Each
/// playing span becomes one input — the layer's input shifted so the
/// material stands where the span opens, cut to the span's window — so a
/// pause is silence and a seek is a jump, and a layer with no transport
/// keyframes is exactly its own input.
pub(crate) fn transported(layer: &ProjectLayer, inputs: Vec<AudioInput>) -> Vec<AudioInput> {
    if !crate::transport::has_transport(layer) {
        return inputs;
    }
    let spans = crate::transport::playing_spans(layer);
    let mut out = Vec::new();
    for input in inputs {
        for span in &spans {
            // Material `material_start` at output `start + local_start`: the
            // input's own clock, which starts at the layer's start, slides by
            // the difference — then the window consumes what played before.
            let mut shifted = input.clone();
            shifted.start_time += span.local_start - span.material_start;
            let from = layer.start_time + span.local_start;
            // An open span runs to the layer's end, not past it.
            let to = span
                .local_end
                .or(layer.duration)
                .map(|e| layer.start_time + e);
            if let Some(cut) = windowed(&shifted, from, to) {
                out.push(cut);
            }
        }
    }
    out
}

/// The input cut to the output window `from..to`: what its clock played
/// before `from` is consumed from its ranges (so the material continues
/// from where the clock has it), what would play past `to` is capped. The
/// level automation is on the layer's own clock and stays where it is.
fn windowed(input: &AudioInput, from: f64, to: Option<f64>) -> Option<AudioInput> {
    let mut out = input.clone();
    let speed = if input.speed.is_finite() {
        input.speed.clamp(0.1, 10.0)
    } else {
        1.0
    };
    if from > out.start_time {
        let consumed_output = from - out.start_time;
        // Along the played material, at the source's rate.
        let consumed = consumed_output * speed;
        match out.included_ranges.as_mut() {
            Some(ranges) => consume_ranges(ranges, consumed),
            // The whole asset: from `consumed` on, however long it is.
            None => {
                out.included_ranges = Some(vec![VideoTrimRange {
                    start: consumed,
                    end: consumed + WHOLE_ASSET,
                }])
            }
        }
        for pause in out.extended_pauses.iter_mut() {
            pause.start_time -= consumed;
        }
        out.extended_pauses.retain(|p| p.start_time >= 0.0);
        out.start_time = from;
        if let Some(cap) = out.duration_cap.as_mut() {
            *cap -= consumed_output;
            if *cap <= 0.0 {
                return None;
            }
        }
    }
    if let Some(to) = to {
        let cap = to - out.start_time;
        if cap <= 0.0 {
            return None;
        }
        out.duration_cap = Some(out.duration_cap.map_or(cap, |d| d.min(cap)));
    }
    if out.included_ranges.as_ref().is_some_and(|r| r.is_empty()) {
        return None;
    }
    Some(out)
}

/// "The rest of the asset" as a range end: long past any recording, and
/// finite, so the placer's arithmetic stays sane.
const WHOLE_ASSET: f64 = 1.0e9;

/// Drop the first `consume` source seconds from the ranges, in order.
fn consume_ranges(ranges: &mut Vec<VideoTrimRange>, mut consume: f64) {
    let mut kept = Vec::with_capacity(ranges.len());
    for r in ranges.iter() {
        let len = (r.end - r.start).max(0.0);
        if consume >= len {
            consume -= len;
            continue;
        }
        kept.push(VideoTrimRange {
            start: r.start + consume,
            end: r.end,
        });
        consume = 0.0;
    }
    *ranges = kept;
}

fn nested_inputs(
    parent: &ProjectLayer,
    shown: &promo_model::ProjectResource,
    resources: &[promo_model::ProjectResource],
    is_renderable: &dyn Fn(&ProjectLayer) -> bool,
    depth: usize,
) -> (Vec<AudioInput>, Vec<FocusSpan>) {
    let mut inputs = Vec::new();
    let mut focus = Vec::new();
    let Some(composition) = shown.composition.as_ref() else {
        return (inputs, focus);
    };
    if depth > promo_model::nesting::MAX_DEPTH {
        return (inputs, focus);
    }
    let view = crate::mapping::resource_for_cut(shown, parent.media_cut_id.as_deref());
    let rate = crate::mapping::effective_speed(&view).abs();
    let rate = if rate > 0.0001 { rate } else { 1.0 };
    let trim0 = view.trim_start.unwrap_or(0.0).max(0.0);
    let length = view.duration.unwrap_or(0.0).max(0.0);
    let trim1 = view.trim_end.unwrap_or(length).min(length).max(trim0);
    let p_start = parent.start_time.max(0.0);
    let played = (trim1 - trim0) / rate;
    let p_end = p_start + parent.duration.unwrap_or(played).max(0.0).min(played);
    // Composition clock -> parent clock.
    let map = |t: f64| p_start + (t - trim0) / rate;

    let mut layers: Vec<&ProjectLayer> = composition.layers.iter().collect();
    layers.sort_by_key(|l| l.sort_index);
    for layer in layers {
        if !layer.is_enabled || !is_renderable(layer) {
            continue;
        }
        if !matches!(
            layer.kind,
            ProjectLayerKind::Video | ProjectLayerKind::Audio
        ) {
            continue;
        }
        if let Some(inner) = promo_model::nesting::composition_of(layer, resources) {
            // A composition inside the composition: its inputs on the inner
            // clock, then moved onto ours.
            let (nested, spans) = nested_inputs(layer, inner, resources, is_renderable, depth + 1);
            for mut input in nested {
                let end = map(input.start_time + input.duration_cap.unwrap_or(0.0));
                input.start_time = map(input.start_time);
                input.duration_cap = Some((end.min(p_end) - input.start_time).max(0.0));
                input.speed *= rate;
                if let Some(points) = input.volume_points.as_mut() {
                    for point in points.iter_mut() {
                        point.time = map(point.time);
                    }
                }
                if input.duration_cap.unwrap_or(0.0) > 0.0 && input.start_time < p_end {
                    inputs.push(input);
                }
            }
            for span in spans {
                let (a, b) = (map(span.start).max(p_start), map(span.end).min(p_end));
                if b > a {
                    focus.push(FocusSpan {
                        start: a,
                        end: b,
                        ..span
                    });
                }
            }
            continue;
        }
        let Some(stored) = sound_resource(layer, resources) else {
            continue;
        };
        let res = crate::mapping::resource_for_cut(stored, layer.media_cut_id.as_deref());
        let ranges = looped_ranges(
            layer,
            &res,
            crate::mapping::playback_video_trim_ranges(&res),
            layer.duration,
        );
        let own_rate = crate::mapping::effective_speed(&res);
        let own_rate = if own_rate.abs() > 0.0001 {
            own_rate.abs()
        } else {
            1.0
        };
        let played_length = ranges
            .as_ref()
            .map(|rs| rs.iter().map(|r| (r.end - r.start).max(0.0)).sum())
            .unwrap_or_else(|| res.duration.unwrap_or(0.0))
            / own_rate;
        // The nested layer's window on the composition clock, clipped to
        // what the parent plays of it.
        let n_start = layer.start_time.max(0.0);
        let n_end = n_start + layer.duration.unwrap_or(played_length).max(0.0);
        let (c_start, c_end) = (n_start.max(trim0), n_end.min(trim1));
        if c_end <= c_start {
            continue;
        }
        // Seconds of the nested layer the parent never plays, in the nested
        // resource's own source time.
        let skipped_source = (c_start - n_start) * own_rate;
        let included_ranges = match ranges {
            Some(rs) => Some(shift_ranges(rs, skipped_source)),
            None if skipped_source > 0.0 => res.duration.map(|d| {
                vec![VideoTrimRange {
                    start: skipped_source.min(d),
                    end: d,
                }]
            }),
            None => None,
        };
        let start_time = map(c_start);
        let duration_cap = ((map(c_end)).min(p_end) - start_time).max(0.0);
        if duration_cap <= 0.0 || start_time >= p_end {
            continue;
        }
        let is_video = stored.kind == ProjectResourceKind::Video;
        let volume_points = sound_points(layer, res.effective_volume()).map(|points| {
            points
                .into_iter()
                .map(|point| VolumePoint {
                    time: map(point.time),
                    volume: point.volume,
                })
                .collect()
        });
        inputs.push(AudioInput {
            layer_id: layer.id.clone(),
            source: AudioSource::Resource(stored.id.clone()),
            included_ranges,
            start_time,
            duration_cap: Some(duration_cap),
            extended_pauses: if is_video {
                crate::mapping::extended_video_pauses(&res)
            } else {
                Vec::new()
            },
            volume: res.effective_volume(),
            volume_points,
            disabled_audio_track_indices: if is_video {
                res.disabled_audio_track_indices.clone()
            } else {
                Vec::new()
            },
            single_track: !is_video,
            is_focused: layer.is_audio_focused(),
            speed: crate::mapping::effective_speed(&res) * rate,
        });
        if layer.is_audio_focused() {
            focus.push(FocusSpan::of(layer, start_time, start_time + duration_cap));
        }
    }
    (inputs, focus)
}

/// The resource whose sound a video or audio layer plays: a video layer's
/// video, an audio layer's audio — or an audio layer's VIDEO, whose sound
/// track it plays the way a video layer would (its cut, trims, held-frame
/// pauses, speed, volume and disabled tracks; every track not disabled),
/// without the picture. Until this an audio layer on a video resource was
/// silent on every path (issue #17).
pub fn sound_resource<'a>(
    layer: &ProjectLayer,
    resources: &'a [promo_model::ProjectResource],
) -> Option<&'a promo_model::ProjectResource> {
    let rid = layer.resource_id.as_deref()?;
    resources.iter().find(|r| {
        r.id == rid
            && matches!(
                (layer.kind, r.kind),
                (ProjectLayerKind::Video, ProjectResourceKind::Video)
                    | (ProjectLayerKind::Audio, ProjectResourceKind::Audio)
                    | (ProjectLayerKind::Audio, ProjectResourceKind::Video)
            )
    })
}

/// The ranges a layer plays, repeated for every pass when it LOOPS —
/// `beyondEnd: "loop"` on the layer, or (naming no policy) `looped` on the
/// resource — so its sound starts over the way its picture does
/// (`mapping::source_time_for_layer`). Laid end to end by the placer, the
/// passes are one input to every executor: the CLI's mixer and the apps'
/// AVFoundation graph alike. Until this a looping layer's sound played its
/// material once and then nothing (issue #13).
///
/// `horizon` is how many timeline seconds of material the layer can reach
/// (its duration, plus any seek). A layer that does not loop, names no
/// duration, or whose material is empty or of unknown length keeps its
/// ranges as they were.
fn looped_ranges(
    layer: &ProjectLayer,
    res: &promo_model::ProjectResource,
    ranges: Option<Vec<VideoTrimRange>>,
    horizon: Option<f64>,
) -> Option<Vec<VideoTrimRange>> {
    let loops = match layer.beyond_end {
        Some(policy) => policy == promo_model::BeyondEnd::Loop,
        None => res.is_looped(),
    };
    let Some(horizon) = horizon.filter(|h| loops && h.is_finite() && *h > 0.0) else {
        return ranges;
    };
    let pass = match ranges.as_ref() {
        Some(rs) => rs.clone(),
        None => match res.duration.filter(|d| *d > 0.0) {
            Some(d) => vec![VideoTrimRange { start: 0.0, end: d }],
            None => return ranges,
        },
    };
    let content: f64 = pass.iter().map(|r| (r.end - r.start).max(0.0)).sum();
    let rate = crate::mapping::effective_speed(res).abs();
    let rate = if rate > 0.0001 { rate } else { 1.0 };
    if content <= 0.000_1 {
        return ranges;
    }
    // Passes to cover the horizon, in source seconds; bounded so a
    // pathological loop (a frame-long take under an hour) stays finite.
    let passes = ((horizon * rate) / content).ceil().clamp(1.0, 100_000.0) as usize;
    if passes <= 1 {
        return ranges;
    }
    Some(
        std::iter::repeat_n(pass, passes)
            .flatten()
            .filter(|r| r.end > r.start)
            .collect(),
    )
}

/// How far a layer's material clock can run, in timeline seconds: its
/// duration, plus the furthest a seek puts it.
fn material_horizon(layer: &ProjectLayer) -> Option<f64> {
    let duration = layer.duration?;
    let seek = layer
        .keyframes
        .iter()
        .filter_map(|k| k.source_time)
        .fold(0.0f64, f64::max);
    Some(duration.max(0.0) + seek)
}

/// Drops `seconds` of source from the front of `ranges`.
fn shift_ranges(ranges: Vec<VideoTrimRange>, seconds: f64) -> Vec<VideoTrimRange> {
    let mut left = seconds.max(0.0);
    let mut out = Vec::new();
    for range in ranges {
        let len = (range.end - range.start).max(0.0);
        if left >= len {
            left -= len;
            continue;
        }
        out.push(VideoTrimRange {
            start: range.start + left,
            end: range.end,
        });
        left = 0.0;
    }
    out
}

/// [`audio_graph`] with the focus spans as bare `(start, end)` pairs — the
/// form the apps' graph door reads; their duck depth and ramp are in
/// [`audio_graph`]'s spans.
pub fn audio_inputs(
    project: &ProjectMetadata,
    is_renderable: &dyn Fn(&ProjectLayer) -> bool,
) -> (Vec<AudioInput>, Vec<(f64, f64)>) {
    let (inputs, spans) = audio_graph(project, is_renderable);
    (inputs, spans.iter().map(|s| (s.start, s.end)).collect())
}

/// Every enabled, renderable layer that makes sound, and the spans its
/// focused layers duck the rest through — each with that layer's own
/// `duckDb` and `duckRamp`.
pub fn audio_graph(
    project: &ProjectMetadata,
    is_renderable: &dyn Fn(&ProjectLayer) -> bool,
) -> (Vec<AudioInput>, Vec<FocusSpan>) {
    let mut inputs = Vec::new();
    let mut focus = Vec::new();

    // Per-layer volume automation (output time, fraction domain): keyframe
    // values are absolute; the resource's own volume fills the gaps.
    let automation = |layer: &ProjectLayer, base: f32| sound_points(layer, base);

    let mut layers: Vec<&ProjectLayer> = project.layers.as_deref().unwrap_or(&[]).iter().collect();
    layers.sort_by_key(|l| l.sort_index);
    let resources = project.resources.as_deref().unwrap_or(&[]);

    for layer in layers {
        if !layer.is_enabled || !is_renderable(layer) {
            continue;
        }
        // What the layer plays when it names no duration: its trimmed
        // ranges (or the whole clip) at the rate it runs.
        let mut played_length = 0.0;
        match layer.kind {
            ProjectLayerKind::Video | ProjectLayerKind::Audio => {
                // A composition placed as a clip: its layers make sound on
                // the parent's clock — offset by the parent's start, scaled
                // by its speed, clipped to its window.
                if let Some(shown) = promo_model::nesting::composition_of(layer, resources) {
                    let (nested, spans) = nested_inputs(layer, shown, resources, is_renderable, 1);
                    inputs.extend(transported(layer, nested));
                    focus.extend(spans);
                    continue;
                }
                let Some(stored) = sound_resource(layer, resources) else {
                    continue;
                };
                // The layer's cut decides which part plays and at what speed.
                let res = crate::mapping::resource_for_cut(stored, layer.media_cut_id.as_deref());
                let ranges = looped_ranges(
                    layer,
                    &res,
                    crate::mapping::playback_video_trim_ranges(&res),
                    material_horizon(layer),
                );
                let rate = crate::mapping::effective_speed(&res);
                let rate = if rate.abs() > 0.0001 { rate.abs() } else { 1.0 };
                played_length = ranges
                    .as_ref()
                    .map(|rs| rs.iter().map(|r| (r.end - r.start).max(0.0)).sum())
                    .unwrap_or_else(|| res.duration.unwrap_or(0.0))
                    / rate;
                let is_video = stored.kind == ProjectResourceKind::Video;
                inputs.extend(transported(
                    layer,
                    vec![AudioInput {
                        layer_id: layer.id.clone(),
                        source: AudioSource::Resource(stored.id.clone()),
                        included_ranges: ranges,
                        start_time: layer.start_time,
                        duration_cap: layer.duration,
                        extended_pauses: if is_video {
                            crate::mapping::extended_video_pauses(&res)
                        } else {
                            Vec::new()
                        },
                        volume: res.effective_volume(),
                        volume_points: automation(layer, res.effective_volume()),
                        disabled_audio_track_indices: if is_video {
                            res.disabled_audio_track_indices.clone()
                        } else {
                            Vec::new()
                        },
                        single_track: !is_video,
                        is_focused: layer.is_audio_focused(),
                        speed: crate::mapping::effective_speed(&res),
                    }],
                ));
            }
            ProjectLayerKind::Caption => {
                let caption_resource = layer.resource_id.as_deref().and_then(|rid| {
                    resources
                        .iter()
                        .find(|r| r.id == rid && r.kind == ProjectResourceKind::Caption)
                });
                let Some(clip) = caption_resource
                    .and_then(|r| r.caption_voice_clip.as_ref())
                    .or(layer.caption_voice_clip.as_ref())
                else {
                    continue;
                };
                let base = caption_resource
                    .map(|r| r.effective_volume())
                    .unwrap_or(1.0);
                inputs.push(AudioInput {
                    layer_id: layer.id.clone(),
                    source: AudioSource::VoiceClip(clip.filename.clone()),
                    included_ranges: None,
                    start_time: layer.start_time,
                    duration_cap: None,
                    extended_pauses: Vec::new(),
                    volume: base,
                    volume_points: automation(layer, base),
                    disabled_audio_track_indices: Vec::new(),
                    single_track: true,
                    is_focused: layer.is_audio_focused(),
                    speed: 1.0,
                });
            }
            _ => continue,
        }

        if layer.is_audio_focused() {
            let start = layer.start_time.max(0.0);
            // A layer with no duration plays its whole clip, so it ducks for
            // as long as it speaks — reading the absent duration as zero
            // made such a layer audible while ducking nothing.
            let end = start + layer.duration.unwrap_or(played_length).max(0.0);
            if end > start {
                focus.push(FocusSpan::of(layer, start, end));
            }
        }
    }
    (inputs, focus)
}
