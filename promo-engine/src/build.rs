//! A drawing build at one instant: the drawing's shapes as they stand at a
//! layer-local time (core-private docs/DRAWING-BUILDS.md).
//!
//! A settled shape is exactly what [`vector_shapes`] makes, and a build at
//! rest is exactly the still drawing — the same list, the same raster. A
//! shape mid-step wears that step's transition in drawing space: a fade
//! scales its alpha, a scale or a slide moves its points, a wipe clips it
//! to the part revealed, and `draw` cuts its outline to the length drawn so
//! far, the fill coming in over the last third. The step's own shapes are
//! the box a wipe crosses and a scale grows from; a slide comes in from the
//! drawing's edge. While anything is partly there, an invisible rect over
//! the whole drawing keeps its bounds — and so its place on the canvas —
//! where the still drawing has them.

use promo_gpu::vector::{content_bounds, VectorShape, VectorShapeKind};
use promo_model::build::Presence;
use promo_model::project::{LayerTransition, TransitionKind};
use promo_model::DrawingDocument;

use crate::vector::vector_shapes;

type P = (f64, f64);

/// The drawing's shapes at `local` seconds, with `set` giving the layer's
/// anchor values by name.
pub fn shapes_at(
    doc: &DrawingDocument,
    settings: &promo_model::CompositionSettings,
    set: &dyn Fn(&str) -> Option<f64>,
    local: f64,
) -> Vec<VectorShape> {
    let base = vector_shapes(doc, settings);
    if !doc.is_build() || base.is_empty() {
        return base;
    }
    let times = doc.build_times(set);
    let presence = doc.presence_at(&times, local);
    if presence.iter().all(|p| *p == Presence::Full) {
        return base;
    }
    let whole = content_bounds(&base);
    let steps = doc.steps.as_deref().unwrap_or(&[]);
    let group = |step: usize, shows: bool| -> [f64; 4] {
        let ids = steps
            .get(step)
            .map(|s| if shows { &s.show } else { &s.hide });
        let members: Vec<VectorShape> = doc
            .shapes
            .iter()
            .zip(&base)
            .filter(|(s, _)| ids.is_some_and(|ids| ids.contains(&s.id)))
            .map(|(_, v)| v.clone())
            .collect();
        // A stroke reaches half its width past its points.
        let pad = members.iter().map(|m| m.stroke_width).fold(0.0, f64::max) / 2.0;
        let (x, y, w, h) = if members.is_empty() {
            whole
        } else {
            content_bounds(&members)
        };
        [x - pad, y - pad, w + 2.0 * pad, h + 2.0 * pad]
    };
    let mut out = Vec::new();
    for (shape, state) in base.iter().zip(&presence) {
        let (step, progress, shows) = match *state {
            Presence::Absent => continue,
            Presence::Full => {
                out.push(shape.clone());
                continue;
            }
            Presence::Arriving { step, progress } => (step, progress, true),
            Presence::Leaving { step, progress } => (step, progress, false),
        };
        match steps.get(step).and_then(|s| s.transition.as_ref()) {
            Some(transition) => out.extend(transformed(
                shape,
                transition,
                progress,
                group(step, shows),
                whole,
            )),
            None if progress >= 1.0 => out.push(shape.clone()),
            None => {}
        }
    }
    out.push(bounds_keeper(whole));
    out
}

/// An invisible rect over `bounds`: no stroke, no fill, so it draws
/// nothing, but its points hold the drawing's bounds.
fn bounds_keeper((x, y, w, h): (f64, f64, f64, f64)) -> VectorShape {
    VectorShape {
        kind: VectorShapeKind::Rect,
        points: vec![(x, y), (x + w, y + h)],
        stroke_rgba: [0.0; 4],
        stroke_width: 0.0,
        fill_rgba: None,
        arrow_start: false,
        arrow_end: false,
        even_odd_fill: false,
        corner_radius: 0.0,
    }
}

