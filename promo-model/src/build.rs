//! Drawing builds: a drawing whose shapes arrive and leave in steps, each
//! with a transition, timed by named anchors (core-private
//! docs/DRAWING-BUILDS.md).
//!
//! The drawing declares its anchors with default times; a layer showing
//! it may set any of them on its own clock. The drawing itself names
//! nothing outside itself. Everything here is pure arithmetic on the
//! document: the times each step lands, the build's length, and for any
//! local time what each shape is doing.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::project::{DrawingDocument, LayerTransition};

/// How long the finished picture holds after the last step, when the
/// drawing does not say.
pub const DEFAULT_HOLD: f64 = 1.0;

/// A named moment of a build. `at` is seconds from the drawing's start;
/// `after` is seconds after the anchor before it in the list. With
/// neither, it is the anchor before it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DrawingAnchor {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One step: shapes that arrive and shapes that leave, at an anchor, with
/// one transition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DrawingStep {
    /// The anchor it lands on. Absent: where the step before it lands
    /// (the drawing's start for the first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Seconds off its anchor, either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<f64>,
    /// Shape ids that arrive.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub show: Vec<String>,
    /// Shape ids that leave.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hide: Vec<String>,
    /// How they arrive and leave. Absent: a cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<LayerTransition>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A build's times, for one set of anchor values.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildTimes {
    /// Each anchor's time, in the drawing's list order.
    pub anchors: Vec<(String, f64)>,
    /// Each step's time, in step order.
    pub steps: Vec<f64>,
    /// From the start to the end of the last step's transition, plus the
    /// hold.
    pub length: f64,
}

/// What a shape is doing at a moment.
#[derive(Debug, Clone, PartialEq)]
pub enum Presence {
    /// Not there.
    Absent,
    /// There, settled.
    Full,
    /// Arriving with step `step`'s transition, `progress` 0 → 1.
    Arriving { step: usize, progress: f64 },
    /// Leaving with step `step`'s transition, `progress` 1 → 0 (how much
    /// of it is still there, the way a layer's transitionOut counts).
    Leaving { step: usize, progress: f64 },
}