/// One shape partway through a step's transition.
fn transformed(
    shape: &VectorShape,
    transition: &LayerTransition,
    progress: f64,
    group: [f64; 4],
    whole: (f64, f64, f64, f64),
) -> Vec<VectorShape> {
    if transition.kind == TransitionKind::Draw {
        let eased = transition
            .easing
            .unwrap_or(promo_model::Easing::Linear)
            .apply(progress)
            .clamp(0.0, 1.0);
        return drawn(shape, eased);
    }
    let effect = promo_timeline::transition::arriving(transition, progress);
    let mut shapes = vec![shape.clone()];
    let centre = (group[0] + group[2] / 2.0, group[1] + group[3] / 2.0);

    // Turned, scaled or slid: in drawing space, about the step's own box.
    if effect.rotate.abs() > 1e-9 {
        shapes = shapes.iter().map(as_pen).collect();
    }
    let travel = (
        slide(effect.travel[0], group[0], group[2], whole.0, whole.2),
        slide(effect.travel[1], group[1], group[3], whole.1, whole.3),
    );
    if effect.scale != 1.0 || effect.rotate.abs() > 1e-9 || travel != (0.0, 0.0) {
        let (sin, cos) = effect.rotate.to_radians().sin_cos();
        let s = effect.scale;
        let place = |(x, y): P| {
            let (dx, dy) = ((x - centre.0) * s, (y - centre.1) * s);
            (
                centre.0 + dx * cos - dy * sin + travel.0,
                centre.1 + dx * sin + dy * cos + travel.1,
            )
        };
        for v in &mut shapes {
            v.points = v.points.iter().map(|&p| place(p)).collect();
            v.stroke_width *= s;
            v.corner_radius *= s;
        }
    }

    // Wiped: the part of the step's box revealed so far.
    if effect.reveal != [0.0, 0.0, 1.0, 1.0] {
        let r = effect.reveal;
        let clip = [
            group[0] + r[0] * group[2],
            group[1] + r[1] * group[3],
            r[2] * group[2],
            r[3] * group[3],
        ];
        shapes = shapes.iter().flat_map(|v| clipped(v, clip)).collect();
    }

    // Faded and flashed: alpha, and white mixed in.
    let alpha = effect.opacity.clamp(0.0, 1.0) as f32;
    let white = effect.flash.clamp(0.0, 1.0) as f32;
    for v in &mut shapes {
        tint(&mut v.stroke_rgba, alpha, white);
        if let Some(fill) = v.fill_rgba.as_mut() {
            tint(fill, alpha, white);
        }
    }
    shapes
}

fn tint(rgba: &mut [f32; 4], alpha: f32, white: f32) {
    for c in rgba.iter_mut().take(3) {
        *c += (1.0 - *c) * white;
    }
    rgba[3] *= alpha;
}

/// How far a slide of `travel` (a fraction, the layer's convention) moves
/// a box at `start`/`size` along one axis: a whole slide brings it in from
/// just outside the drawing's edge on that side.
fn slide(travel: f64, start: f64, size: f64, edge: f64, span: f64) -> f64 {
    if travel < 0.0 {
        travel * ((start + size) - edge)
    } else if travel > 0.0 {
        travel * ((edge + span) - start)
    } else {
        0.0
    }
}

/// A shape's outline as points, and whether it closes on itself.
fn outline(shape: &VectorShape) -> (Vec<P>, bool) {
    match shape.kind {
        VectorShapeKind::Pen | VectorShapeKind::Line => (shape.points.clone(), false),
        VectorShapeKind::Rect | VectorShapeKind::Oval if shape.points.len() >= 2 => {
            let (a, b) = (shape.points[0], shape.points[1]);
            let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
            let (w, h) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
            let mut points = Vec::new();
            if shape.kind == VectorShapeKind::Oval {
                let (cx, cy, rx, ry) = (x0 + w / 2.0, y0 + h / 2.0, w / 2.0, h / 2.0);
                // From the top, clockwise, the way a pen would go round.
                for i in 0..=96 {
                    let t = -std::f64::consts::FRAC_PI_2 + i as f64 * std::f64::consts::TAU / 96.0;
                    points.push((cx + rx * t.cos(), cy + ry * t.sin()));
                }
            } else {
                let r = shape.corner_radius.clamp(0.0, w.min(h) / 2.0);
                // Corner centres, clockwise from the top left.
                let corners = [
                    (x0 + r, y0 + r, std::f64::consts::PI),
                    (x0 + w - r, y0 + r, -std::f64::consts::FRAC_PI_2),
                    (x0 + w - r, y0 + h - r, 0.0),
                    (x0 + r, y0 + h - r, std::f64::consts::FRAC_PI_2),
                ];
                for (cx, cy, from) in corners {
                    let segments = if r > 0.0 { 12 } else { 1 };
                    for i in 0..segments {
                        let t = from + i as f64 / segments as f64 * std::f64::consts::FRAC_PI_2;
                        points.push((cx + r * t.cos(), cy + r * t.sin()));
                    }
                    if r > 0.0 {
                        let t = from + std::f64::consts::FRAC_PI_2;
                        points.push((cx + r * t.cos(), cy + r * t.sin()));
                    }
                }
                points.push(points[0]);
            }
            (points, true)
        }
        _ => (shape.points.clone(), false),
    }
}

/// The shape as a pen along its outline, painted the same.
fn as_pen(shape: &VectorShape) -> VectorShape {
    if shape.kind == VectorShapeKind::Pen {
        return shape.clone();
    }
    VectorShape {
        kind: VectorShapeKind::Pen,
        points: outline(shape).0,
        arrow_start: false,
        arrow_end: false,
        corner_radius: 0.0,
        ..shape.clone()
    }
}

/// Drawn as if by pen, `progress` of the way: the outline cut to that
/// length, and any fill coming in over the last third. A shape with no
/// stroke has nothing to draw and fades instead.
fn drawn(shape: &VectorShape, progress: f64) -> Vec<VectorShape> {
    if progress <= 0.0 {
        return Vec::new();
    }
    if shape.stroke_width <= 0.0 || shape.stroke_rgba[3] <= 0.0 {
        let mut faded = shape.clone();
        if let Some(fill) = faded.fill_rgba.as_mut() {
            fill[3] *= progress as f32;
        }
        return vec![faded];
    }
    let mut out = Vec::new();
    if let Some(fill) = shape.fill_rgba {
        let amount = ((progress - 2.0 / 3.0) * 3.0).clamp(0.0, 1.0) as f32;
        if amount > 0.0 {
            out.push(VectorShape {
                stroke_width: 0.0,
                fill_rgba: Some([fill[0], fill[1], fill[2], fill[3] * amount]),
                arrow_start: false,
                arrow_end: false,
                ..shape.clone()
            });
        }
    }
    let (points, _) = outline(shape);
    let cut = cut_to(&points, progress);
    if cut.len() >= 2 {
        out.push(VectorShape {
            // A line keeps its kind, so its arrowhead rides the tip.
            kind: if shape.kind == VectorShapeKind::Line {
                VectorShapeKind::Line
            } else {
                VectorShapeKind::Pen
            },
            points: if shape.kind == VectorShapeKind::Line {
                vec![cut[0], *cut.last().unwrap_or(&cut[0])]
            } else {
                cut
            },
            fill_rgba: None,
            arrow_start: shape.kind == VectorShapeKind::Line && shape.arrow_start,
            arrow_end: shape.kind == VectorShapeKind::Line && shape.arrow_end,
            corner_radius: 0.0,
            ..shape.clone()
        });
    }
    out
}

/// The first `fraction` of a polyline, by length.
fn cut_to(points: &[P], fraction: f64) -> Vec<P> {
    let length: f64 = points.windows(2).map(|w| dist(w[0], w[1])).sum();
    let Some(&first) = points.first() else {
        return Vec::new();
    };
    let mut left = length * fraction.clamp(0.0, 1.0);
    let mut out = vec![first];
    for w in points.windows(2) {
        let d = dist(w[0], w[1]);
        if d >= left {
            let t = if d > 0.0 { left / d } else { 0.0 };
            out.push(lerp(w[0], w[1], t));
            return out;
        }
        left -= d;
        out.push(w[1]);
    }
    out
}

/// The part of a shape inside `clip` (`[x, y, w, h]`): its fill clipped as
/// a polygon, its stroke as the runs of its outline inside.
fn clipped(shape: &VectorShape, clip: [f64; 4]) -> Vec<VectorShape> {
    if clip[2] <= 0.0 || clip[3] <= 0.0 {
        return Vec::new();
    }
    let (points, closed) = outline(shape);
    let mut out = Vec::new();
    if shape.fill_rgba.is_some() {
        let polygon = clip_polygon(&points, clip);
        if polygon.len() >= 3 {
            out.push(VectorShape {
                kind: VectorShapeKind::Pen,
                points: polygon,
                stroke_width: 0.0,
                arrow_start: false,
                arrow_end: false,
                corner_radius: 0.0,
                ..shape.clone()
            });
        }
    }
    if shape.stroke_width > 0.0 {
        let mut path = points.clone();
        if closed && path.first() != path.last() {
            path.push(path[0]);
        }
        let inside = |p: P| {
            p.0 >= clip[0] && p.0 <= clip[0] + clip[2] && p.1 >= clip[1] && p.1 <= clip[1] + clip[3]
        };
        for run in clip_polyline(&path, clip) {
            let line = shape.kind == VectorShapeKind::Line;
            out.push(VectorShape {
                kind: if line {
                    VectorShapeKind::Line
                } else {
                    VectorShapeKind::Pen
                },
                arrow_start: line && shape.arrow_start && inside(shape.points[0]),
                arrow_end: line
                    && shape.arrow_end
                    && shape.points.last().is_some_and(|&p| inside(p)),
                points: run,
                fill_rgba: None,
                corner_radius: 0.0,
                ..shape.clone()
            });
        }
    }
    out
}