impl DrawingDocument {
    /// Whether the drawing is a build (has steps) rather than a picture.
    pub fn is_build(&self) -> bool {
        self.steps.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The times of this build with `set` overriding anchors by name (a
    /// layer's values, layer-local seconds). An anchor a layer sets stays
    /// where it is put; one whose default is `after` counts from the
    /// anchor before it, wherever that landed.
    pub fn build_times(&self, set: &dyn Fn(&str) -> Option<f64>) -> BuildTimes {
        let mut anchors = Vec::new();
        let mut previous = 0.0;
        for anchor in self.anchors.iter().flatten() {
            let time = set(&anchor.name)
                .or(anchor.at)
                .unwrap_or(previous + anchor.after.unwrap_or(0.0));
            anchors.push((anchor.name.clone(), time));
            previous = time;
        }
        let by_name: HashMap<&str, f64> = anchors.iter().map(|(n, t)| (n.as_str(), *t)).collect();
        let mut steps = Vec::new();
        let mut end: f64 = 0.0;
        let mut landed = 0.0;
        for step in self.steps.iter().flatten() {
            let base = step
                .at
                .as_deref()
                .and_then(|name| by_name.get(name).copied())
                .unwrap_or(landed);
            landed = base;
            let time = (base + step.offset.unwrap_or(0.0)).max(0.0);
            steps.push(time);
            let span = step
                .transition
                .as_ref()
                .map_or(0.0, |t| t.duration.max(0.0));
            end = end.max(time + span);
        }
        BuildTimes {
            anchors,
            steps,
            length: (end + self.hold.unwrap_or(DEFAULT_HOLD).max(0.0)).max(1e-3),
        }
    }

    /// Each shape's arrivals and departures in time order (ties in step
    /// order), by shape index: `(step, shows, time)`.
    fn events(&self, times: &BuildTimes) -> Vec<Vec<(usize, bool, f64)>> {
        let index: HashMap<&str, usize> = self
            .shapes
            .iter()
            .enumerate()
            .map(|(i, s)| (s.id.as_str(), i))
            .collect();
        let mut events = vec![Vec::new(); self.shapes.len()];
        for (k, step) in self.steps.iter().flatten().enumerate() {
            let at = times.steps.get(k).copied().unwrap_or(0.0);
            for (ids, shows) in [(&step.show, true), (&step.hide, false)] {
                for id in ids {
                    if let Some(&i) = index.get(id.as_str()) {
                        events[i].push((k, shows, at));
                    }
                }
            }
        }
        for list in &mut events {
            list.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
        }
        events
    }

    /// What every shape is doing at `time` (local seconds), by shape index.
    /// A shape no step names is there throughout; one whose first step
    /// shows it is absent until then; one whose first step hides it is
    /// there until then.
    pub fn presence_at(&self, times: &BuildTimes, time: f64) -> Vec<Presence> {
        let steps = self.steps.as_deref().unwrap_or(&[]);
        self.events(times)
            .into_iter()
            .map(|events| {
                let Some(first) = events.first() else {
                    return Presence::Full;
                };
                let Some(&(step, shows, at)) = events.iter().rev().find(|e| e.2 <= time) else {
                    return if first.1 {
                        Presence::Absent
                    } else {
                        Presence::Full
                    };
                };
                let span = steps
                    .get(step)
                    .and_then(|s| s.transition.as_ref())
                    .map_or(0.0, |t| t.duration.max(0.0));
                let done = if span > 0.0 {
                    ((time - at) / span).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                match (shows, done >= 1.0) {
                    (true, true) => Presence::Full,
                    (true, false) => Presence::Arriving {
                        step,
                        progress: done,
                    },
                    (false, true) => Presence::Absent,
                    (false, false) => Presence::Leaving {
                        step,
                        progress: 1.0 - done,
                    },
                }
            })
            .collect()
    }

    /// What is wrong with this build, worded for validate: steps naming a
    /// shape or an anchor the drawing lacks, a shape shown while already
    /// there or hidden while absent, an anchor named twice.
    pub fn build_problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !self.is_build() {
            return problems;
        }
        let mut names = Vec::new();
        for anchor in self.anchors.iter().flatten() {
            if names.contains(&anchor.name.as_str()) {
                problems.push(format!("anchor \"{}\" is named twice", anchor.name));
            }
            names.push(anchor.name.as_str());
        }
        let ids: Vec<&str> = self.shapes.iter().map(|s| s.id.as_str()).collect();
        for (k, step) in self.steps.iter().flatten().enumerate() {
            if let Some(name) = step.at.as_deref().filter(|n| !names.contains(n)) {
                problems.push(format!(
                    "step {} lands on anchor \"{name}\", which the drawing does not declare \
                     (it lands where the step before it does)",
                    k + 1
                ));
            }
            for id in step.show.iter().chain(&step.hide) {
                if !ids.contains(&id.as_str()) {
                    problems.push(format!(
                        "step {} names shape \"{id}\", which the drawing lacks",
                        k + 1
                    ));
                }
            }
        }
        let times = self.build_times(&|_| None);
        for (i, events) in self.events(&times).into_iter().enumerate() {
            let mut there = events.first().is_none_or(|e| !e.1);
            for (step, shows, _) in events {
                if shows == there {
                    problems.push(format!(
                        "step {} {} shape \"{}\", which is {} then",
                        step + 1,
                        if shows { "shows" } else { "hides" },
                        self.shapes[i].id,
                        if shows {
                            "already showing"
                        } else {
                            "not showing"
                        }
                    ));
                }
                there = shows;
            }
        }
        problems
    }
}

/// A layer's anchor values as layer-local seconds: the numbers in its
/// `anchors` map. A value that is not a number (a word or a beat, which a
/// later version resolves) is left to the drawing's default.
pub fn anchor_seconds(set: Option<&BTreeMap<String, Value>>, name: &str) -> Option<f64> {
    set?.get(name)?.as_f64()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Point;
    use crate::project::{DrawingShape, DrawingShapeKind, TransitionKind};

    fn shape(id: &str) -> DrawingShape {
        DrawingShape {
            id: id.into(),
            kind: DrawingShapeKind::Rect,
            points: vec![Point(0.0, 0.0), Point(10.0, 10.0)],
            stroke_color_hex: "FFFFFF".into(),
            stroke_width: 1.0,
            stroke_opacity: None,
            fill_color_hex: None,
            fill_opacity: None,
            arrow_start: false,
            arrow_end: false,
            even_odd_fill: None,
            corner_radius: None,
            group_id: None,
        }
    }

    fn doc() -> DrawingDocument {
        serde_json::from_value(serde_json::json!({
            "shapes": [],
            "anchors": [{"name": "a", "at": 0}, {"name": "b", "after": 0.8},
                        {"name": "c", "after": 1.5}],
            "steps": [
                {"at": "a", "show": ["axis", "grid"], "transition": {"kind": "wipe", "duration": 0.5}},
                {"at": "b", "show": ["curve"], "transition": {"kind": "draw", "duration": 1.2}},
                {"at": "c", "offset": 0.2, "hide": ["grid"], "show": ["label"],
                 "transition": {"kind": "fade", "duration": 0.3}}
            ],
            "hold": 1.0
        }))
        .map(|mut d: DrawingDocument| {
            d.shapes = ["base", "axis", "grid", "curve", "label"]
                .into_iter()
                .map(shape)
                .collect();
            d
        })
        .unwrap()
    }

    #[test]
    fn anchors_steps_and_length_by_default() {
        let d = doc();
        let t = d.build_times(&|_| None);
        assert_eq!(t.steps, vec![0.0, 0.8, 2.5]);
        // Ends at 2.5 + 0.3, plus the 1 s hold.
        assert!((t.length - 3.8).abs() < 1e-9, "{}", t.length);
        assert_eq!(
            d.steps.as_ref().unwrap()[1]
                .transition
                .as_ref()
                .unwrap()
                .kind,
            TransitionKind::Draw
        );
    }

    #[test]
    fn a_set_anchor_moves_its_steps_and_the_after_anchors_follow() {
        let d = doc();
        // b moved to 2: c (after 1.5) follows to 3.5, its step to 3.7.
        let t = d.build_times(&|n| (n == "b").then_some(2.0));
        assert_eq!(t.steps, vec![0.0, 2.0, 3.7]);
        assert!((t.length - 5.0).abs() < 1e-9);
        // c set too: it stays where it is put.
        let t = d.build_times(&|n| match n {
            "b" => Some(2.0),
            "c" => Some(2.2),
            _ => None,
        });
        assert_eq!(t.steps, vec![0.0, 2.0, 2.4000000000000004]);
    }

    #[test]
    fn presence_follows_the_steps() {
        let d = doc();
        let t = d.build_times(&|_| None);
        let at = |time: f64| d.presence_at(&t, time);
        // base: never named, always there. axis: arriving from 0.
        assert_eq!(at(0.25)[0], Presence::Full);
        assert_eq!(
            at(0.25)[1],
            Presence::Arriving {
                step: 0,
                progress: 0.5
            }
        );
        assert_eq!(at(0.6)[1], Presence::Full);
        assert_eq!(at(0.6)[3], Presence::Absent, "the curve waits for b");
        match &at(1.4)[3] {
            Presence::Arriving { step: 1, progress } => assert!((progress - 0.5).abs() < 1e-9),
            other => panic!("{other:?}"),
        }
        // grid leaves at 2.5 over 0.3; label arrives.
        match &at(2.6)[2] {
            Presence::Leaving { step: 2, progress } => assert!((progress - 2.0 / 3.0).abs() < 1e-9),
            other => panic!("{other:?}"),
        }
        assert_eq!(at(3.0)[2], Presence::Absent);
        assert_eq!(at(3.0)[4], Presence::Full);
        assert!(d.build_problems().is_empty(), "{:?}", d.build_problems());
    }

    #[test]
    fn problems_are_named() {
        let mut d = doc();
        let steps = d.steps.as_mut().unwrap();
        steps[1].at = Some("nowhere".into());
        steps[2].show.push("ghost".into());
        steps[2].hide.push("curve".into());
        steps[2].hide.push("base".into());
        steps[0].show.push("axis".into());
        let problems = d.build_problems();
        let has = |s: &str| problems.iter().any(|p| p.contains(s));
        assert!(has("anchor \"nowhere\""), "{problems:?}");
        assert!(has("shape \"ghost\""), "{problems:?}");
        assert!(
            !has("hides shape \"base\""),
            "base was there from the start: {problems:?}"
        );
        assert!(
            has("shows shape \"axis\", which is already showing"),
            "{problems:?}"
        );
    }
}