/// Sutherland–Hodgman against the four sides of `clip`.
fn clip_polygon(points: &[P], clip: [f64; 4]) -> Vec<P> {
    let (x0, y0, x1, y1) = (clip[0], clip[1], clip[0] + clip[2], clip[1] + clip[3]);
    type Side = (Box<dyn Fn(P) -> bool>, Box<dyn Fn(P, P) -> P>);
    let sides: [Side; 4] = [
        (
            Box::new(move |p: P| p.0 >= x0),
            Box::new(move |a, b| at_x(a, b, x0)),
        ),
        (
            Box::new(move |p: P| p.0 <= x1),
            Box::new(move |a, b| at_x(a, b, x1)),
        ),
        (
            Box::new(move |p: P| p.1 >= y0),
            Box::new(move |a, b| at_y(a, b, y0)),
        ),
        (
            Box::new(move |p: P| p.1 <= y1),
            Box::new(move |a, b| at_y(a, b, y1)),
        ),
    ];
    let mut poly = points.to_vec();
    for (inside, cross) in &sides {
        if poly.is_empty() {
            break;
        }
        let input = std::mem::take(&mut poly);
        let mut previous = *input.last().unwrap_or(&input[0]);
        for &current in &input {
            match (inside(current), inside(previous)) {
                (true, true) => poly.push(current),
                (true, false) => {
                    poly.push(cross(previous, current));
                    poly.push(current);
                }
                (false, true) => poly.push(cross(previous, current)),
                (false, false) => {}
            }
            previous = current;
        }
    }
    poly
}

/// The runs of a polyline inside `clip` (Liang–Barsky per segment, joined
/// where they meet).
fn clip_polyline(points: &[P], clip: [f64; 4]) -> Vec<Vec<P>> {
    let (x0, y0, x1, y1) = (clip[0], clip[1], clip[0] + clip[2], clip[1] + clip[3]);
    let mut runs: Vec<Vec<P>> = Vec::new();
    let mut open = false;
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
        let mut visible = true;
        for (p, q) in [
            (-dx, a.0 - x0),
            (dx, x1 - a.0),
            (-dy, a.1 - y0),
            (dy, y1 - a.1),
        ] {
            if p.abs() < 1e-12 {
                if q < 0.0 {
                    visible = false;
                    break;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        if !visible || t0 > t1 {
            open = false;
            continue;
        }
        let (s, e) = (lerp(a, b, t0), lerp(a, b, t1));
        match runs.last_mut() {
            Some(run) if open && t0 <= 1e-12 => run.push(e),
            _ => runs.push(vec![s, e]),
        }
        open = t1 >= 1.0 - 1e-12;
    }
    runs
}

fn at_x(a: P, b: P, x: f64) -> P {
    let t = if (b.0 - a.0).abs() > 1e-12 {
        (x - a.0) / (b.0 - a.0)
    } else {
        0.0
    };
    (x, a.1 + (b.1 - a.1) * t)
}

fn at_y(a: P, b: P, y: f64) -> P {
    let t = if (b.1 - a.1).abs() > 1e-12 {
        (y - a.1) / (b.1 - a.1)
    } else {
        0.0
    };
    (a.0 + (b.0 - a.0) * t, y)
}

fn lerp(a: P, b: P, t: f64) -> P {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn dist(a: P, b: P) -> f64 {
    ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> DrawingDocument {
        serde_json::from_value(serde_json::json!({
            "shapes": [
                {"id": "frame", "kind": "rect", "points": [[0, 0], [200, 100]],
                 "strokeColorHex": "FFFFFF", "strokeWidth": 2, "arrowStart": false, "arrowEnd": false},
                {"id": "box", "kind": "rect", "points": [[20, 20], [80, 80]],
                 "strokeColorHex": "FF0000", "strokeWidth": 4, "fillColorHex": "00FF00",
                 "arrowStart": false, "arrowEnd": false},
                {"id": "arrow", "kind": "line", "points": [[100, 50], [180, 50]],
                 "strokeColorHex": "0000FF", "strokeWidth": 3, "arrowStart": false, "arrowEnd": true}
            ],
            "anchors": [{"name": "one", "at": 1}, {"name": "two", "after": 1}],
            "steps": [
                {"at": "one", "show": ["box"], "transition": {"kind": "wipe", "duration": 1}},
                {"at": "two", "show": ["arrow"], "transition": {"kind": "draw", "duration": 1}}
            ]
        }))
        .unwrap()
    }

    fn settings() -> promo_model::CompositionSettings {
        serde_json::from_value(serde_json::json!({
            "canvasWidth": 320, "canvasHeight": 180, "backgroundColorHex": "000000"
        }))
        .unwrap()
    }

    #[test]
    fn at_rest_it_is_the_still_drawing() {
        let d = doc();
        let still = vector_shapes(&d, &settings());
        let rest = shapes_at(&d, &settings(), &|_| None, 10.0);
        assert_eq!(
            format!("{still:?}"),
            format!("{rest:?}"),
            "the same list, the same raster"
        );
    }

    #[test]
    fn before_a_step_its_shapes_wait_and_the_bounds_stay() {
        let d = doc();
        let early = shapes_at(&d, &settings(), &|_| None, 0.5);
        // The frame, and the keeper: nothing of the box or the arrow.
        assert_eq!(early.len(), 2, "{early:?}");
        assert_eq!(
            content_bounds(&early),
            content_bounds(&vector_shapes(&d, &settings()))
        );
    }

    #[test]
    fn a_wipe_reveals_its_own_box_left_to_right() {
        let d = doc();
        let half = shapes_at(&d, &settings(), &|_| None, 1.5);
        // The box's fill, clipped at half its padded box (18..82 → 50).
        let fill = half
            .iter()
            .find(|s| s.fill_rgba.is_some())
            .expect("the box's fill");
        let max_x = fill.points.iter().map(|p| p.0).fold(f64::MIN, f64::max);
        assert!((max_x - 50.0).abs() < 1e-9, "{max_x}");
        assert!(
            half.iter().all(|s| s.kind != VectorShapeKind::Line),
            "no arrow yet"
        );
    }

    #[test]
    fn draw_runs_the_arrow_out_to_its_tip() {
        let d = doc();
        let start = shapes_at(&d, &settings(), &|_| None, 2.0);
        assert!(
            start.iter().all(|s| s.kind != VectorShapeKind::Line),
            "at progress 0.0, draw must not emit a zero-length dot"
        );
        let half = shapes_at(&d, &settings(), &|_| None, 2.5);
        let arrow = half
            .iter()
            .find(|s| s.kind == VectorShapeKind::Line)
            .expect("the arrow");
        assert_eq!(arrow.points, vec![(100.0, 50.0), (140.0, 50.0)]);
        assert!(arrow.arrow_end, "the head rides the tip");
    }

    #[test]
    fn a_layer_anchor_moves_the_step() {
        let d = doc();
        // "one" at 3: at 1.5 the box has not started.
        let moved = shapes_at(&d, &settings(), &|n| (n == "one").then_some(3.0), 1.5);
        assert!(moved.iter().all(|s| s.fill_rgba.is_none()), "{moved:?}");
    }

    #[test]
    fn a_cut_polyline_and_a_clipped_polygon() {
        let square = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let poly = clip_polygon(&square, [5.0, -1.0, 10.0, 20.0]);
        assert!(poly.iter().all(|p| p.0 >= 5.0 - 1e-9));
        assert_eq!(poly.len(), 4);
        let line = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)];
        assert_eq!(
            cut_to(&line, 0.75),
            vec![(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)]
        );
        let runs = clip_polyline(&[(0.0, 5.0), (20.0, 5.0)], [5.0, 0.0, 10.0, 10.0]);
        assert_eq!(runs, vec![vec![(5.0, 5.0), (15.0, 5.0)]]);
    }
}
