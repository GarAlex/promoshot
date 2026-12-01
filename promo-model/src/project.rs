//! The project model as persisted in `metadata.json`, mirroring the Swift
//! Codable implementations field-for-field — including their tolerant-decode
//! fallbacks and legacy migrations — so decode → encode round-trips are
//! value-identical with the Swift app.
//!
//! Wire conventions (Swift `JSONEncoder`/`JSONDecoder` defaults):
//! - Dates are `f64` seconds since 2001-01-01 (Apple reference date).
//! - UUIDs are uppercase hyphenated strings (kept as opaque `String`s here).
//! - Optionals encoded with `encodeIfPresent` are omitted when nil — modeled
//!   as `Option<T>` with `skip_serializing_if = "Option::is_none"`.
//! - Swift `Float` fields (volume/gain/opacity) are `f32`; `CGFloat` is `f64`.

use crate::geometry::{Point, Rect};
use serde::{Deserialize, Deserializer, Serialize};

fn is_none<T>(v: &Option<T>) -> bool {
    v.is_none()
}

/// A `false` bool is the absent one: it never serializes, so a project that
/// says nothing about waiting looks exactly as it did before waiting existed.
fn is_false(v: &bool) -> bool {
    !*v
}

/// An enum value this build does not know — kept, so a file a newer build
/// wrote round-trips instead of being rewritten with the fallback (review
/// 2026-09-27, P2-44). Interned, so the enums stay `Copy`: the table only
/// grows by the distinct unknown strings a process ever reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnknownValue(u32);

impl UnknownValue {
    fn table() -> &'static std::sync::Mutex<Vec<&'static str>> {
        static TABLE: std::sync::OnceLock<std::sync::Mutex<Vec<&'static str>>> =
            std::sync::OnceLock::new();
        TABLE.get_or_init(Default::default)
    }

    /// The value for `raw`, the same one every time it is read.
    pub fn intern(raw: &str) -> Self {
        let mut table = Self::table().lock().unwrap_or_else(|p| p.into_inner());
        if let Some(index) = table.iter().position(|s| *s == raw) {
            return UnknownValue(index as u32);
        }
        table.push(Box::leak(raw.to_string().into_boxed_str()));
        UnknownValue(table.len() as u32 - 1)
    }

    /// The string as the file wrote it.
    pub fn as_str(self) -> &'static str {
        let table = Self::table().lock().unwrap_or_else(|p| p.into_inner());
        table.get(self.0 as usize).copied().unwrap_or("")
    }
}

/// What every tolerant enum answers, so code can carry an unknown value
/// without knowing which enum it is (see `unread`).
pub trait Tolerant: Copy + PartialEq {
    /// A value this build does not know.
    fn is_unknown(&self) -> bool;
    /// What the build does with it: the fallback for an unknown value.
    fn as_known(self) -> Self;
}

/// Tolerant string enums: an unknown raw value decodes to `Unknown`, which
/// BEHAVES as the given fallback everywhere a decision is made (`known()`)
/// and is written back exactly as it came (mirrors the Swift `init(from:)`
/// overrides that keep old app versions able to open newer projects — and,
/// since review 2026-09-27 P2-44, without losing what they cannot read).
macro_rules! tolerant_enum {
    ($name:ident, $fallback:ident, [$(($variant:ident, $raw:literal)),+ $(,)?]) => {
        tolerant_enum!($name, $fallback, [$(($variant, $raw)),+], legacy: []);
    };
    // `legacy:` lists retired wire strings that still decode to a live
    // variant. They never serialize, so they stay out of the enum itself.
    ($name:ident, $fallback:ident, [$(($variant:ident, $raw:literal)),+ $(,)?],
     legacy: [$(($legacy_variant:ident, $legacy_raw:literal)),* $(,)?]) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant,)+
            /// A value a newer build wrote: acts as the fallback, written
            /// back as it came.
            Unknown(UnknownValue),
        }

        impl $name {
            /// The wire string — for an unknown value, the one the file had.
            pub fn as_str(&self) -> &'static str {
                match self {
                    $($name::$variant => $raw,)+
                    $name::Unknown(raw) => raw.as_str(),
                }
            }

            /// What this build does with the value: an unknown one acts as
            /// the fallback.
            pub fn known(self) -> Self {
                match self {
                    $name::Unknown(_) => $name::$fallback,
                    other => other,
                }
            }
        }

        impl $name {
            /// This enum as the wire knows it: every value, the fallback an
            /// unknown one acts as, the retired spellings that still read
            /// — what a host generating its own copy is held to.
            pub fn wire() -> crate::wire::WireEnum {
                crate::wire::WireEnum {
                    name: stringify!($name),
                    values: vec![$($raw),+],
                    fallback: Some($name::$fallback.as_str()),
                    legacy: vec![$(($legacy_raw, $name::$legacy_variant.as_str())),*],
                }
            }
        }

        impl Tolerant for $name {
            fn is_unknown(&self) -> bool {
                matches!(self, $name::Unknown(_))
            }
            fn as_known(self) -> Self {
                self.known()
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(d)?;
                Ok(match raw.as_str() {
                    $($raw => $name::$variant,)+
                    $($legacy_raw => $name::$legacy_variant,)*
                    _ => $name::Unknown(UnknownValue::intern(&raw)),
                })
            }
        }

        impl schemars::JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                schemars::json_schema!({ "type": "string", "enum": [$($raw),+] })
            }
        }
    };
}

/// Strict string enums (Swift uses the synthesized RawRepresentable decode,
/// which throws on unknown values — decoding must fail the same way).
macro_rules! strict_enum {
    ($name:ident, [$(($variant:ident, $raw:literal)),+ $(,)?]) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
        pub enum $name {
            $(#[serde(rename = $raw)] $variant,)+
        }

        impl $name {
            /// The wire string, from the same literal serde uses.
            pub fn as_str(&self) -> &'static str {
                match self {
                    $($name::$variant => $raw,)+
                }
            }

            /// This enum as the wire knows it: strict, so no fallback — an
            /// unknown value refuses the file.
            pub fn wire() -> crate::wire::WireEnum {
                crate::wire::WireEnum {
                    name: stringify!($name),
                    values: vec![$($raw),+],
                    fallback: None,
                    legacy: Vec::new(),
                }
            }
        }
    };
}

strict_enum!(
    ProjectLayerKind,
    [
        (Background, "background"),
        (Video, "video"),
        (Image, "image"),
        (Caption, "caption"),
        (Drawing, "drawing"),
        (Audio, "audio"),
        // A 3D model (rung 29), drawn as a quad by the engine's model pass.
        // Strict, as every kind before it: an older reader refuses the
        // file rather than failing mid-decode.
        (Model, "model"),
        // A stage as ONE layer (rung 33): its `members` are drawn through
        // its camera into one depth buffer, and the parent sees a single
        // layer — placement, opacity, transitions, sort order. Strict, so
        // an older reader refuses the file.
        (Stage, "stage"),
    ]
);
strict_enum!(
    ProjectResourceKind,
    [
        (Video, "video"),
        (Image, "image"),
        (Caption, "caption"),
        (Drawing, "drawing"),
        (Audio, "audio"),
        // A motion path. Never drawn — it is the route a layer takes, not
        // content, which is why it is its own kind rather than a drawing
        // that happens to be used as one. Adding a kind is why any project
        // containing one carries a minReaderVersion: this enum decodes
        // strictly, so an older binary must refuse the file rather than
        // throw halfway through.
        // (Background — a colour/gradient/image plate — rides the same
        // rule at rung 16; see the entry after Path below.)
        (Path, "path"),
        (Background, "background"),
        // A named-colour set (rung 17). The DEFINITION only: the project's
        // settings.palette stays what every resolver reads — the app
        // materializes the selected palette resource into it on open/save.
        (Palette, "palette"),
        // A nested composition (rung 19): a document inside the document,
        // shown by a video-kind layer — see `Composition`. The same strict
        // rule as every kind before it.
        (Composition, "composition"),
        // A colour look-up table (rung 23): a `.cube` file a layer's
        // adjustments name by id. Strict, as every kind before it.
        (Lut, "lut"),
        // A glTF 2.0 binary (`.glb`) model (rung 29), with its material
        // slots bound to colours or resources — see `materials`.
        (Model, "model"),
        // A particle system (rung 36): a recipe, not a file — see
        // `ParticleRecipe`; a DRAWING layer plays it. Strict, as every
        // kind before it.
        (Particles, "particles"),
        // An SVG file kept as it is in `Resources/` (rung 51), with its
        // `svg` block in the bag (`crate::vector`). An IMAGE layer plays it
        // like a picture, drawn by the core at the size it shows. Strict,
        // as every kind before it: an older reader would decode the file
        // as a raster picture and fail.
        (Vector, "vector"),
    ]
);

/// A particle system (rung 36): many small things over time from one
/// rule, played by a DRAWING layer like any vector content. Every
/// particle is a closed-form function of its birth time and the seed —
/// gravity, wind, analytic drag, noise-driven turbulence — so any frame
/// stands alone: scrubbing, caching and parity across hosts cost nothing.
/// Lengths are in CANVAS HEIGHTS (resolution independent); the emitter's
/// `anchor` and `extent` are unit canvas fractions, [0, 0] the top left.
/// Every field is optional; the defaults are a gentle upward burst.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParticleRecipe {
    #[serde(default, skip_serializing_if = "is_none")]
    pub anchor: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub extent: Option<[f64; 2]>,
    /// Particles per second. Default 40.
    #[serde(default, skip_serializing_if = "is_none")]
    pub rate: Option<f64>,
    /// Extra particles all born at the layer's start. Default 0.
    #[serde(default, skip_serializing_if = "is_none")]
    pub burst: Option<u32>,
    /// Seconds a particle lives, [min, max]. Default [1, 2].
    #[serde(default, skip_serializing_if = "is_none")]
    pub life: Option<[f64; 2]>,
    /// Launch speed in canvas heights per second, [min, max]. Default [0.3, 0.6].
    #[serde(default, skip_serializing_if = "is_none")]
    pub speed: Option<[f64; 2]>,
    /// Launch direction in degrees: 0 right, 90 up. Default 90.
    #[serde(default, skip_serializing_if = "is_none")]
    pub direction: Option<f64>,
    /// Half-angle of the launch cone, degrees. Default 30.
    #[serde(default, skip_serializing_if = "is_none")]
    pub spread: Option<f64>,
    /// Canvas heights per second², positive downward. Default 0.8.
    #[serde(default, skip_serializing_if = "is_none")]
    pub gravity: Option<f64>,
    /// Canvas heights per second², positive rightward. Default 0.
    #[serde(default, skip_serializing_if = "is_none")]
    pub wind: Option<f64>,
    /// Drag per second; 0 none. Default 0.4.
    #[serde(default, skip_serializing_if = "is_none")]
    pub drag: Option<f64>,
    /// Turbulence amplitude in canvas heights. Default 0.
    #[serde(default, skip_serializing_if = "is_none")]
    pub turbulence: Option<f64>,
    /// Size in canvas heights, [min, max]. Default [0.008, 0.016].
    #[serde(default, skip_serializing_if = "is_none")]
    pub size: Option<[f64; 2]>,
    /// `hold`, `shrink` or `grow`. Default `shrink`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub size_over_life: Option<String>,
    /// `hold` or `fade`. Default `fade`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub opacity_over_life: Option<String>,
    /// Colours each particle picks from; palette names work. Default `["@accent"]`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub colors: Option<Vec<String>>,
    /// `dot`, `square` or `streak`. Default `dot`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub shape: Option<String>,
    /// Spin in degrees per second, [min, max]; squares turn by it. Default [-180, 180].
    #[serde(default, skip_serializing_if = "is_none")]
    pub spin: Option<[f64; 2]>,
    /// Emission stops this many seconds after the layer's start; absent,
    /// it runs the layer's whole life.
    #[serde(default, skip_serializing_if = "is_none")]
    pub emit_for: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub seed: Option<u64>,
    /// A ready-made system to start from ([`ParticleRecipe::PRESETS`]):
    /// confetti, sparks, snow, stars, dust, spray, embers, bubbles. Every
    /// field written beside it wins over the preset's.
    #[serde(default, skip_serializing_if = "is_none")]
    pub preset: Option<String>,
    /// Particles in a STAGE (rung 39): the recipe is a morph between two
    /// bodies, and the flat emitter fields do not apply.
    #[serde(default, skip_serializing_if = "is_none")]
    pub morph: Option<ParticleMorph>,
}

/// Particles in a STAGE (rung 39): a cloud of `count` points sampled on
/// one body's surface that flies apart and gathers on another's, driven
/// by the member's `progress` keyframe — 0 the first body, 1 the second
/// — so a cube bursts into points and the points settle into a word.
/// `spread` is how far out they fly and `size` how big a point is, both
/// in the bodies' radii; `turbulence` a wobble on the way; `stagger` 0…1 how
/// far their paces spread — leaders and laggards, none waiting on a
/// surface or sitting on one early. Colours and seed are the recipe's
/// own. Played by a drawing member of the stage the bodies are in.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParticleMorph {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub spread: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub size: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub turbulence: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub stagger: Option<f64>,
}

impl ParticleMorph {
    /// The most points a morph draws; more is clamped.
    pub const MAX_COUNT: u32 = 8000;
    pub fn count(&self) -> u32 {
        self.count.unwrap_or(2000).clamp(1, Self::MAX_COUNT)
    }
    pub fn spread(&self) -> f64 {
        self.spread.unwrap_or(1.2).max(0.0)
    }
    pub fn size(&self) -> f64 {
        self.size.unwrap_or(0.02).max(0.0005)
    }
    pub fn turbulence(&self) -> f64 {
        self.turbulence.unwrap_or(0.15).max(0.0)
    }
    pub fn stagger(&self) -> f64 {
        self.stagger.unwrap_or(0.35).clamp(0.0, 0.95)
    }
}

impl ParticleRecipe {
    pub const SHAPES: [&'static str; 3] = ["dot", "square", "streak"];
    pub const SIZE_CURVES: [&'static str; 3] = ["hold", "shrink", "grow"];
    pub const OPACITY_CURVES: [&'static str; 2] = ["hold", "fade"];
    pub const PRESETS: [&'static str; 8] = [
        "confetti", "sparks", "snow", "stars", "dust", "spray", "embers", "bubbles",
    ];

    /// The recipe `preset` names, when it names one this build knows.
    pub fn preset(&self) -> Option<&'static ParticleRecipe> {
        particle_preset(self.preset.as_deref()?)
    }
    pub fn anchor(&self) -> [f64; 2] {
        self.anchor
            .or_else(|| self.preset()?.anchor)
            .unwrap_or([0.5, 0.5])
    }
    pub fn extent(&self) -> [f64; 2] {
        self.extent
            .or_else(|| self.preset()?.extent)
            .unwrap_or([0.0, 0.0])
    }
    pub fn rate(&self) -> f64 {
        self.rate.or_else(|| self.preset()?.rate).unwrap_or(40.0)
    }
    pub fn burst(&self) -> u32 {
        self.burst.or_else(|| self.preset()?.burst).unwrap_or(0)
    }
    pub fn life(&self) -> [f64; 2] {
        self.life
            .or_else(|| self.preset()?.life)
            .unwrap_or([1.0, 2.0])
    }
    pub fn speed(&self) -> [f64; 2] {
        self.speed
            .or_else(|| self.preset()?.speed)
            .unwrap_or([0.3, 0.6])
    }
    pub fn direction(&self) -> f64 {
        self.direction
            .or_else(|| self.preset()?.direction)
            .unwrap_or(90.0)
    }
    pub fn spread(&self) -> f64 {
        self.spread
            .or_else(|| self.preset()?.spread)
            .unwrap_or(30.0)
    }
    pub fn gravity(&self) -> f64 {
        self.gravity
            .or_else(|| self.preset()?.gravity)
            .unwrap_or(0.8)
    }
    pub fn wind(&self) -> f64 {
        self.wind.or_else(|| self.preset()?.wind).unwrap_or(0.0)
    }
    pub fn drag(&self) -> f64 {
        self.drag.or_else(|| self.preset()?.drag).unwrap_or(0.4)
    }
    pub fn turbulence(&self) -> f64 {
        self.turbulence
            .or_else(|| self.preset()?.turbulence)
            .unwrap_or(0.0)
    }
    pub fn size(&self) -> [f64; 2] {
        self.size
            .or_else(|| self.preset()?.size)
            .unwrap_or([0.008, 0.016])
    }
    pub fn size_over_life(&self) -> &str {
        self.size_over_life
            .as_deref()
            .or_else(|| self.preset()?.size_over_life.as_deref())
            .unwrap_or("shrink")
    }
    pub fn opacity_over_life(&self) -> &str {
        self.opacity_over_life
            .as_deref()
            .or_else(|| self.preset()?.opacity_over_life.as_deref())
            .unwrap_or("fade")
    }
    pub fn colors(&self) -> Vec<String> {
        let colors = self
            .colors
            .as_ref()
            .filter(|c| !c.is_empty())
            .or_else(|| self.preset()?.colors.as_ref());
        match colors {
            Some(c) if !c.is_empty() => c.clone(),
            _ => vec!["@accent".to_string()],
        }
    }
    pub fn shape(&self) -> &str {
        self.shape
            .as_deref()
            .or_else(|| self.preset()?.shape.as_deref())
            .unwrap_or("dot")
    }
    pub fn spin(&self) -> [f64; 2] {
        self.spin
            .or_else(|| self.preset()?.spin)
            .unwrap_or([-180.0, 180.0])
    }
    pub fn emit_for(&self) -> Option<f64> {
        self.emit_for.or_else(|| self.preset()?.emit_for)
    }
    pub fn seed(&self) -> u64 {
        self.seed.or_else(|| self.preset()?.seed).unwrap_or(7)
    }
}

/// The ready-made systems, as recipes. confetti, sparks and snow are the
/// apps' own "+ Particles" presets; stars, dust, spray, embers and bubbles
/// the ones an illustrated story reaches for (issue #43).
pub fn particle_preset(name: &str) -> Option<&'static ParticleRecipe> {
    static PRESETS: std::sync::OnceLock<Vec<(&'static str, ParticleRecipe)>> =
        std::sync::OnceLock::new();
    let all = PRESETS.get_or_init(|| {
        let colors = |c: &[&str]| Some(c.iter().map(|s| s.to_string()).collect());
        let text = |t: &str| Some(t.to_string());
        vec![
            (
                "confetti",
                ParticleRecipe {
                    anchor: Some([0.5, 0.1]),
                    extent: Some([0.6, 0.0]),
                    burst: Some(200),
                    rate: Some(0.0),
                    direction: Some(270.0),
                    spread: Some(40.0),
                    speed: Some([0.2, 0.5]),
                    gravity: Some(0.6),
                    drag: Some(0.6),
                    size: Some([0.01, 0.02]),
                    shape: text("square"),
                    colors: colors(&["@accent", "FFFFFF", "@edge"]),
                    life: Some([2.0, 3.0]),
                    ..Default::default()
                },
            ),
            (
                "sparks",
                ParticleRecipe {
                    anchor: Some([0.5, 0.6]),
                    rate: Some(80.0),
                    life: Some([0.4, 0.9]),
                    speed: Some([0.5, 1.0]),
                    spread: Some(50.0),
                    gravity: Some(1.2),
                    drag: Some(1.0),
                    size: Some([0.004, 0.008]),
                    shape: text("streak"),
                    colors: colors(&["FFD27A", "FFFFFF"]),
                    ..Default::default()
                },
            ),
            (
                "snow",
                ParticleRecipe {
                    anchor: Some([0.5, -0.05]),
                    extent: Some([1.1, 0.0]),
                    rate: Some(30.0),
                    direction: Some(270.0),
                    spread: Some(20.0),
                    speed: Some([0.05, 0.12]),
                    gravity: Some(0.05),
                    drag: Some(0.0),
                    turbulence: Some(0.02),
                    size: Some([0.006, 0.012]),
                    shape: text("dot"),
                    colors: colors(&["FFFFFF"]),
                    life: Some([6.0, 9.0]),
                    size_over_life: text("hold"),
                    ..Default::default()
                },
            ),
            // Points that come and go where they are: a night sky.
            (
                "stars",
                ParticleRecipe {
                    anchor: Some([0.5, 0.5]),
                    extent: Some([1.0, 1.0]),
                    rate: Some(24.0),
                    burst: Some(60),
                    life: Some([1.5, 3.5]),
                    speed: Some([0.0, 0.01]),
                    spread: Some(180.0),
                    gravity: Some(0.0),
                    drag: Some(0.0),
                    size: Some([0.006, 0.016]),
                    size_over_life: text("hold"),
                    shape: text("dot"),
                    colors: colors(&["FFFFFF", "FFF4C2", "CFE3FF"]),
                    ..Default::default()
                },
            ),
            // Motes drifting in a sunbeam.
            (
                "dust",
                ParticleRecipe {
                    anchor: Some([0.5, 0.5]),
                    extent: Some([1.0, 1.0]),
                    rate: Some(30.0),
                    burst: Some(90),
                    life: Some([4.0, 7.0]),
                    speed: Some([0.005, 0.03]),
                    spread: Some(180.0),
                    gravity: Some(0.0),
                    wind: Some(0.01),
                    drag: Some(0.0),
                    turbulence: Some(0.015),
                    size: Some([0.004, 0.009]),
                    size_over_life: text("hold"),
                    shape: text("dot"),
                    colors: colors(&["FFF1D6", "F5E6C8"]),
                    ..Default::default()
                },
            ),
            // A jet of droplets thrown up and falling back.
            (
                "spray",
                ParticleRecipe {
                    anchor: Some([0.5, 0.85]),
                    rate: Some(160.0),
                    life: Some([0.8, 1.4]),
                    speed: Some([0.9, 1.3]),
                    direction: Some(90.0),
                    spread: Some(14.0),
                    gravity: Some(1.4),
                    drag: Some(0.3),
                    size: Some([0.005, 0.01]),
                    shape: text("dot"),
                    colors: colors(&["BFE6FF", "FFFFFF"]),
                    ..Default::default()
                },
            ),
            // Glowing bits rising off a fire, wavering as they go.
            (
                "embers",
                ParticleRecipe {
                    anchor: Some([0.5, 0.9]),
                    extent: Some([0.3, 0.0]),
                    rate: Some(40.0),
                    life: Some([1.5, 3.0]),
                    speed: Some([0.15, 0.35]),
                    direction: Some(90.0),
                    spread: Some(25.0),
                    gravity: Some(-0.1),
                    drag: Some(0.2),
                    turbulence: Some(0.03),
                    size: Some([0.006, 0.013]),
                    shape: text("dot"),
                    colors: colors(&["FFB347", "FF6A00", "FFD27A"]),
                    ..Default::default()
                },
            ),
            // Bubbles rising and wobbling, kept to the end.
            (
                "bubbles",
                ParticleRecipe {
                    anchor: Some([0.5, 1.02]),
                    extent: Some([0.8, 0.0]),
                    rate: Some(10.0),
                    life: Some([3.0, 5.0]),
                    speed: Some([0.05, 0.12]),
                    direction: Some(90.0),
                    spread: Some(10.0),
                    gravity: Some(-0.05),
                    drag: Some(0.1),
                    turbulence: Some(0.02),
                    size: Some([0.01, 0.025]),
                    size_over_life: text("hold"),
                    opacity_over_life: text("hold"),
                    shape: text("dot"),
                    colors: colors(&["D6F1FF"]),
                    ..Default::default()
                },
            ),
        ]
    });
    all.iter().find(|(n, _)| *n == name).map(|(_, r)| r)
}

/// What a glTF material SLOT is painted with (rung 29): a colour — a
/// palette name works, so `@accent` re-skins a body when the theme
/// changes — or a resource, whose picture (an image, a video's frames)
/// is drawn onto that surface. A screenshot on a "Screen" slot is the
/// reason models exist here.
///
/// On the wire a colour is a bare string and everything else an object
/// (`SurfaceBinding`): `{ "resourceID": … }` for a picture, and — rung
/// 32 — `{ "colorHex": …, "metallic": …, "roughness": … }` for a colour
/// with a FINISH, the file's own factors overridden per project, so one
/// body is chrome here and matte there without a second file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum MaterialBinding {
    Color(String),
    Surface(SurfaceBinding),
}

/// A path in the STAGE (rung 40): points in stage radii, its own origin
/// anywhere. A `motionPath` on a stage member's keyframe or on a camera
/// bends the move into that keyframe along it, fitted the way a 2D path
/// is — first point onto where the move starts, last onto where it
/// ends, a closed route at its own size — so one arc serves any move.
/// `curve` "smooth" (the default, a curve through the points) or
/// "linear"; `closed` joins the last point to the first.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    pub points: Vec<[f64; 3]>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub curve: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub closed: Option<bool>,
}

impl Route {
    pub const CURVES: [&'static str; 2] = ["smooth", "linear"];
    pub fn curve(&self) -> &str {
        self.curve.as_deref().unwrap_or("smooth")
    }
    pub fn closed(&self) -> bool {
        self.closed.unwrap_or(false)
    }
}

/// The object form of a `materials` binding. Every field is optional:
/// a picture (`resourceID`), a colour (`colorHex`, palette names work),
/// a finish (`metallic` 0 dielectric … 1 metal, `roughness` 0 mirror …
/// 1 matte; each 0…1, each absent keeps the file's value), and how the
/// picture is worn (rung 38): `mode` `screen` (the default) shows it
/// unlit and fitted, as a display would; `surface` makes it the slot's
/// colour under the light and the finish — a label, a print, a video
/// wrapped on a body — stretched over the slot's uv layout, tiled by
/// `repeat` and shifted by `offset` (uv units). Where the picture is
/// transparent the slot's own colour shows. Bare `metallic`/`roughness`
/// on a screen are ignored — that picture is drawn unlit — but a
/// `finish` WORD on a screen (rung 44) is the coat over the picture:
/// `glass` on a phone's screen is what makes it read as a phone.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SurfaceBinding {
    #[serde(default, rename = "resourceID", skip_serializing_if = "is_none")]
    pub resource_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub metallic: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub roughness: Option<f64>,
    /// What the surface IS, by name (rung 44): one of [`Finish::NAMES`].
    /// The engine expands it into the numbers a physics panel would ask
    /// for; `metallic` / `roughness` written beside it override the
    /// word's own two.
    #[serde(default, skip_serializing_if = "is_none")]
    pub finish: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub repeat: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub offset: Option<[f64; 2]>,
}

/// How a bound picture is worn by its slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SurfaceMode {
    /// Unlit and fitted inside the surface with its own proportions —
    /// a screenshot on a screen.
    #[default]
    Screen,
    /// The slot's colour under the light and the finish, stretched over
    /// the slot's uv layout — a label on a vase, a video on a wall.
    Surface,
}

impl SurfaceMode {
    pub const NAMES: [&'static str; 2] = ["screen", "surface"];
    pub fn parse(name: &str) -> Option<SurfaceMode> {
        match name {
            "screen" => Some(SurfaceMode::Screen),
            "surface" => Some(SurfaceMode::Surface),
            _ => None,
        }
    }
}

/// What a surface IS, by name (rung 44). Nobody placing a vase wants to
/// level a reflection, and most real surfaces are one of these; each
/// has settled numbers, which [`Finish::recipe`] holds in ONE place so
/// the app, the CLI and the MCP server render the same `glass`. The
/// colour, the picture and its tiling stay the author's: a label sits
/// under the lacquer, a screenshot under the glass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Finish {
    /// A polished metal: a mirror of the environment.
    Chrome,
    /// Metal with a grain: highlights smeared along it.
    Brushed,
    /// A satin metal, the finish of a phone's frame.
    Anodized,
    /// A glossy plastic.
    Gloss,
    /// A satin plastic.
    Satin,
    /// A matte plastic.
    Matte,
    /// Rubber: no sheen at all.
    Rubber,
    /// Glazed ceramic: a soft body under a hard shine.
    Ceramic,
    /// A clear coat over a deep colour — car paint, piano black.
    Lacquer,
    /// Paper or card: flat.
    Paper,
    /// Thin clear glass: what is behind it shows through, its own colour
    /// tints it, and the world reflects in it.
    Glass,
    /// Frosted glass: translucent, its reflections blurred.
    Frosted,
}

/// A finish word in numbers — the recipe the engine shades from. Every
/// value is 0…1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FinishRecipe {
    /// 0 dielectric … 1 metal.
    pub metallic: f32,
    /// 0 mirror … 1 matte.
    pub roughness: f32,
    /// A clear lacquer over the base: 0 none … 1 a full coat.
    pub clearcoat: f32,
    /// The coat's own roughness.
    pub clearcoat_roughness: f32,
    /// Highlights stretched along the surface's grain: 0 round … 1 brushed.
    pub anisotropy: f32,
    /// A dielectric's reflectance straight on (F0): 0.04 is plastic and
    /// glass, 0.02 rubber and paper.
    pub specular: f32,
    /// How much light passes through a thin body: 0 opaque … 1 clear.
    pub transmission: f32,
    /// How much the body bends what stands behind it on a stage: the
    /// index of refraction, 1 for none, 1.5 for glass.
    pub ior: f32,
}

impl Finish {
    /// Every word, in the order a menu shows them.
    pub const NAMES: [&'static str; 12] = [
        "chrome", "brushed", "anodized", "gloss", "satin", "matte", "rubber", "ceramic", "lacquer",
        "paper", "glass", "frosted",
    ];
    pub const ALL: [Finish; 12] = [
        Finish::Chrome,
        Finish::Brushed,
        Finish::Anodized,
        Finish::Gloss,
        Finish::Satin,
        Finish::Matte,
        Finish::Rubber,
        Finish::Ceramic,
        Finish::Lacquer,
        Finish::Paper,
        Finish::Glass,
        Finish::Frosted,
    ];
    pub fn parse(name: &str) -> Option<Finish> {
        Finish::ALL.iter().copied().find(|f| f.name() == name)
    }
    pub fn name(self) -> &'static str {
        match self {
            Finish::Chrome => "chrome",
            Finish::Brushed => "brushed",
            Finish::Anodized => "anodized",
            Finish::Gloss => "gloss",
            Finish::Satin => "satin",
            Finish::Matte => "matte",
            Finish::Rubber => "rubber",
            Finish::Ceramic => "ceramic",
            Finish::Lacquer => "lacquer",
            Finish::Paper => "paper",
            Finish::Glass => "glass",
            Finish::Frosted => "frosted",
        }
    }
    /// The numbers behind the word. Textbook values, not inventions:
    /// polished metal near a mirror, plastics at F0 0.04, rubber and
    /// paper a little under, a coat over lacquer and glaze, a grain on
    /// brushed metal, and glass mostly transmitted.
    pub fn recipe(self) -> FinishRecipe {
        let plain = FinishRecipe {
            metallic: 0.0,
            roughness: 0.5,
            clearcoat: 0.0,
            clearcoat_roughness: 0.05,
            anisotropy: 0.0,
            specular: 0.04,
            transmission: 0.0,
            ior: 1.0,
        };
        match self {
            Finish::Chrome => FinishRecipe {
                metallic: 1.0,
                roughness: 0.06,
                ..plain
            },
            Finish::Brushed => FinishRecipe {
                metallic: 1.0,
                roughness: 0.35,
                anisotropy: 0.8,
                ..plain
            },
            Finish::Anodized => FinishRecipe {
                metallic: 1.0,
                roughness: 0.5,
                ..plain
            },
            Finish::Gloss => FinishRecipe {
                roughness: 0.12,
                ..plain
            },
            Finish::Satin => FinishRecipe {
                roughness: 0.4,
                ..plain
            },
            Finish::Matte => FinishRecipe {
                roughness: 0.85,
                specular: 0.035,
                ..plain
            },
            Finish::Rubber => FinishRecipe {
                roughness: 0.95,
                specular: 0.02,
                ..plain
            },
            Finish::Ceramic => FinishRecipe {
                roughness: 0.25,
                clearcoat: 0.6,
                clearcoat_roughness: 0.08,
                ..plain
            },
            Finish::Lacquer => FinishRecipe {
                metallic: 0.3,
                roughness: 0.5,
                clearcoat: 1.0,
                clearcoat_roughness: 0.04,
                ..plain
            },
            Finish::Paper => FinishRecipe {
                roughness: 0.92,
                specular: 0.025,
                ..plain
            },
            Finish::Glass => FinishRecipe {
                roughness: 0.05,
                transmission: 0.92,
                ior: 1.5,
                ..plain
            },
            Finish::Frosted => FinishRecipe {
                roughness: 0.45,
                transmission: 0.75,
                ior: 1.5,
                ..plain
            },
        }
    }
}

/// What a stage's bodies stand on (rung 45), by name. The floor is a
/// plane under the lowest body that CATCHES: a shadow from the key
/// light, the darkening where a body touches, and — from `satin` up —
/// the stage mirrored in it. What shows through is whatever lies beneath
/// the stage layer, so the table is the project's own background. The
/// light moves; the floor does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Floor {
    /// Nothing under the bodies — every stage before the words.
    None,
    /// A shadow and a contact, no mirror.
    Matte,
    /// A faint, very blurred mirror.
    Satin,
    /// A clear enough mirror, softened — a polished table.
    Glossy,
    /// The stage mirrored whole.
    Mirror,
}

/// A floor word in numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloorRecipe {
    /// How dark the key light's shadow falls: 0 none … 1 black.
    pub shadow: f32,
    /// How much of the mirrored stage shows: 0 none … 1 whole.
    pub reflection: f32,
    /// How blurred the mirror is, in mip levels of the reflection.
    pub blur: f32,
}

impl Floor {
    pub const NAMES: [&'static str; 5] = ["none", "matte", "satin", "glossy", "mirror"];
    pub const ALL: [Floor; 5] = [
        Floor::None,
        Floor::Matte,
        Floor::Satin,
        Floor::Glossy,
        Floor::Mirror,
    ];
    pub fn parse(name: &str) -> Option<Floor> {
        Floor::ALL.iter().copied().find(|f| f.name() == name)
    }
    pub fn name(self) -> &'static str {
        match self {
            Floor::None => "none",
            Floor::Matte => "matte",
            Floor::Satin => "satin",
            Floor::Glossy => "glossy",
            Floor::Mirror => "mirror",
        }
    }
    pub fn recipe(self) -> FloorRecipe {
        match self {
            Floor::None => FloorRecipe {
                shadow: 0.0,
                reflection: 0.0,
                blur: 0.0,
            },
            Floor::Matte => FloorRecipe {
                shadow: 0.55,
                reflection: 0.0,
                blur: 0.0,
            },
            Floor::Satin => FloorRecipe {
                shadow: 0.5,
                reflection: 0.3,
                blur: 3.0,
            },
            Floor::Glossy => FloorRecipe {
                shadow: 0.45,
                reflection: 0.6,
                blur: 1.5,
            },
            Floor::Mirror => FloorRecipe {
                shadow: 0.35,
                reflection: 1.0,
                blur: 0.0,
            },
        }
    }
}

impl MaterialBinding {
    /// A picture on the slot: `{ "resourceID": id }`.
    pub fn resource(id: impl Into<String>) -> Self {
        MaterialBinding::Surface(SurfaceBinding {
            resource_id: Some(id.into()),
            ..Default::default()
        })
    }

    /// The resource whose picture the slot shows, if any.
    pub fn resource_id(&self) -> Option<&str> {
        match self {
            MaterialBinding::Color(_) => None,
            MaterialBinding::Surface(s) => s.resource_id.as_deref(),
        }
    }

    /// The colour the slot is painted, if any — the bare string form or
    /// the object's `colorHex`.
    pub fn color_hex(&self) -> Option<&str> {
        match self {
            MaterialBinding::Color(hex) => Some(hex),
            MaterialBinding::Surface(s) => s.color_hex.as_deref(),
        }
    }

    pub fn metallic(&self) -> Option<f64> {
        match self {
            MaterialBinding::Color(_) => None,
            MaterialBinding::Surface(s) => s.metallic,
        }
    }

    pub fn roughness(&self) -> Option<f64> {
        match self {
            MaterialBinding::Color(_) => None,
            MaterialBinding::Surface(s) => s.roughness,
        }
    }

    /// The finish word as written, if any — known or not.
    pub fn finish_name(&self) -> Option<&str> {
        match self {
            MaterialBinding::Color(_) => None,
            MaterialBinding::Surface(s) => s.finish.as_deref(),
        }
    }
    /// The finish word, when it is one; an unknown word is `None` and the
    /// slot shades from the file's numbers (`promo_validate` names it).
    pub fn finish(&self) -> Option<Finish> {
        self.finish_name().and_then(Finish::parse)
    }
    /// Carries a finish word (rung 44) — a key an older reader drops on
    /// save, sending the body back to the file's own numbers: a
    /// different picture, so the rung refuses.
    pub fn needs_rung_44(&self) -> bool {
        self.finish_name().is_some()
    }

    /// How the slot wears its picture; an unknown name is a screen.
    pub fn mode(&self) -> SurfaceMode {
        self.mode_name()
            .and_then(SurfaceMode::parse)
            .unwrap_or_default()
    }
    /// The `mode` as written, if any.
    pub fn mode_name(&self) -> Option<&str> {
        match self {
            MaterialBinding::Color(_) => None,
            MaterialBinding::Surface(s) => s.mode.as_deref(),
        }
    }
    /// How many times the worn picture tiles across u and v; once by
    /// default.
    pub fn repeat(&self) -> [f64; 2] {
        match self {
            MaterialBinding::Surface(s) => s.repeat.unwrap_or([1.0, 1.0]),
            MaterialBinding::Color(_) => [1.0, 1.0],
        }
    }
    /// The worn picture's shift in uv units.
    pub fn offset(&self) -> [f64; 2] {
        match self {
            MaterialBinding::Surface(s) => s.offset.unwrap_or([0.0, 0.0]),
            MaterialBinding::Color(_) => [0.0, 0.0],
        }
    }
    /// Says how the picture is worn (`mode`, `repeat`, `offset`) — fields
    /// a rung-37 reader drops, showing the picture as a screen instead:
    /// a different picture, so a project carrying them is 38.
    pub fn needs_rung_38(&self) -> bool {
        match self {
            MaterialBinding::Color(_) => false,
            MaterialBinding::Surface(s) => {
                s.mode.is_some() || s.repeat.is_some() || s.offset.is_some()
            }
        }
    }
    /// Written in the object form a rung-29 reader cannot decode — it
    /// knows only `resourceID` there — so a project carrying it is 32.
    pub fn needs_rung_32(&self) -> bool {
        match self {
            MaterialBinding::Color(_) => false,
            MaterialBinding::Surface(s) => {
                s.color_hex.is_some() || s.metallic.is_some() || s.roughness.is_some()
            }
        }
    }
}

/// What a GENERATED body is made of (rung 34): a recipe the engine builds
/// at load in place of a file in `Resources/`, so the body is data the
/// project owns — edited in place, copied, re-skinned by its bindings —
/// rather than bytes it imported. Extruded TEXT is the first kind: real
/// type standing in the 3D world, lit and finished like any body, with a
/// "Face" slot (front and back) and a "Side" slot (the walls). Written
/// externally tagged: `"recipe": { "text": { … } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BodyRecipe {
    Text(TextBody),
    /// A built-in device — the body `promo device` writes, built at load
    /// instead: `{ "device": { "kind": "phone" } }`, with `Body` and
    /// `Screen` slots.
    Device(DeviceBody),
    /// A body made of PARTS (rung 37) — the 3D counterpart of a drawing:
    /// boxes, spheres, cylinders, tori, a lathe of a profile, an extrude
    /// of a path, each under a slot and placed by position, rotation and
    /// scale, unioned by standing together. `{ "parts": [ … ] }`.
    Parts(Vec<BodyPart>),
}

/// One part of a parts body: a shape under a `slot` (default "Body"),
/// scaled, turned (degrees about X, Y, Z, in that order) and moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BodyPart {
    #[serde(default, skip_serializing_if = "is_none")]
    pub slot: Option<String>,
    pub shape: PartShape,
    #[serde(default, skip_serializing_if = "is_none")]
    pub position: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub rotation: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub scale: Option<f64>,
}

impl BodyPart {
    pub fn slot(&self) -> &str {
        self.slot
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Body")
    }
}

/// The shapes a part can be, externally tagged: `{ "box": { "size":
/// [w, h, d], "radius": r } }`, `{ "sphere": { "radius": r } }`,
/// `{ "cylinder": { "radius": r, "height": h } }`, `{ "torus": {
/// "radius": r, "tube": t } }`, `{ "lathe": { "profile": [[radius,
/// height], …] } }` (turned about Y), `{ "extrude": { "path": [[x, y],
/// …], "depth": d } }` (a closed polygon in XY pulled along Z, centred).
/// Units are the body's own; `segments` rounds the curved ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PartShape {
    Box(BoxShape),
    Sphere(SphereShape),
    Cylinder(CylinderShape),
    Torus(TorusShape),
    Lathe(LatheShape),
    Extrude(ExtrudeShape),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BoxShape {
    pub size: [f64; 3],
    #[serde(default, skip_serializing_if = "is_none")]
    pub radius: Option<f64>,
    /// Six slots instead of one (rung 39): `<slot>/front` (+Z), `/back`,
    /// `/left` (−X), `/right`, `/top` (+Y), `/bottom`, named in the part's
    /// own axes before it is turned — a cube that wears a different
    /// picture on every face.
    #[serde(default, skip_serializing_if = "is_none")]
    pub faces: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SphereShape {
    pub radius: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    pub segments: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CylinderShape {
    pub radius: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    pub segments: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TorusShape {
    pub radius: f64,
    pub tube: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    pub segments: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LatheShape {
    pub profile: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub segments: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExtrudeShape {
    pub path: Vec<[f64; 2]>,
    pub depth: f64,
}

/// A built-in device body: `phone`, `tablet` (landscape),
/// `tablet-portrait` (upright, an iPad's 3:4 screen) or `laptop`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceBody {
    pub kind: String,
}

impl DeviceBody {
    pub const KINDS: [&'static str; 4] = ["phone", "tablet", "tablet-portrait", "laptop"];
    pub fn is_known(&self) -> bool {
        Self::KINDS.contains(&self.kind.as_str())
    }
}

/// Type as a body: `text` set in `fontFamily` (the caption font stack;
/// absent means the system face), `bold`/`italic`, extruded `depth` em
/// along its own Z (default 0.25 — the text is 1 em tall), with 1 em =
/// `size` world units (default 1). Centred on its box, facing +Z.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextBody {
    pub text: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub bold: Option<bool>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub italic: Option<bool>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub depth: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub size: Option<f64>,
}

impl TextBody {
    pub fn depth(&self) -> f64 {
        self.depth.unwrap_or(0.25)
    }
    pub fn size(&self) -> f64 {
        self.size.unwrap_or(1.0)
    }
}

/// A glTF animation the model carries, written at import (the host reads
/// the file) and re-derived on every open — the stored-answer rule.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelClip {
    pub name: String,
    pub duration: f64,
}

/// Where a model layer is looked at from. Angles in degrees; `distance`
/// in units of the model's `boundsRadius`, so a rule written for one
/// model holds for another; `fov` the vertical field of view. Absent
/// fields take the defaults: yaw -25, pitch 10, roll 0, distance 4.2,
/// fov 30 — a three-quarter view that reads as a product shot, far
/// enough that the model's bounding sphere fits the frame's height.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Camera {
    #[serde(default, skip_serializing_if = "is_none")]
    pub yaw: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub pitch: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub roll: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub distance: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub fov: Option<f64>,
    /// The route the camera flies INTO this keyframe (rung 40): a
    /// `path` resource with a `route`, fitted between where the camera
    /// was at the previous keyframe and where this one puts it — the
    /// same rule as a layer's `motionPath`. Yaw, pitch and distance
    /// still say where the move starts and ends; the route bends it.
    #[serde(default, skip_serializing_if = "is_none")]
    pub motion_path: Option<MotionPath>,
    /// Where the camera LOOKS while it moves (rung 40): `"center"` (the
    /// stage's centre, the default), `"ahead"` (along its route), a
    /// member (`{ "member": "<layer id>" }`) or a point (`{ "point":
    /// [x, y, z] }`, stage radii). Ramps between keyframes.
    #[serde(default, skip_serializing_if = "is_none")]
    pub target: Option<CameraTarget>,
    /// How big the subject is in a camera-framed stage's frame (3D plan
    /// §6½, R2): `wide`, `medium` or `closeUp`. The engine SOLVES this
    /// keyframe's distance so the subject's bounding sphere — the target
    /// member's, or the whole stage's when the camera aims at the centre —
    /// fills a share of the frame's short side at this field of view, so
    /// a ramp between two words cannot cut the subject off. An explicit
    /// `distance` wins. An orbiting stage fits its bodies whatever the
    /// distance, so the word does nothing there.
    #[serde(default, skip_serializing_if = "is_none")]
    pub framing: Option<CameraFraming>,
}

tolerant_enum!(
    CameraFraming,
    Medium,
    [(Wide, "wide"), (Medium, "medium"), (CloseUp, "closeUp")]
);

impl CameraFraming {
    /// The share of the frame's short side the subject's sphere fills.
    pub fn share(self) -> f64 {
        match self.known() {
            CameraFraming::Wide => 0.45,
            CameraFraming::CloseUp => 0.95,
            _ => 0.7,
        }
    }

    /// The camera distance, in units of the SUBJECT's radius, at which
    /// its sphere fills `share()` of a frame whose short side spans
    /// `half_tan` (the tangent of half its angle).
    pub fn subject_distance(self, half_tan: f64) -> f64 {
        let angle = (self.share() * half_tan.max(1e-6)).atan();
        1.0 / angle.sin().max(1e-6)
    }
}

/// What a moving camera looks at: a name (`center`, `ahead`), a stage
/// member by its layer id, or a point in stage radii.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum CameraTarget {
    Named(String),
    Member { member: String },
    Point { point: [f64; 3] },
}

impl CameraTarget {
    pub const NAMES: [&'static str; 2] = ["center", "ahead"];
    /// The name written, for a named target.
    pub fn name(&self) -> Option<&str> {
        match self {
            CameraTarget::Named(n) => Some(n),
            _ => None,
        }
    }
}

impl Camera {
    pub fn yaw(&self) -> f64 {
        self.yaw.unwrap_or(-25.0)
    }
    pub fn pitch(&self) -> f64 {
        self.pitch.unwrap_or(10.0)
    }
    pub fn roll(&self) -> f64 {
        self.roll.unwrap_or(0.0)
    }
    pub fn distance(&self) -> f64 {
        self.distance.unwrap_or(4.2).max(1.05)
    }
    pub fn fov(&self) -> f64 {
        self.fov.unwrap_or(30.0).clamp(5.0, 120.0)
    }
}

/// The key light on a model layer, degrees about the model and a
/// strength; ambient and rim come from the theme. Defaults: yaw 40,
/// pitch 50, intensity 1 — lit from the upper left, like the slabs.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Light {
    #[serde(default, skip_serializing_if = "is_none")]
    pub yaw: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub pitch: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub intensity: Option<f64>,
}

impl Light {
    pub fn yaw(&self) -> f64 {
        self.yaw.unwrap_or(40.0)
    }
    pub fn pitch(&self) -> f64 {
        self.pitch.unwrap_or(50.0)
    }
    pub fn intensity(&self) -> f64 {
        self.intensity.unwrap_or(1.0).clamp(0.0, 4.0)
    }
}

/// Which of a model's clips plays, and where in it. `time` scrubs the
/// clip at this keyframe (ramping between keyframes like any value);
/// absent, the clip runs on layer time like a video, trims included.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClipTime {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub time: Option<f64>,
}
// An audio effect's kind (rung 21). Tolerant, falling back to `None`: an
// effect a newer build adds is skipped here rather than misapplied.
tolerant_enum!(
    AudioEffectKind,
    None,
    [
        (None, "none"),
        (Normalize, "normalize"),
        (Compressor, "compressor"),
        (Eq, "eq"),
        (DeEsser, "deesser"),
        (Limiter, "limiter")
    ]
);

// The macro owns the enum's derive list; the default is spelled here.
#[allow(clippy::derivable_impls)]
impl Default for AudioEffectKind {
    fn default() -> Self {
        AudioEffectKind::None
    }
}

/// One effect in a resource's audio chain, applied before the mix:
/// `compressor` (`thresholdDb` -18, `ratio` 3, `attackMs` 20, `releaseMs`
/// 250, `makeupDb` 0) and `eq` (one band: `frequencyHz`, `widthOctaves` 1,
/// `gainDb`) in list order — headless through ffmpeg's filters, the apps
/// through AVAudioEngine. Then the core's own stages, the same samples in
/// every host (`promo_media::dynamics`): each `deesser` (`frequencyHz`
/// 6500, `widthOctaves` 1, `thresholdDb` -28, `ratio` 4, `attackMs` 2,
/// `releaseMs` 60), then `normalize` (`targetLufs`, default -16) as one
/// static gain wherever it is listed, then a `limiter` (`ceilingDb` -1,
/// `releaseMs` 50, `lookaheadMs` 5) last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AudioEffect {
    #[serde(default)]
    pub kind: AudioEffectKind,
    #[serde(default, skip_serializing_if = "is_none")]
    pub target_lufs: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub threshold_db: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub attack_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub release_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub frequency_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub width_octaves: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub gain_db: Option<f64>,
    /// A compressor's makeup gain, dB 0…24.
    #[serde(default, skip_serializing_if = "is_none")]
    pub makeup_db: Option<f64>,
    /// A limiter's ceiling, sample peak dBFS −24…0.
    #[serde(default, skip_serializing_if = "is_none")]
    pub ceiling_db: Option<f64>,
    /// How far ahead a limiter looks, ms 0.5…20.
    #[serde(default, skip_serializing_if = "is_none")]
    pub lookahead_ms: Option<f64>,
}

impl AudioEffect {
    /// An effect of `kind` with every setting at its default.
    pub fn of(kind: AudioEffectKind) -> Self {
        Self {
            kind,
            target_lufs: None,
            threshold_db: None,
            ratio: None,
            attack_ms: None,
            release_ms: None,
            frequency_hz: None,
            width_octaves: None,
            gain_db: None,
            makeup_db: None,
            ceiling_db: None,
            lookahead_ms: None,
        }
    }
}

// A marker's role. Tolerant: a kind a newer build adds reads as a plain
// marker here — a name at a time is never wrong.
tolerant_enum!(
    MarkerKind,
    Marker,
    [(Marker, "marker"), (Chapter, "chapter")]
);

// The macro owns the enum's derive list; the default is spelled here.
#[allow(clippy::derivable_impls)]
impl Default for MarkerKind {
    fn default() -> Self {
        MarkerKind::Marker
    }
}

/// A marker on the output timeline (rung 20): a named moment, or a
/// chapter start the exporter writes into the container. No render effect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub id: String,
    pub time: f64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: MarkerKind,
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_hex: Option<String>,
}

tolerant_enum!(
    ProjectExportKind,
    Images,
    [(Video, "video"), (Images, "images"), (Gif, "gif")]
);
// The shape of a ramp.
//
// Tolerant, and falling back to `Linear`: a file written by a newer build
// that knows more curves should still play here, and playing it with the
// wrong FEEL is a far better failure than refusing to open it. A reader
// from rung 48 on keeps a value it does not know, so a curve added since
// stamps 48 (see `ProjectLayerKeyframe::needs_rung_48`) and never more.
tolerant_enum!(
    Easing,
    Linear,
    [
        (Linear, "linear"),
        (EaseIn, "easeIn"),
        (EaseOut, "easeOut"),
        (EaseInOut, "easeInOut"),
        (Smooth, "smooth"),
        (EaseInBack, "easeInBack"),
        (EaseOutBack, "easeOutBack"),
        (EaseInOutBack, "easeInOutBack"),
        (EaseOutElastic, "easeOutElastic"),
        (EaseOutBounce, "easeOutBounce"),
    ]
);

/// How far a `Back` curve swings past its target when the keyframe names
/// no `overshoot`: a tenth of the move (Penner's classic s = 1.70158).
pub const DEFAULT_OVERSHOOT: f64 = 0.1;

/// The largest `overshoot` a keyframe may ask for: the swing is at most the
/// whole move again.
pub const MAX_OVERSHOOT: f64 = 1.0;

impl Easing {
    /// Reshapes ramp progress: 0 at 0, 1 at 1. The first five are monotonic
    /// and stay inside 0…1; the overshoot curves (`Back`, `Elastic`) leave
    /// it on purpose — a keyframed NUMBER swings past its target and settles
    /// — and `Bounce` stays inside it. A caller easing a CLOCK (a
    /// transition, a reveal, a gradient's colours) clamps the answer.
    pub fn apply(self, t: f64) -> f64 {
        self.curve(t, None)
    }

    /// [`Easing::apply`] with a keyframe's `overshoot`: for the `Back`
    /// curves, how far past the target the value swings as a share of the
    /// move (0.1 when absent, 0 for none, at most 1); the other curves
    /// ignore it.
    pub fn curve(self, t: f64, overshoot: Option<f64>) -> f64 {
        let t = t.clamp(0.0, 1.0);
        let back = |overshoot: f64| back_constant(overshoot);
        let amount = overshoot
            .filter(|o| o.is_finite())
            .unwrap_or(DEFAULT_OVERSHOOT)
            .clamp(0.0, MAX_OVERSHOOT);
        match self {
            // An easing a newer build wrote runs as the fallback, linear.
            Easing::Linear | Easing::Unknown(_) => t,
            // Quadratic rather than cubic: gentle enough to be the answer to
            // "this looks mechanical" without becoming a gesture of its own.
            Easing::EaseIn => t * t,
            Easing::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            // Smoothstep — the workhorse for camera moves.
            Easing::EaseInOut => t * t * (3.0 - 2.0 * t),
            // Smooth is not a reshaping of progress at all: the ramp runs
            // on the linear clock and the VALUE follows a cubic through
            // the neighbouring keyframes (see the timeline), so a move
            // through several keyframes keeps its speed at each one
            // instead of stopping there the way per-ramp easing does.
            Easing::Smooth => t,
            // Pulls back first, by `overshoot` of the move, then goes.
            Easing::EaseInBack => back_in(t, back(amount)),
            // Arrives past the target by `overshoot` and settles: a pop.
            Easing::EaseOutBack => 1.0 - back_in(1.0 - t, back(amount)),
            // Both, each half covering half the move — so each swings by
            // twice its own share to pass the ends by `overshoot` of the move.
            Easing::EaseInOutBack => {
                let s = back((2.0 * amount).min(2.0 * MAX_OVERSHOOT));
                if t < 0.5 {
                    back_in(2.0 * t, s) / 2.0
                } else {
                    1.0 - back_in(2.0 - 2.0 * t, s) / 2.0
                }
            }
            // A spring: past the target by about a third, ringing down
            // inside the ramp (easings.net's easeOutElastic).
            Easing::EaseOutElastic => {
                if t <= 0.0 {
                    0.0
                } else if t >= 1.0 {
                    1.0
                } else {
                    let c4 = 2.0 * std::f64::consts::PI / 3.0;
                    (-10.0 * t).exp2() * ((t * 10.0 - 0.75) * c4).sin() + 1.0
                }
            }
            // Drops onto the target and bounces three times, never past it.
            Easing::EaseOutBounce => bounce_out(t),
        }
    }

    /// The ramp whose value is a spline through its neighbours rather
    /// than a lerp of its two ends.
    pub fn is_smooth(self) -> bool {
        matches!(self, Easing::Smooth)
    }

    /// The curves that leave 0…1 — a value eased by one passes its
    /// keyframes on the way.
    pub fn overshoots(self) -> bool {
        matches!(
            self,
            Easing::EaseInBack
                | Easing::EaseOutBack
                | Easing::EaseInOutBack
                | Easing::EaseOutElastic
        )
    }

    /// The curves a keyframe's `overshoot` shapes.
    pub fn takes_overshoot(self) -> bool {
        matches!(
            self,
            Easing::EaseInBack | Easing::EaseOutBack | Easing::EaseInOutBack
        )
    }

    /// The curves added at rung 48: an older reader plays them linear and,
    /// from 48, keeps them on save.
    pub fn needs_rung_48(self) -> bool {
        self.overshoots() || matches!(self, Easing::EaseOutBounce)
    }
}

/// Penner's back-in, `(s + 1) t³ − s t²`: dips below 0 before rising.
fn back_in(t: f64, s: f64) -> f64 {
    (s + 1.0) * t * t * t - s * t * t
}

/// The back constant `s` whose curve dips by `overshoot`: the dip of
/// `back_in` is `4 s³ / (27 (s + 1)²)`, increasing in `s`, solved by
/// bisection — a fixed 64 halvings, so every host reaches the same `s`.
pub fn back_constant(overshoot: f64) -> f64 {
    let target = overshoot.clamp(0.0, 2.0 * MAX_OVERSHOOT);
    if target <= 0.0 {
        return 0.0;
    }
    let dip = |s: f64| 4.0 * s * s * s / (27.0 * (s + 1.0) * (s + 1.0));
    let (mut lo, mut hi) = (0.0_f64, 64.0_f64);
    for _ in 0..64 {
        let mid = (lo + hi) / 2.0;
        if dip(mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

/// easings.net's easeOutBounce: four parabolas, each a quarter as high as
/// the last.
fn bounce_out(t: f64) -> f64 {
    let (n1, d1) = (7.5625, 2.75);
    if t < 1.0 / d1 {
        n1 * t * t
    } else if t < 2.0 / d1 {
        let t = t - 1.5 / d1;
        n1 * t * t + 0.75
    } else if t < 2.5 / d1 {
        let t = t - 2.25 / d1;
        n1 * t * t + 0.9375
    } else {
        let t = t - 2.625 / d1;
        n1 * t * t + 0.984375
    }
}

// The nine places a drawn box can hang from.
tolerant_enum!(
    Anchor,
    Center,
    [
        (TopLeft, "topLeft"),
        (Top, "top"),
        (TopRight, "topRight"),
        (Left, "left"),
        (Center, "center"),
        (Right, "right"),
        (BottomLeft, "bottomLeft"),
        (Bottom, "bottom"),
        (BottomRight, "bottomRight"),
    ]
);

// Sizing relative to the whole canvas.
tolerant_enum!(PlacementMode, Fit, [(Fit, "fit"), (Fill, "fill")]);

/// Where a layer's drawn box sits and how big it is — as a RULE, not as
/// numbers. `height`/`width` are the drawn size in canvas pixels (`mode`
/// sizes against the whole canvas instead); `anchor` hangs the box on a
/// nine-point grid, `offset` nudges it in pixels from there.
///
/// The rule is stored and resolved at every read, never baked into
/// zoom/shift — the same contract as a `@name` colour: swap the screenshot
/// for one of another aspect and "centered, 620 tall" is still exactly
/// that. Resolution needs the source's aspect, which comes from the model
/// (`pixelWidth`/`videoNaturalWidth` on the resource, a sprite's cell), so
/// every reader computes the same numbers. A placement with none of
/// `height`/`width`/`mode` is a position-only rule: the box keeps the
/// keyframe's own zoom and only hangs from the anchor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Placement {
    /// Drawn height in canvas pixels.
    #[serde(default, skip_serializing_if = "is_none")]
    pub height: Option<f64>,
    /// Drawn width in canvas pixels. Needs the source aspect.
    #[serde(default, skip_serializing_if = "is_none")]
    pub width: Option<f64>,
    /// Contain/cover the canvas. When more than one size is given, `height`
    /// wins over `width` and `width` over `mode` (validation names the
    /// losers as having no effect).
    #[serde(default, skip_serializing_if = "is_none")]
    pub mode: Option<PlacementMode>,
    /// Absent means `center`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub anchor: Option<Anchor>,
    /// Pixels from the anchor, `[x, y]`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub offset: Option<[f64; 2]>,
    /// Art space (issue #28): the id of the image or video layer whose
    /// picture this one sits on. With `at`, the box's anchor point stays on
    /// that point of the host's art as the host's viewport pans and zooms
    /// — through the ramp — and `offset` nudges from there in canvas
    /// pixels. The box keeps its own size. Absent: canvas space, as ever.
    #[serde(default, skip_serializing_if = "is_none")]
    pub on: Option<String>,
    /// The point on the host's art, `[x, y]` in 0–1 across its whole
    /// picture (0, 0 top-left) — the same coordinates as a viewport.
    #[serde(default, skip_serializing_if = "is_none")]
    pub at: Option<[f64; 2]>,
}

impl Placement {
    /// Whether this rule decides the box's SIZE (and so carries the zoom
    /// track) or only where it hangs.
    pub fn sizes(&self) -> bool {
        self.height.is_some() || self.width.is_some() || self.mode.is_some()
    }

    /// Where a box of KNOWN size hangs: the anchor cell aligns the box's
    /// own corner/edge/centre with the canvas's, offset nudges from there.
    /// This is the caption flavour of placement — the box is the text at
    /// its fontSize plus padding, already measured, so only `anchor` and
    /// `offset` are read. Media placement resolves through the zoom track
    /// instead (`promo-timeline::placement_position`), but the two share
    /// this grid arithmetic by construction.
    pub fn position_box(
        &self,
        box_width: f64,
        box_height: f64,
        canvas_width: f64,
        canvas_height: f64,
    ) -> (f64, f64) {
        let anchor = self.anchor.unwrap_or(Anchor::Center);
        let (column, row) = match anchor {
            Anchor::TopLeft => (0, 0),
            Anchor::Top => (1, 0),
            Anchor::TopRight => (2, 0),
            Anchor::Left => (0, 1),
            // An anchor a newer build wrote sits where the fallback does.
            Anchor::Center | Anchor::Unknown(_) => (1, 1),
            Anchor::Right => (2, 1),
            Anchor::BottomLeft => (0, 2),
            Anchor::Bottom => (1, 2),
            Anchor::BottomRight => (2, 2),
        };
        let place = |span: f64, drawn: f64, cell: i32| match cell {
            0 => 0.0,
            1 => (span - drawn) / 2.0,
            _ => span - drawn,
        };
        let offset = self.offset.unwrap_or([0.0, 0.0]);
        (
            place(canvas_width, box_width, column) + offset[0],
            place(canvas_height, box_height, row) + offset[1],
        )
    }
}
strict_enum!(
    ImageOrientation,
    [
        (Original, "original"),
        (RotateLeft, "rotateLeft"),
        (RotateRight, "rotateRight"),
        (UpsideDown, "upsideDown"),
    ]
);
tolerant_enum!(
    TransitionKind,
    Fade,
    [
        (Fade, "fade"),
        (Wipe, "wipe"),
        (Slide, "slide"),
        (Push, "push"),
        (Scale, "scale"),
        // Rung 25: the kinds that ride the image effects. An older reader
        // plays each as a fade and would save it as one.
        (BlurDissolve, "blurDissolve"),
        (Zoom, "zoom"),
        (Flash, "flash"),
        (Glitch, "glitch"),
        (Dip, "dip"),
        // A drawing build's step: a stroke drawn as if by pen. On a layer
        // it plays as a fade, as an older reader plays it anywhere.
        (Draw, "draw"),
    ]
);

impl TransitionKind {
    /// The kinds an older reader (rung 24 and before) would turn into a
    /// fade on its next save.
    pub fn is_rung_25(self) -> bool {
        matches!(
            self,
            TransitionKind::BlurDissolve
                | TransitionKind::Zoom
                | TransitionKind::Flash
                | TransitionKind::Glitch
                | TransitionKind::Dip
        )
    }
}
tolerant_enum!(
    TransitionEdge,
    Left,
    [
        (Left, "left"),
        (Right, "right"),
        (Top, "top"),
        (Bottom, "bottom"),
    ]
);

tolerant_enum!(
    BlendMode,
    Normal,
    [
        // Source-over: what every layer does unless it says otherwise.
        (Normal, "normal"),
        // Darkens: white drops out. Vignettes, shadows, paper grain.
        (Multiply, "multiply"),
        // Lightens: black drops out. The mode that makes light-effect
        // packs usable at all — glows, flares and leaks ship on black.
        (Screen, "screen"),
        // Sums: pure light. Hotter than screen, clips sooner.
        (Add, "add"),
    ]
);
tolerant_enum!(
    RevealUnit,
    Word,
    [(Character, "character"), (Word, "word"), (Line, "line"),]
);
tolerant_enum!(
    RevealMode,
    Wipe,
    [
        // Write-on: each unit simply appears. The same walk as the others
        // with an arrival of zero — a typewriter is a stagger that does not
        // animate.
        (Wipe, "wipe"),
        // Each unit arrives with its own little motion, one after another.
        (Fade, "fade"),
        (Rise, "rise"),
        (Scale, "scale"),
        // Karaoke: everything is visible and the current unit is tinted.
        (Highlight, "highlight"),
        // Kinetic arrivals (rung 28): each unit turns, tumbles or slides
        // into place on the reveal's own clock.
        (Flip, "flip"),
        (Tumble, "tumble"),
        (Slide, "slide"),
    ]
);

impl RevealMode {
    /// The modes an older reader (rung 27 and before) would turn into a
    /// wipe on its next save.
    pub fn is_rung_28(self) -> bool {
        matches!(
            self,
            RevealMode::Flip | RevealMode::Tumble | RevealMode::Slide
        )
    }
}

/// Text arriving a piece at a time — a typewriter, a word-by-word caption,
/// or a karaoke highlight walking the line.
///
/// A RULE, not keyframes. Baking a per-letter reveal would be dozens of
/// keyframes per caption, would go stale the moment the text or the font
/// changed, and would bloat exactly the JSON that automation writes.
///
/// The pace is `secondsPer` (per unit) or `seconds` (for the whole caption),
/// one or the other; `promo validate` names the conflict when a caption
/// states both. With neither, the reveal spreads across the layer's own
/// duration, so it lands with the caption rather than at some fixed rate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextReveal {
    #[serde(default = "reveal_unit_default")]
    pub by: RevealUnit,
    #[serde(default = "reveal_mode_default")]
    pub mode: RevealMode,
    /// Seconds per unit.
    #[serde(default, skip_serializing_if = "is_none")]
    pub seconds_per: Option<f64>,
    /// Seconds for the whole reveal.
    #[serde(default, skip_serializing_if = "is_none")]
    pub seconds: Option<f64>,
    /// How long ONE unit takes to arrive, for the animated modes.
    ///
    /// This is what separates a typewriter from kinetic type: `wipe` is this
    /// at zero — the unit is simply there — and `rise`/`fade`/`scale` give
    /// each unit its own overlapping little move. Absent, each unit overlaps
    /// its neighbour by half an arrival, so several are in flight together —
    /// which is what makes a stagger read as one motion rather than a queue.
    #[serde(default, skip_serializing_if = "is_none")]
    pub unit_seconds: Option<f64>,
    /// How far a `rise` travels, in multiples of the line height — a
    /// proportion rather than pixels, so it survives being drawn at any
    /// density. Absent, half a line: far enough to read as movement, near
    /// enough not to fly.
    #[serde(default, skip_serializing_if = "is_none")]
    pub rise: Option<f64>,
    /// The colour the active unit takes in `highlight` mode. Absent uses the
    /// caption's own text colour, which makes the highlight invisible — so
    /// it is worth stating.
    #[serde(default, skip_serializing_if = "is_none")]
    pub highlight_color_hex: Option<String>,
    /// Shapes the walk across units, not each unit's own arrival.
    #[serde(default, skip_serializing_if = "is_none")]
    pub easing: Option<Easing>,
    /// Arrive on a take's words (docs/SPEECH-SYNC.md §7.1): the caption's
    /// units are matched to the take's words, and each arrives when its
    /// word is said.
    #[serde(default, skip_serializing_if = "is_none")]
    pub sync: Option<crate::speech::RevealSync>,
    /// Derived from `sync`, the app form only (a save drops it): each
    /// caption word's arrival, in layer-local seconds.
    #[serde(default, skip_serializing_if = "is_none")]
    pub unit_times: Option<Vec<f64>>,
    /// With `unit_times`: when each word's sound ends — what a highlight
    /// goes out at.
    #[serde(default, skip_serializing_if = "is_none")]
    pub unit_ends: Option<Vec<f64>>,
}

fn reveal_unit_default() -> RevealUnit {
    RevealUnit::Word
}

fn reveal_mode_default() -> RevealMode {
    RevealMode::Wipe
}

impl TextReveal {
    /// Whether each unit ANIMATES in, or simply appears. A typewriter is a
    /// stagger whose units arrive instantly — the same walk, no motion.
    pub fn animates(&self) -> bool {
        matches!(
            self.mode,
            RevealMode::Fade
                | RevealMode::Rise
                | RevealMode::Scale
                | RevealMode::Flip
                | RevealMode::Tumble
                | RevealMode::Slide
        )
    }

    /// How long the whole reveal takes, given how many units there are and
    /// how long the caption is on screen.
    pub fn total_seconds(&self, units: usize, layer_duration: Option<f64>) -> f64 {
        if let Some(total) = self.seconds.filter(|s| *s > 0.0) {
            return total;
        }
        if let Some(each) = self.seconds_per.filter(|s| *s > 0.0) {
            return each * units.max(1) as f64;
        }
        // Neither stated: spread across the caption's life, so the last unit
        // lands as the caption leaves rather than at an unrelated moment.
        layer_duration.filter(|d| *d > 0.0).unwrap_or(1.0)
    }
}

/// A chroma key on a media layer (rung 22): pixels whose chroma sits
/// within `tolerance` of `colorHex`'s become transparent, feathered over
/// `softness` beyond it. Applied to the layer's own pixels before its
/// grade, border and mask, so a keyed clip composes like any other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChromaKey {
    pub color_hex: String,
    /// Chroma distance (0…1 in the Cb/Cr plane) fully keyed; default 0.3.
    #[serde(default, skip_serializing_if = "is_none")]
    pub tolerance: Option<f64>,
    /// Feather beyond the tolerance; default 0.1.
    #[serde(default, skip_serializing_if = "is_none")]
    pub softness: Option<f64>,
}

/// Where the pointer was while a screen recording was made (rung 26):
/// what the Mac recorder writes beside the file, and what a layer's
/// `follow` rule reads. Times are SOURCE seconds; positions are unit
/// coordinates of the recorded picture (0…1 across and down). Samples
/// are kept only when the pointer moved; clicks are their own list.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PointerTrack {
    /// `[t, x, y]` per sample, ascending by t.
    #[serde(default)]
    pub samples: Vec<[f64; 3]>,
    /// `[t, x, y]` per click.
    #[serde(default)]
    pub clicks: Vec<[f64; 3]>,
}

/// Follow the pointer (rung 26): the layer's viewport is derived every
/// frame from the recording's pointer track — a window `1/zoom` of the
/// source, its centre an exponentially smoothed pointer position — and
/// each click draws a ring that grows and fades. A RULE, like placement:
/// nothing is baked, and re-trimming the recording keeps it true. Wins
/// over keyframed viewports while present.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Follow {
    /// How far in: the window is `1/zoom` of the source; default 2.
    #[serde(default, skip_serializing_if = "is_none")]
    pub zoom: Option<f64>,
    /// The smoothing time constant in seconds; default 0.35. Larger
    /// follows more lazily.
    #[serde(default, skip_serializing_if = "is_none")]
    pub smoothing: Option<f64>,
    /// Draw a ring at each click; default true.
    #[serde(default, skip_serializing_if = "is_none")]
    pub clicks: Option<bool>,
    /// The ring's colour; default `@accent`, else white.
    #[serde(default, skip_serializing_if = "is_none")]
    pub click_color_hex: Option<String>,
}

/// Auto zoom on a screen recording: the camera eases in to where the
/// action is, holds, and eases back out — or pans straight to the next
/// action when it comes soon. Planned by `promo-timeline`'s `autozoom`
/// into ordinary viewport keyframes; this is only what a re-plan reads.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AutoZoom {
    /// How far in; default normal.
    #[serde(default, skip_serializing_if = "is_none")]
    pub amount: Option<AutoZoomAmount>,
    /// How quickly the camera moves and how long it holds; default normal.
    #[serde(default, skip_serializing_if = "is_none")]
    pub pace: Option<AutoZoomPace>,
    /// Source-time spans `[t0, t1]` a person removed a zoom from: a re-plan
    /// leaves them wide.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<[f64; 2]>,
}

tolerant_enum!(
    AutoZoomAmount,
    Normal,
    [(Subtle, "subtle"), (Normal, "normal"), (Strong, "strong")]
);

tolerant_enum!(
    AutoZoomPace,
    Normal,
    [(Calm, "calm"), (Normal, "normal"), (Brisk, "brisk")]
);

/// Where a recording's picture changed, condensed for planning: a few KB
/// for minutes of video. Times are source seconds, boxes unit source
/// coordinates `[x, y, w, h]`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActivityTrack {
    /// The meter's version: a newer meter re-measures rather than trust an
    /// older track.
    #[serde(default)]
    pub meter: u32,
    /// Frames analysed per second.
    #[serde(default)]
    pub rate: f64,
    /// `[t0, t1, x, y, w, h, weight]` per burst of local change; weight is
    /// how much changed, 0–1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<[f64; 7]>,
    /// Instants where most of the picture changed at once — a new screen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<f64>,
    /// `[t0, t1]` spans where the content scrolled or panned as a whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scrolls: Vec<[f64; 2]>,
    /// Boxes that kept changing on their own (a playing video, a clock, a
    /// spinner) and were left out of `events`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ambient: Vec<[f64; 4]>,
}

/// Per-layer image effects (rung 24), on this layer's own pixels and
/// nobody else's: a blur (Gaussian, or directional when `blurAngle` is
/// given), a glow (the bright parts, blurred and added back), a vignette
/// (darkening toward the layer's own edges), film grain (monochrome,
/// fresh every frame) and an unsharp-mask sharpen. The constants here
/// are the shorthand; the keyframe fields `blur`, `glow` and `vignette`
/// are the full form and win per field when present — the grade's rule.
/// Absent means none. Radii are canvas px, like a corner radius.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerEffects {
    /// Blur radius in canvas px; 0 is sharp.
    #[serde(default, skip_serializing_if = "is_none")]
    pub blur: Option<f64>,
    /// Degrees, clockwise from the x axis; present makes the blur
    /// DIRECTIONAL along that angle (a motion smear) instead of round.
    #[serde(default, skip_serializing_if = "is_none")]
    pub blur_angle: Option<f64>,
    /// Glow amount 0…1; 0 is none.
    #[serde(default, skip_serializing_if = "is_none")]
    pub glow: Option<f64>,
    /// How far the glow spreads, canvas px; default 24.
    #[serde(default, skip_serializing_if = "is_none")]
    pub glow_radius: Option<f64>,
    /// Luminance (0…1) above which pixels glow; default 0.6.
    #[serde(default, skip_serializing_if = "is_none")]
    pub glow_threshold: Option<f64>,
    /// Vignette amount 0…1; 0 is none. Black at the amount, at the
    /// layer's corners.
    #[serde(default, skip_serializing_if = "is_none")]
    pub vignette: Option<f64>,
    /// How wide the falloff band is, 0…1 of the half-diagonal; default 0.5.
    #[serde(default, skip_serializing_if = "is_none")]
    pub vignette_softness: Option<f64>,
    /// Film grain amount 0…1; 0 is none.
    #[serde(default, skip_serializing_if = "is_none")]
    pub grain: Option<f64>,
    /// Unsharp-mask amount 0…2; 0 is none.
    #[serde(default, skip_serializing_if = "is_none")]
    pub sharpen: Option<f64>,
}

impl LayerEffects {
    /// Nothing set: the block says no more than its absence would.
    pub fn is_empty(&self) -> bool {
        self.blur.is_none()
            && self.blur_angle.is_none()
            && self.glow.is_none()
            && self.glow_radius.is_none()
            && self.glow_threshold.is_none()
            && self.vignette.is_none()
            && self.vignette_softness.is_none()
            && self.grain.is_none()
            && self.sharpen.is_none()
    }
}

/// A per-layer colour grade, applied to the layer's own pixels only —
/// the screenshot goes black-and-white while everything around it keeps
/// its colour. NOT an adjustment layer: nothing beneath is touched.
///
/// `saturation` 1 is untouched and 0 is grey; `contrast` 1 is untouched;
/// `brightness` is additive around 0; `tint` multiplies `tintHex` in at
/// `tintAmount` (a gel — 1 is fully gelled). Applied in that order, so
/// saturation 0 plus a warm tint reads as a duotone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerAdjustments {
    #[serde(default, skip_serializing_if = "is_none")]
    pub saturation: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub contrast: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub brightness: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub tint_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub tint_amount: Option<f64>,
    /// A LUT resource (`kind: "lut"`, a `.cube` file) applied after the
    /// adjustments above, mixed in by `lutAmount` (0…1, default 1).
    #[serde(default, skip_serializing_if = "is_none", rename = "lutResourceID")]
    pub lut_resource_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub lut_amount: Option<f64>,
}

/// A per-layer camera shutter.
///
/// `shutter` is the fraction of one frame interval the shutter stays open —
/// 0.5 is the classic 180 degrees. Frame-relative rather than seconds,
/// because that is the number that keeps the LOOK stable against judder:
/// a cinematographer changing frame rate keeps the angle, not the exposure
/// time. The engine samples the layer's resolved GEOMETRY across that
/// window and averages; the source pixels are decoded once, at the frame's
/// own time. That is a choice, not a shortcut — this blurs the motion the
/// EDITOR added (moves, zooms, pans, rotations, rising words), which is
/// what reads as "rendered" without it. Footage carries its own camera
/// blur already, and re-deriving it would mean N decodes per output frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MotionBlur {
    pub shutter: f64,
}

/// How a layer ENTERS or LEAVES.
///
/// A wipe reveals the layer from an edge without moving it; a slide brings it
/// in from off-canvas; a push does the same and shoves what it is replacing
/// out the opposite side; a scale grows it into place; a fade is the same ramp
/// `fadeIn`/`fadeOut` describe in one number. `from` is the edge the motion
/// starts at and is ignored by fade and scale.
///
/// Push only has something to push at a resource SWAP, where the outgoing
/// material is known. At a layer's own edge there is nothing underneath that
/// belongs to it, so it behaves as a slide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerTransition {
    pub kind: TransitionKind,
    #[serde(default, skip_serializing_if = "is_none")]
    pub from: Option<TransitionEdge>,
    /// Seconds. A transition longer than the layer is clamped to it.
    #[schemars(with = "crate::musical::SecondsOrMusical")]
    pub duration: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    pub easing: Option<Easing>,
}

impl LayerTransition {
    /// The edge the motion comes from, defaulting per kind: a wipe reads
    /// left-to-right like text, a slide comes up from the bottom, which is
    /// how a lower third arrives.
    pub fn edge(&self) -> TransitionEdge {
        self.from.unwrap_or(match self.kind {
            TransitionKind::Slide => TransitionEdge::Bottom,
            // A push reads left-to-right, like reading: the new material
            // comes in from the right and shoves the old one out to the left.
            TransitionKind::Push => TransitionEdge::Right,
            _ => TransitionEdge::Left,
        })
    }
}

strict_enum!(SubtitleVoiceKind, [(Recorded, "recorded")]);
strict_enum!(
    SubtitleTextAlignment,
    [
        (Leading, "leading"),
        (Center, "center"),
        (Trailing, "trailing")
    ]
);
// The weight of a caption's face. Strict: a misspelt weight should be
// noticed, not silently drawn regular.
strict_enum!(
    SubtitleFontWeight,
    [
        (UltraLight, "ultraLight"),
        (Thin, "thin"),
        (Light, "light"),
        (Regular, "regular"),
        (Medium, "medium"),
        (Semibold, "semibold"),
        (Bold, "bold"),
        (Heavy, "heavy"),
        (Black, "black")
    ]
);
impl SubtitleFontWeight {
    /// The usual numeric weight, as every font stack spells it.
    pub fn value(self) -> u16 {
        match self {
            SubtitleFontWeight::UltraLight => 100,
            SubtitleFontWeight::Thin => 200,
            SubtitleFontWeight::Light => 300,
            SubtitleFontWeight::Regular => 400,
            SubtitleFontWeight::Medium => 500,
            SubtitleFontWeight::Semibold => 600,
            SubtitleFontWeight::Bold => 700,
            SubtitleFontWeight::Heavy => 800,
            SubtitleFontWeight::Black => 900,
        }
    }
}
strict_enum!(
    SubtitleFontFamily,
    [
        (System, "system"),
        (Rounded, "rounded"),
        (Serif, "serif"),
        (Monospaced, "monospaced"),
        (HelveticaNeue, "helveticaNeue"),
        (AvenirNext, "avenirNext"),
        (GillSans, "gillSans"),
        (Futura, "futura"),
        (TrebuchetMS, "trebuchetMS"),
        (Georgia, "georgia"),
        (Palatino, "palatino"),
        (TimesNewRoman, "timesNewRoman"),
        (AmericanTypewriter, "americanTypewriter"),
        (CourierNew, "courierNew"),
        (Chalkboard, "chalkboard"),
        (MarkerFelt, "markerFelt"),
        (SnellRoundhand, "snellRoundhand"),
    ]
);
strict_enum!(
    DrawingShapeKind,
    [(Pen, "pen"), (Line, "line"), (Oval, "oval"), (Rect, "rect")]
);

// `ResourceFrame.Kind` — legacy "phone" folds into Device. Every string this
// app has ever written is enumerated, so an unknown one is a typo, not an older
// frame: it decodes to None rather than silently becoming a device slab. Mirrors
// `ResourceFrame.Kind.init(from:)`.
tolerant_enum!(
    ResourceFrameKind,
    None,
    [(None, "none"), (Border, "border"), (Device, "device")],
    legacy: [(Device, "phone")]
);

// `ResourceFrame.Material` — unknown values fall back to Space Black.
tolerant_enum!(
    FrameMaterial,
    SpaceBlack,
    [
        (SpaceBlack, "spaceBlack"),
        (NaturalTitanium, "naturalTitanium"),
        (Silver, "silver"),
        (Gold, "gold"),
        (DeepBlue, "deepBlue"),
        (PlasticWhite, "plasticWhite"),
        (PlasticBlack, "plasticBlack"),
        (PlasticBlue, "plasticBlue"),
        (PlasticRed, "plasticRed"),
        (PlasticGreen, "plasticGreen"),
        (PlasticYellow, "plasticYellow"),
        (PlasticPink, "plasticPink"),
    ]
);

// ---------------------------------------------------------------------------
// Subtitles

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleStyle {
    /// Where the caption BOX hangs, in the same placement language media
    /// layers use — `anchor` on the nine-point grid plus `offset` pixels
    /// (rung 18). Only those two fields are read on a caption: the box's
    /// size is the text at `fontSize` plus padding, so `height`/`width`/
    /// `mode` mean nothing here and validation says so. Margins keep their
    /// other job — the WRAP WIDTH — and when a placement is present they
    /// stop deciding position.
    #[serde(default, skip_serializing_if = "is_none")]
    pub placement: Option<Placement>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub left_margin: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub right_margin: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub vertical_margin: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub alignment: Option<SubtitleTextAlignment>,
    /// The plate around THIS caption. Composition-wide versions of both live
    /// on `CompositionSettings`; these override them, the way every other
    /// look field here does.
    #[serde(default, skip_serializing_if = "is_none")]
    pub padding: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub corner_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub font_family: Option<SubtitleFontFamily>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub is_bold: Option<bool>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub is_italic: Option<bool>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub text_color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub background_color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub background_opacity: Option<f64>,
    /// Outline round the glyphs, in canvas pixels. What lets a caption sit
    /// on FOOTAGE with no plate — the social-caption look — where plain
    /// text turns to mush over a bright frame. Drawn inside the padding, so
    /// a stroke wider than `subtitleBackgroundPadding` is clipped rather
    /// than moving the caption.
    #[serde(default, skip_serializing_if = "is_none")]
    pub stroke_color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub stroke_width: Option<f64>,
    /// A soft shadow under everything else, on the same padding budget.
    #[serde(default, skip_serializing_if = "is_none")]
    pub shadow_color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub shadow_opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub shadow_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub shadow_offset: Option<[f64; 2]>,
    /// Text arriving a piece at a time. Absent means the caption appears
    /// whole, which is what every caption did before this existed — so an
    /// older reader dropping it degrades correctly and no version gate is
    /// needed.
    /// Letter spacing in points at the caption's own size (rung 42):
    /// positive opens a wordmark out, negative tightens a big headline.
    /// Absent is the font's own spacing.
    #[serde(default, skip_serializing_if = "is_none")]
    pub tracking: Option<f64>,
    /// The face's weight (rung 42), Apple's own ladder: ultraLight, thin,
    /// light, regular, medium, semibold, bold, heavy, black. Wins over
    /// `isBold`, which only ever chose between regular and bold.
    #[serde(default, skip_serializing_if = "is_none")]
    pub weight: Option<SubtitleFontWeight>,
    /// Line spacing as a multiple of the font size (rung 42); absent is
    /// 1.25, which is what every caption used before it could be said.
    #[serde(default, skip_serializing_if = "is_none")]
    pub line_height: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub reveal: Option<TextReveal>,
    /// Extruded type by stacking (rung 27): `count` copies of the caption
    /// drawn under the face, each `offset` canvas px further along and
    /// shaded darker, so the words read as solid letters with a side —
    /// the classic long-shadow extrusion, pure 2D, lit by choosing the
    /// offset from the light. Absent means flat.
    #[serde(default, skip_serializing_if = "is_none")]
    pub depth: Option<TextDepth>,
    /// Styled runs (issue #42): the caption's text in pieces, each with its
    /// own size, colour and weight — a two-colour headline over a small
    /// byline on one card. Each run starts a new line unless `sameLine`.
    /// Present, they ARE the caption's text; `captionText` is not drawn.
    #[serde(default, skip_serializing_if = "is_none")]
    pub runs: Option<Vec<CaptionRun>>,
    /// A paper plate behind the text instead of the flat panel (issue
    /// #42): `indexCard` (cream, ruled, a torn foot and a soft shadow),
    /// `tag` (a kraft luggage tag, point and hole on the left) or `tape`
    /// (a strip of masking tape). `backgroundColorHex` tints the paper.
    #[serde(default, skip_serializing_if = "is_none")]
    pub plate: Option<String>,
    /// The widest line's most, as a fraction of the canvas width (issue
    /// #42): the type shrinks — never grows — until it fits, so a card
    /// needs no guessed `fontSize`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub fit_width: Option<f64>,
}

/// One piece of a caption's text with its own look: see
/// [`SubtitleStyle::runs`]. What a run leaves out, the caption says.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CaptionRun {
    pub text: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub weight: Option<SubtitleFontWeight>,
    /// Continue the line the run before it is on, rather than start one.
    #[serde(default, skip_serializing_if = "is_none")]
    pub same_line: Option<bool>,
}

impl SubtitleStyle {
    /// Fields an older reader ignores (issue #42): stamped 48.
    pub fn needs_rung_48(&self) -> bool {
        self.runs.is_some() || self.plate.is_some() || self.fit_width.is_some()
    }

    /// The text the runs say, lines joined by newlines; None without runs.
    pub fn runs_text(&self) -> Option<String> {
        let runs = self.runs.as_ref().filter(|r| !r.is_empty())?;
        let mut out = String::new();
        for (i, run) in runs.iter().enumerate() {
            if i > 0 && run.same_line != Some(true) {
                out.push('\n');
            }
            out.push_str(&run.text);
        }
        Some(out)
    }
}

/// Extruded type by stacking: see [`SubtitleStyle::depth`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TextDepth {
    /// Copies under the face; default 6.
    #[serde(default, skip_serializing_if = "is_none")]
    pub count: Option<u32>,
    /// Canvas px per copy, `[dx, dy]`; default `[2, 2]` (down-right, lit
    /// from the top-left).
    #[serde(default, skip_serializing_if = "is_none")]
    pub offset: Option<[f64; 2]>,
    /// How dark the side is, 0…1 of the way to `colorHex`; default 0.6.
    #[serde(default, skip_serializing_if = "is_none")]
    pub shade: Option<f64>,
    /// The side's colour; default black. A palette name works.
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_hex: Option<String>,
}

impl TextDepth {
    pub fn count(&self) -> u32 {
        self.count.unwrap_or(6).min(64)
    }
    pub fn offset(&self) -> [f64; 2] {
        self.offset.unwrap_or([2.0, 2.0])
    }
    pub fn shade(&self) -> f64 {
        self.shade.unwrap_or(0.6).clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SubtitleVoiceClip {
    pub filename: String,
    pub kind: SubtitleVoiceKind,
}

/// Mirrors `SubtitleEntry` custom Codable: decode accepts legacy
/// `startTime`/`endTime`; encode emits only `id`/`text`/`time`/`style`
/// (+`voiceClip` when present).
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleEntry {
    pub id: String,
    pub text: String,
    pub time: f64,
    pub style: SubtitleStyle,
    pub voice_clip: Option<SubtitleVoiceClip>,
    /// Legacy `endTime`, kept in memory for `migratedKeyframes` — never
    /// re-encoded (matches Swift).
    pub legacy_end_time: Option<f64>,
}

#[derive(Deserialize)]
struct SubtitleEntryWire {
    #[serde(default)]
    id: Option<String>,
    text: String,
    #[serde(default)]
    time: Option<f64>,
    #[serde(default, rename = "startTime")]
    start_time: Option<f64>,
    #[serde(default, rename = "endTime")]
    end_time: Option<f64>,
    #[serde(default)]
    style: Option<SubtitleStyle>,
    #[serde(default, rename = "voiceClip")]
    voice_clip: Option<SubtitleVoiceClip>,
}

impl<'de> Deserialize<'de> for SubtitleEntry {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = SubtitleEntryWire::deserialize(d)?;
        Ok(SubtitleEntry {
            // Swift substitutes a random UUID when absent; fixtures always
            // carry one, so an empty id only ever means a hand-built value.
            id: w.id.unwrap_or_default(),
            text: w.text,
            time: w.time.or(w.start_time).unwrap_or(0.0),
            style: w.style.unwrap_or_default(),
            voice_clip: w.voice_clip,
            legacy_end_time: w.end_time,
        })
    }
}

impl Serialize for SubtitleEntry {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize, schemars::JsonSchema)]
        struct Wire<'a> {
            id: &'a str,
            text: &'a str,
            time: f64,
            style: &'a SubtitleStyle,
            #[serde(skip_serializing_if = "is_none", rename = "voiceClip")]
            voice_clip: &'a Option<SubtitleVoiceClip>,
        }
        Wire {
            id: &self.id,
            text: &self.text,
            time: self.time,
            style: &self.style,
            voice_clip: &self.voice_clip,
        }
        .serialize(s)
    }
}

// ---------------------------------------------------------------------------
// Composition settings + keyframes

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VideoKeyframe {
    #[serde(default)]
    pub id: String,
    pub time: f64,
    pub zoom: f64,
    pub vertical_shift: f64,
    #[serde(default)]
    pub horizontal_shift: f64,
    #[serde(default = "default_transition")]
    pub transition_duration: f64,
}

fn default_transition() -> f64 {
    0.5
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundKeyframe {
    #[serde(default)]
    pub id: String,
    pub time: f64,
    #[serde(default = "default_black")]
    pub color_hex: String,
    #[serde(default = "default_transition")]
    pub transition_duration: f64,
}

fn default_black() -> String {
    "000000".into()
}

/// The light the world gives a body beyond the key light (rung 35): a
/// built-in ENVIRONMENT the model pass mirrors in metals and sheens on
/// glossy dielectrics — `studio` (a soft box over neutral grey), `sunset`
/// (a low warm sun under a cool sky) or `night` (a cold moon over a dark
/// floor) — or, rung 46, a PICTURE of the world: `resourceID` names an
/// image resource, an equirectangular panorama twice as wide as tall,
/// and the bodies mirror that picture instead (the preset, if any, is
/// what shows while the picture cannot be read). `intensity` scales it
/// (default 1); `rotation` turns it about the vertical, in degrees
/// (default 0). Absent, the pass keeps its synthetic sky and ground.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SceneEnvironment {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset: String,
    #[serde(default, skip_serializing_if = "is_none", rename = "resourceID")]
    pub resource_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub intensity: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub rotation: Option<f64>,
}

impl SceneEnvironment {
    pub const PRESETS: [&'static str; 3] = ["studio", "sunset", "night"];
    pub fn intensity(&self) -> f64 {
        self.intensity.unwrap_or(1.0)
    }
    pub fn rotation(&self) -> f64 {
        self.rotation.unwrap_or(0.0)
    }
    /// Names something the pass can show: a built-in preset, or a
    /// picture (whose preset, if written, must also be one).
    pub fn is_known(&self) -> bool {
        Self::PRESETS.contains(&self.preset.as_str())
            || (self.resource_id.is_some() && self.preset.is_empty())
    }
    /// A picture of the world names the environment (rung 46).
    pub fn needs_rung_46(&self) -> bool {
        self.resource_id.is_some()
    }
}

/// Mirrors `CompositionSettings` — every field falls back to its default on
/// decode (Swift uses `try?` per field), and every field is re-encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct CompositionSettings {
    pub canvas_width: f64,
    pub canvas_height: f64,
    /// Frames per second for video output. `None` renders at 30.
    ///
    /// It belongs with the canvas rather than on the command line: a project
    /// that renders differently depending on which flag someone remembered is
    /// not reproducible. Fractional rates are honoured, which matters more
    /// than it sounds — screen recordings are commonly 60000/1001 (59.94), and
    /// rendering those at exactly 30 resamples a source that would have gone
    /// 2:1 into 29.97 untouched.
    pub fps: Option<f64>,
    pub subtitle_left_margin: f64,
    pub subtitle_right_margin: f64,
    pub subtitle_vertical_margin: f64,
    pub subtitle_font_size: f64,
    pub subtitle_font_family: SubtitleFontFamily,
    pub subtitle_bold: bool,
    pub subtitle_italic: bool,
    pub subtitle_color_hex: String,
    pub background_color_hex: String,
    /// The project's default background. When present it replaces the flat
    /// `background_color_hex` — which stays as the fallback, so a project
    /// that never wanted a gradient is unaffected.
    pub background_gradient: Option<BackgroundGradient>,
    /// Named colours any colour field may reference as `@name`.
    pub palette: Option<Vec<PaletteColor>>,
    /// The PALETTE resource this project follows, when one is selected.
    /// `palette` above is its materialized copy (the app rewrites it on
    /// open and save), so every resolver keeps reading one field. Wire
    /// name `paletteResourceID` (the wire and borrow structs carry it).
    pub palette_resource_id: Option<String>,
    pub subtitle_background_color_hex: String,
    pub subtitle_background_opacity: f64,
    pub subtitle_background_padding: f64,
    /// Composition-wide caption outline and shadow — the defaults a caption
    /// falls back to, exactly like the colours above.
    pub subtitle_stroke_color_hex: String,
    pub subtitle_stroke_width: f64,
    pub subtitle_shadow_color_hex: String,
    pub subtitle_shadow_opacity: f64,
    pub subtitle_shadow_radius: f64,
    /// Where the shadow falls, in canvas pixels. `None` keeps the derived
    /// drop — straight down by half the blur — which is what every project
    /// authored before this field expects.
    pub subtitle_shadow_offset: Option<[f64; 2]>,
    /// The reveal every caption falls back to — a project that types all its
    /// captions says it once here.
    pub subtitle_reveal: Option<TextReveal>,
    /// The scene's environment (rung 35) — what metals mirror. See
    /// `SceneEnvironment`.
    pub environment: Option<SceneEnvironment>,
    pub subtitle_background_corner_radius: f64,
    /// What a caption that never chose an alignment gets. Centre, which is
    /// what the renderer already fell back to.
    pub subtitle_alignment: SubtitleTextAlignment,
    pub video_border_color_hex: String,
    pub video_border_width: f64,
    pub video_corner_radius: f64,
    /// Composition-wide drop shadow under media layers (video/image) — the
    /// default a resource frame's own shadow fields fall back to, exactly
    /// as captions fall back to `subtitle_shadow_*`. OFF by default: a
    /// shadow appearing under every existing layer would change what every
    /// project already renders.
    pub video_shadow_color_hex: String,
    pub video_shadow_opacity: f64,
    /// Penumbra length in canvas px: the shadow fades out over this
    /// distance beyond the layer's edge.
    pub video_shadow_radius: f64,
    /// Where the shadow falls, in canvas pixels. `None` keeps the derived
    /// drop — straight down by half the blur — the caption rule.
    pub video_shadow_offset: Option<[f64; 2]>,
    pub video_keyframes: Vec<VideoKeyframe>,
    pub background_keyframes: Vec<BackgroundKeyframe>,
    pub image_export_scale_percent: f64,
    pub gif_export_scale_percent: f64,
    pub gif_export_fps: f64,
    pub video_export_width: Option<f64>,
    pub video_export_height: Option<f64>,
    /// Which audio's beat grid drives musical time values
    /// (`crate::musical`), and where its source second 0 sits.
    pub beat_clock: Option<crate::musical::BeatClock>,
    /// The take speech values count on when they name none
    /// (docs/SPEECH-SYNC.md §6.3).
    pub speech_clock: Option<crate::speech::SpeechClock>,
    /// Layers laid back to back, each for a length — parsed and kept;
    /// resolved from slice 3.
    pub sequence: Option<Vec<crate::musical::SequenceEntry>>,
    /// Flashes on the beat grid — parsed and kept; expanded from slice 6.
    pub flash: Option<crate::musical::OneOrMany<crate::musical::Flash>>,
    /// Unknown keys, preserved — see `ProjectMetadata::extra` (review
    /// 2026-09-27, P2-44).
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for CompositionSettings {
    fn default() -> Self {
        CompositionSettings {
            canvas_width: 1920.0,
            canvas_height: 1080.0,
            fps: None,
            palette_resource_id: None,
            // Symmetric, and low in the frame. The old defaults — 720 left
            // against 60 right — came from captions set beside a phone
            // screenshot: on a 1920 canvas they put the text panel at
            // x=720..1860, centred 330px right of the frame's centre, with
            // its top edge 80px down. Every one of the ten shipped templates
            // corrected them to 120/120, and promo-text's own TextStyle
            // default was symmetric all along.
            subtitle_left_margin: 120.0,
            subtitle_right_margin: 120.0,
            // Measured from the TOP, so this is a position, not an inset:
            // 880 on the default 1080-tall canvas is the lower third, where
            // a caption belongs. 80 put it against the top edge.
            subtitle_vertical_margin: 880.0,
            subtitle_font_size: 72.0,
            subtitle_font_family: SubtitleFontFamily::System,
            subtitle_bold: true,
            subtitle_italic: false,
            subtitle_color_hex: "FFFFFF".into(),
            background_color_hex: "000000".into(),
            background_gradient: None,
            palette: None,
            subtitle_background_color_hex: "000000".into(),
            subtitle_background_opacity: 0.7,
            subtitle_background_padding: 16.0,
            // Off by default: a stroke appearing on every existing caption
            // would change what every project already renders.
            subtitle_stroke_color_hex: "000000".into(),
            subtitle_stroke_width: 0.0,
            subtitle_shadow_color_hex: "000000".into(),
            subtitle_shadow_opacity: 0.0,
            subtitle_shadow_radius: 0.0,
            subtitle_shadow_offset: None,
            subtitle_reveal: None,
            environment: None,
            subtitle_alignment: SubtitleTextAlignment::Center,
            subtitle_background_corner_radius: 8.0,
            video_border_color_hex: "FFFFFF".into(),
            video_border_width: 0.0,
            video_corner_radius: 0.0,
            video_shadow_color_hex: "000000".into(),
            video_shadow_opacity: 0.0,
            video_shadow_radius: 0.0,
            video_shadow_offset: None,
            // The layer timeline owns keyframes now, and SkillDriftTests
            // lists these two as fields an assistant must not write — yet
            // every new project was born carrying one of each. Empty is what
            // a project with no legacy timeline should say; both readers
            // already treat an empty list as "no legacy timeline" (identity
            // transform, and the flat background colour).
            video_keyframes: Vec::new(),
            background_keyframes: Vec::new(),
            image_export_scale_percent: 100.0,
            gif_export_scale_percent: 33.0,
            gif_export_fps: 10.0,
            video_export_width: None,
            video_export_height: None,
            beat_clock: None,
            speech_clock: None,
            sequence: None,
            flash: None,
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct CompositionSettingsWire {
    background_gradient: Option<BackgroundGradient>,
    palette: Option<Vec<PaletteColor>>,
    #[serde(rename = "paletteResourceID")]
    palette_resource_id: Option<String>,
    canvas_width: Option<f64>,
    fps: Option<f64>,
    canvas_height: Option<f64>,
    subtitle_left_margin: Option<f64>,
    subtitle_right_margin: Option<f64>,
    subtitle_vertical_margin: Option<f64>,
    subtitle_font_size: Option<f64>,
    subtitle_font_family: Option<SubtitleFontFamily>,
    subtitle_bold: Option<bool>,
    subtitle_italic: Option<bool>,
    subtitle_color_hex: Option<String>,
    background_color_hex: Option<String>,
    subtitle_background_color_hex: Option<String>,
    subtitle_background_opacity: Option<f64>,
    subtitle_background_padding: Option<f64>,
    subtitle_stroke_color_hex: Option<String>,
    subtitle_stroke_width: Option<f64>,
    subtitle_shadow_color_hex: Option<String>,
    subtitle_shadow_opacity: Option<f64>,
    subtitle_shadow_radius: Option<f64>,
    subtitle_shadow_offset: Option<[f64; 2]>,
    subtitle_reveal: Option<TextReveal>,
    environment: Option<SceneEnvironment>,
    subtitle_background_corner_radius: Option<f64>,
    subtitle_alignment: Option<SubtitleTextAlignment>,
    video_border_color_hex: Option<String>,
    video_border_width: Option<f64>,
    video_corner_radius: Option<f64>,
    video_shadow_color_hex: Option<String>,
    video_shadow_opacity: Option<f64>,
    video_shadow_radius: Option<f64>,
    video_shadow_offset: Option<[f64; 2]>,
    video_keyframes: Option<Vec<VideoKeyframe>>,
    background_keyframes: Option<Vec<BackgroundKeyframe>>,
    image_export_scale_percent: Option<f64>,
    gif_export_scale_percent: Option<f64>,
    #[serde(rename = "gifExportFPS")]
    gif_export_fps: Option<f64>,
    video_export_width: Option<f64>,
    video_export_height: Option<f64>,
    beat_clock: Option<crate::musical::BeatClock>,
    speech_clock: Option<crate::speech::SpeechClock>,
    sequence: Option<Vec<crate::musical::SequenceEntry>>,
    flash: Option<crate::musical::OneOrMany<crate::musical::Flash>>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for CompositionSettings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = CompositionSettingsWire::deserialize(d)?;
        let dflt = CompositionSettings::default();
        let background_color_hex = w
            .background_color_hex
            .unwrap_or(dflt.background_color_hex.clone());
        Ok(CompositionSettings {
            background_gradient: w.background_gradient,
            palette: w.palette,
            palette_resource_id: w.palette_resource_id,
            canvas_width: w.canvas_width.unwrap_or(dflt.canvas_width),
            // Absent means "renders at 30", which is not the same as 30 being
            // written down — so it stays None rather than defaulting here.
            fps: w.fps,
            canvas_height: w.canvas_height.unwrap_or(dflt.canvas_height),
            subtitle_left_margin: w.subtitle_left_margin.unwrap_or(dflt.subtitle_left_margin),
            subtitle_right_margin: w
                .subtitle_right_margin
                .unwrap_or(dflt.subtitle_right_margin),
            subtitle_vertical_margin: w
                .subtitle_vertical_margin
                .unwrap_or(dflt.subtitle_vertical_margin),
            subtitle_font_size: w.subtitle_font_size.unwrap_or(dflt.subtitle_font_size),
            subtitle_font_family: w.subtitle_font_family.unwrap_or(dflt.subtitle_font_family),
            subtitle_bold: w.subtitle_bold.unwrap_or(dflt.subtitle_bold),
            subtitle_italic: w.subtitle_italic.unwrap_or(dflt.subtitle_italic),
            subtitle_color_hex: w.subtitle_color_hex.unwrap_or(dflt.subtitle_color_hex),
            subtitle_background_color_hex: w
                .subtitle_background_color_hex
                .unwrap_or(dflt.subtitle_background_color_hex),
            subtitle_background_opacity: w
                .subtitle_background_opacity
                .unwrap_or(dflt.subtitle_background_opacity),
            subtitle_background_padding: w
                .subtitle_background_padding
                .unwrap_or(dflt.subtitle_background_padding),
            subtitle_stroke_color_hex: w
                .subtitle_stroke_color_hex
                .unwrap_or(dflt.subtitle_stroke_color_hex.clone()),
            subtitle_stroke_width: w
                .subtitle_stroke_width
                .unwrap_or(dflt.subtitle_stroke_width),
            subtitle_shadow_color_hex: w
                .subtitle_shadow_color_hex
                .unwrap_or(dflt.subtitle_shadow_color_hex.clone()),
            subtitle_shadow_opacity: w
                .subtitle_shadow_opacity
                .unwrap_or(dflt.subtitle_shadow_opacity),
            subtitle_shadow_radius: w
                .subtitle_shadow_radius
                .unwrap_or(dflt.subtitle_shadow_radius),
            subtitle_shadow_offset: w.subtitle_shadow_offset,
            subtitle_reveal: w.subtitle_reveal,
            environment: w.environment,
            subtitle_alignment: w.subtitle_alignment.unwrap_or(dflt.subtitle_alignment),
            subtitle_background_corner_radius: w
                .subtitle_background_corner_radius
                .unwrap_or(dflt.subtitle_background_corner_radius),
            video_border_color_hex: w
                .video_border_color_hex
                .unwrap_or(dflt.video_border_color_hex),
            video_border_width: w.video_border_width.unwrap_or(dflt.video_border_width),
            video_corner_radius: w.video_corner_radius.unwrap_or(dflt.video_corner_radius),
            video_shadow_color_hex: w
                .video_shadow_color_hex
                .unwrap_or(dflt.video_shadow_color_hex.clone()),
            video_shadow_opacity: w.video_shadow_opacity.unwrap_or(dflt.video_shadow_opacity),
            video_shadow_radius: w.video_shadow_radius.unwrap_or(dflt.video_shadow_radius),
            video_shadow_offset: w.video_shadow_offset,
            video_keyframes: w.video_keyframes.unwrap_or(dflt.video_keyframes),
            // Swift's fallback anchors the default background keyframe on the
            // *decoded* backgroundColorHex, not the constant.
            background_keyframes: w.background_keyframes.unwrap_or_else(|| {
                vec![BackgroundKeyframe {
                    id: String::new(),
                    time: 0.0,
                    color_hex: background_color_hex.clone(),
                    transition_duration: 0.5,
                }]
            }),
            background_color_hex,
            image_export_scale_percent: w
                .image_export_scale_percent
                .unwrap_or(dflt.image_export_scale_percent),
            gif_export_scale_percent: w
                .gif_export_scale_percent
                .unwrap_or(dflt.gif_export_scale_percent),
            gif_export_fps: w.gif_export_fps.unwrap_or(dflt.gif_export_fps),
            video_export_width: w.video_export_width,
            video_export_height: w.video_export_height,
            beat_clock: w.beat_clock,
            speech_clock: w.speech_clock,
            sequence: w.sequence,
            flash: w.flash,
            extra: w.extra,
        })
    }
}

impl Serialize for CompositionSettings {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize, schemars::JsonSchema)]
        #[serde(rename_all = "camelCase")]
        struct Wire<'a> {
            canvas_width: f64,
            #[serde(skip_serializing_if = "Option::is_none")]
            fps: Option<f64>,
            canvas_height: f64,
            subtitle_left_margin: f64,
            subtitle_right_margin: f64,
            subtitle_vertical_margin: f64,
            subtitle_font_size: f64,
            subtitle_font_family: SubtitleFontFamily,
            subtitle_bold: bool,
            subtitle_italic: bool,
            subtitle_color_hex: &'a str,
            background_color_hex: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            background_gradient: &'a Option<BackgroundGradient>,
            #[serde(skip_serializing_if = "Option::is_none")]
            palette: &'a Option<Vec<PaletteColor>>,
            #[serde(rename = "paletteResourceID", skip_serializing_if = "Option::is_none")]
            palette_resource_id: &'a Option<String>,
            subtitle_background_color_hex: &'a str,
            subtitle_background_opacity: f64,
            subtitle_background_padding: f64,
            subtitle_stroke_color_hex: &'a str,
            subtitle_stroke_width: f64,
            subtitle_shadow_color_hex: &'a str,
            subtitle_shadow_opacity: f64,
            subtitle_shadow_radius: f64,
            #[serde(skip_serializing_if = "Option::is_none")]
            subtitle_shadow_offset: &'a Option<[f64; 2]>,
            #[serde(skip_serializing_if = "Option::is_none")]
            subtitle_reveal: &'a Option<TextReveal>,
            #[serde(skip_serializing_if = "Option::is_none")]
            environment: &'a Option<SceneEnvironment>,
            subtitle_background_corner_radius: f64,
            subtitle_alignment: SubtitleTextAlignment,
            video_border_color_hex: &'a str,
            video_border_width: f64,
            video_corner_radius: f64,
            video_shadow_color_hex: &'a str,
            video_shadow_opacity: f64,
            video_shadow_radius: f64,
            #[serde(skip_serializing_if = "Option::is_none")]
            video_shadow_offset: &'a Option<[f64; 2]>,
            video_keyframes: &'a [VideoKeyframe],
            background_keyframes: &'a [BackgroundKeyframe],
            image_export_scale_percent: f64,
            gif_export_scale_percent: f64,
            #[serde(rename = "gifExportFPS")]
            gif_export_fps: f64,
            #[serde(skip_serializing_if = "is_none")]
            video_export_width: &'a Option<f64>,
            #[serde(skip_serializing_if = "is_none")]
            video_export_height: &'a Option<f64>,
            #[serde(skip_serializing_if = "is_none")]
            beat_clock: &'a Option<crate::musical::BeatClock>,
            #[serde(skip_serializing_if = "is_none")]
            speech_clock: &'a Option<crate::speech::SpeechClock>,
            #[serde(skip_serializing_if = "is_none")]
            sequence: &'a Option<Vec<crate::musical::SequenceEntry>>,
            #[serde(skip_serializing_if = "is_none")]
            flash: &'a Option<crate::musical::OneOrMany<crate::musical::Flash>>,
            #[serde(flatten)]
            extra: &'a serde_json::Map<String, serde_json::Value>,
        }
        Wire {
            canvas_width: self.canvas_width,
            fps: self.fps,
            canvas_height: self.canvas_height,
            subtitle_left_margin: self.subtitle_left_margin,
            subtitle_right_margin: self.subtitle_right_margin,
            subtitle_vertical_margin: self.subtitle_vertical_margin,
            subtitle_font_size: self.subtitle_font_size,
            subtitle_font_family: self.subtitle_font_family,
            subtitle_bold: self.subtitle_bold,
            subtitle_italic: self.subtitle_italic,
            subtitle_color_hex: &self.subtitle_color_hex,
            background_color_hex: &self.background_color_hex,
            background_gradient: &self.background_gradient,
            palette: &self.palette,
            palette_resource_id: &self.palette_resource_id,
            subtitle_background_color_hex: &self.subtitle_background_color_hex,
            subtitle_background_opacity: self.subtitle_background_opacity,
            subtitle_background_padding: self.subtitle_background_padding,
            subtitle_stroke_color_hex: &self.subtitle_stroke_color_hex,
            subtitle_stroke_width: self.subtitle_stroke_width,
            subtitle_shadow_color_hex: &self.subtitle_shadow_color_hex,
            subtitle_shadow_opacity: self.subtitle_shadow_opacity,
            subtitle_shadow_radius: self.subtitle_shadow_radius,
            subtitle_shadow_offset: &self.subtitle_shadow_offset,
            subtitle_reveal: &self.subtitle_reveal,
            environment: &self.environment,
            subtitle_alignment: self.subtitle_alignment,
            subtitle_background_corner_radius: self.subtitle_background_corner_radius,
            video_border_color_hex: &self.video_border_color_hex,
            video_border_width: self.video_border_width,
            video_corner_radius: self.video_corner_radius,
            video_shadow_color_hex: &self.video_shadow_color_hex,
            video_shadow_opacity: self.video_shadow_opacity,
            video_shadow_radius: self.video_shadow_radius,
            video_shadow_offset: &self.video_shadow_offset,
            video_keyframes: &self.video_keyframes,
            background_keyframes: &self.background_keyframes,
            image_export_scale_percent: self.image_export_scale_percent,
            gif_export_scale_percent: self.gif_export_scale_percent,
            gif_export_fps: self.gif_export_fps,
            video_export_width: &self.video_export_width,
            video_export_height: &self.video_export_height,
            beat_clock: &self.beat_clock,
            speech_clock: &self.speech_clock,
            sequence: &self.sequence,
            flash: &self.flash,
            extra: &self.extra,
        }
        .serialize(s)
    }
}

// ---------------------------------------------------------------------------
// Layers

impl ProjectLayerKeyframe {
    /// A seek or a playback state: the consumer's transport (rung 47).
    pub fn needs_rung_47(&self) -> bool {
        self.source_time.is_some() || self.playback.is_some()
    }

    /// A framing word on the camera (rung 48, the lossless reader: an
    /// older reader keeps it and draws the stated or default distance).
    pub fn needs_rung_48(&self) -> bool {
        self.camera.as_ref().is_some_and(|c| c.framing.is_some())
            || self.auto.is_some()
            || self.overshoot.is_some()
            || self.easing.is_some_and(Easing::needs_rung_48)
            || self.nodes.is_some()
            || self
                .placement
                .as_ref()
                .is_some_and(|p| p.on.is_some() || p.at.is_some())
            || self
                .motion_path
                .as_ref()
                .is_some_and(|m| m.points.is_some())
    }

    /// Ramp progress `t` (0…1) through this keyframe's easing and its
    /// `overshoot` — the clock every track's ramp INTO it runs on. May
    /// leave 0…1 for the overshoot curves.
    pub fn eased(&self, t: f64) -> f64 {
        self.easing
            .unwrap_or(Easing::Linear)
            .curve(t, self.overshoot)
    }
}

/// What a layer does to the clock of the material it plays (rung 47): a
/// state held from the keyframe that says it to the next that says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Playback {
    Play,
    Pause,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLayerKeyframe {
    pub id: String,
    /// When this keyframe happens, in the layer's own seconds.
    ///
    /// When `wait` is set this is also where the last resolve LEFT it, which
    /// is what lets a wait cost no reader version: a reader that knows
    /// nothing of waiting sees a plain number and draws the last good answer.
    #[schemars(with = "crate::musical::SecondsOrMusical")]
    pub time: f64,
    /// Hold here until one of the layer's `releases` fires.
    ///
    /// Names nothing on purpose. A keyframe pointing at a particular layer
    /// would scatter the coupling across every keyframe that has one; the
    /// LAYER states its releases once, as a pool, and any of them frees the
    /// next waiting keyframe. Nothing here has to know which one it waited
    /// for.
    ///
    /// Resolved like `durationRule` and `placement` — stored, re-resolved on
    /// every read, with the answer written back into `time`. A wait only ever
    /// pushes a keyframe LATER: if every release has already fired it is
    /// skipped, not held, which is what makes resolution a single forward
    /// pass with no deadlock.
    #[serde(default, skip_serializing_if = "is_false")]
    pub wait: bool,
    /// The consumer's transport (rung 47): a SEEK — from this keyframe the
    /// material the layer plays (a video, a composition, an audio, a
    /// sprite) stands at this time of its own. Absent, the material is
    /// wherever its clock already is, by default running since the layer's
    /// start. On a swap keyframe it is where the ARRIVING material starts:
    /// absent, wherever it already is; 0, fresh at the takeover.
    #[serde(default, rename = "sourceTime", skip_serializing_if = "is_none")]
    pub source_time: Option<f64>,
    /// The consumer's transport (rung 47): `play` or `pause`, a state held
    /// until the next keyframe that says. Paused, the material's clock
    /// stops on the frame it is on and its sound stops with it.
    #[serde(default, skip_serializing_if = "is_none")]
    pub playback: Option<Playback>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub zoom: Option<f64>,
    /// Caption font size in points, its own field (rung 18). On a caption
    /// layer the legacy spelling is `zoom` — points wearing a zoom's name —
    /// and it is read forever; this field WINS when both are present, the
    /// richer-statement rule every shorthand pair here follows.
    #[serde(default, skip_serializing_if = "is_none")]
    pub font_size: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub vertical_shift: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub horizontal_shift: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub color_hex: Option<String>,
    /// What the layer shows from this keyframe on — a SWAP, not a ramp.
    ///
    /// The layer's own `resource_id` is the value before the first of these,
    /// so a project with no swaps is untouched. Deliberately a step: there is
    /// no halfway between two images, and dissolving needs both drawn at
    /// once, which one layer cannot do. Honoured on image, caption and
    /// drawing layers — for video and audio a mid-layer swap would silently
    /// turn the layer into a playlist and force an answer to "where does
    /// the second clip start", which is a sequence model rather than a
    /// keyframe.
    /// Spelled `resourceID` on the wire, matching the layer's own field —
    /// camelCase would give `resourceId`, which is not what the format says.
    #[serde(default, skip_serializing_if = "is_none", rename = "resourceID")]
    pub resource_id: Option<String>,
    /// How the swap above happens. Absent, it is a cut — which is what every
    /// swap was before this field existed.
    ///
    /// This is the transition BETWEEN two pieces of material, as opposed to
    /// `transitionIn`/`transitionOut`, which are how the whole layer arrives
    /// and leaves. For its duration the layer draws both resources: the
    /// outgoing one whole, and the incoming one wiping, sliding or fading in
    /// over it. Distinct from `transitionDuration`, which is the ramp between
    /// two keyframes' VALUES and has nothing to do with material.
    #[serde(default, skip_serializing_if = "is_none")]
    pub transition: Option<LayerTransition>,
    /// A background layer's gradient at this keyframe. Animating it is how a
    /// gradient scrolls: shift `start` and `end` along the axis with a
    /// repeating or mirrored ramp and the pattern travels without an edge
    /// ever showing.
    #[serde(default, skip_serializing_if = "is_none")]
    pub gradient: Option<BackgroundGradient>,
    /// Swift `Float` — absolute playback volume 0…1 (legacy name `gain`).
    #[serde(default, skip_serializing_if = "is_none")]
    pub gain: Option<f32>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub rotation: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub tilt_x: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub tilt_y: Option<f64>,
    /// A model layer's camera, light and clip position (rung 29). They
    /// ramp like every other keyframe value.
    #[serde(default, skip_serializing_if = "is_none")]
    pub camera: Option<Camera>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub light: Option<Light>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub clip: Option<ClipTime>,
    /// On a stage member: its distance from the stage's origin along the
    /// camera axis, in the stage's bounds radii, positive toward the
    /// viewer; 0 when absent. Ramps like every keyframe value.
    #[serde(default, skip_serializing_if = "is_none")]
    pub depth: Option<f64>,
    /// On a stage member (rung 31): where it sits across the stage,
    /// `[right, up]` in the stage's bounds radii from the camera axis;
    /// `[0, 0]` when absent. Ramps like every keyframe value.
    #[serde(default, skip_serializing_if = "is_none")]
    pub stage_offset: Option<[f64; 2]>,
    /// On a stage member playing a MORPH (rung 39): how far along it is,
    /// 0 on the first body, 1 on the second. Ramps like every keyframe
    /// value, easing included.
    #[serde(default, skip_serializing_if = "is_none")]
    pub progress: Option<f64>,
    /// 0–1, 1 when unkeyed. Added 2026-08-14 so a composition can express a
    /// fade; the compositor has always had per-quad opacity, only the
    /// keyframe was missing.
    #[serde(default, skip_serializing_if = "is_none")]
    pub opacity: Option<f64>,
    /// The layer's shutter at this keyframe, for a blur that RAMPS — held
    /// then eased into like every other scalar track. The full form of
    /// `layer.motionBlur`, which is the shorthand; when any keyframe
    /// carries a shutter, the keyframes win.
    #[serde(default, skip_serializing_if = "is_none")]
    pub shutter: Option<f64>,
    /// The grade's scalar tracks, for adjustments that RAMP — fade to
    /// grey, warm as the sun sets. Same both-present rule as the shutter:
    /// a keyframed field beats the layer constant of the same name.
    #[serde(default, skip_serializing_if = "is_none")]
    pub saturation: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub contrast: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub brightness: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub tint_amount: Option<f64>,
    /// The effects' scalar tracks (rung 24), for a focus pull, a glow that
    /// pulses, a vignette that closes in. Same rule as the grade: a
    /// keyframed field beats the layer constant of the same name.
    #[serde(default, skip_serializing_if = "is_none")]
    pub blur: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub glow: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub vignette: Option<f64>,
    /// The mask's own placement — the WINDOW flies while the footage holds
    /// still, the inverse of `viewport`. Offsets in canvas px, zoom a
    /// uniform factor about the rect's centre (1 = as placed), rotation
    /// clockwise degrees; each rides the eased scalar clock like `shutter`.
    /// Absent means the mask sits where the rect put it, which is what
    /// every masked layer did before these existed.
    #[serde(default, skip_serializing_if = "is_none")]
    pub mask_offset_x: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub mask_offset_y: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub mask_zoom: Option<f64>,
    /// The window's VERTICAL scale, when it should differ from `mask_zoom`.
    /// Absent means "same as the horizontal" — a mask keeps its own shape
    /// unless something deliberately stretches it, which is why a circle
    /// stays a circle on a layer of any proportion.
    #[serde(default, skip_serializing_if = "is_none")]
    pub mask_zoom_y: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub mask_rotation: Option<f64>,
    /// The ramp INTO this keyframe, in seconds.
    ///
    /// Defaulted rather than required, and that is a correction: this was
    /// the ONLY field on a keyframe a hand-written file had to carry, and
    /// leaving it out was every single `promo_validate` failure in 600
    /// logged tool calls. Its two legacy siblings have defaulted since they
    /// were written; a layer keyframe now matches them at the same 0.5 s.
    #[serde(default = "default_transition")]
    #[schemars(with = "crate::musical::SecondsOrMusical")]
    pub transition_duration: f64,
    /// The share of the gap from the PREVIOUS keyframe spent moving, as a
    /// percentage: 100 starts moving immediately and arrives exactly here,
    /// 0 holds still and is simply at this value when the keyframe lands.
    /// The same quantity as `transitionDuration` in units that survive
    /// retiming — stretch the layer or swap in a longer take and a
    /// percentage still means what it meant. Wins when both are present.
    #[serde(default, skip_serializing_if = "is_none")]
    pub transition_percent: Option<f64>,
    /// The route taken to reach this keyframe. Without one the layer moves
    /// in a straight line, which is what every project does today.
    #[serde(default, skip_serializing_if = "is_none")]
    pub motion_path: Option<MotionPath>,
    /// The shape of the ramp INTO this keyframe — absent means linear, which
    /// is what every ramp was before this existed. It applies to whatever
    /// this keyframe carries: zoom, position (including along a motion path,
    /// where it eases the SPEED through the curve), viewport, rotation,
    /// opacity, gradient. One keyframe can ease while its neighbour on
    /// another track does not, since each track's ramp is its own.
    #[serde(default, skip_serializing_if = "is_none")]
    pub easing: Option<Easing>,
    /// For a `Back` easing: how far past its target the value swings, as a
    /// share of the move — 0.1 when absent (a tenth), 0 for none, at most 1.
    /// The other curves ignore it.
    #[serde(default, skip_serializing_if = "is_none")]
    pub overshoot: Option<f64>,
    /// Which part of the source this layer shows — `[x, y, w, h]` in UNIT
    /// source coordinates (0…1), absent meaning the whole frame. Unit rather
    /// than pixels so the window survives a re-recorded source at another
    /// resolution, or a resource swap. Unlike a swap it RAMPS: the four
    /// numbers interpolate on the ordinary hold-then-ramp rule, and that
    /// ramp IS the zoom-and-pan. The layer's own rect on the canvas is
    /// untouched — a framed video window keeps its place, corner radius and
    /// border while its content travels. Image and video layers only;
    /// `promo-timeline`'s `layer_viewport` owns clamping and the rule.
    #[serde(default, skip_serializing_if = "is_none")]
    pub viewport: Option<[f64; 4]>,
    /// Written by Auto zoom: a signature of the viewport keyframe it planned
    /// (time, window, ramp, easing as written). A re-plan replaces only
    /// keyframes whose values still match their signature; one a person has
    /// edited no longer matches and stays theirs. Ignorable: a reader that
    /// does not know it sees an ordinary viewport keyframe.
    #[serde(default, skip_serializing_if = "is_none")]
    pub auto: Option<String>,
    /// Where and how big the drawn box is, as a rule resolved at every read
    /// (see `Placement`). Wins over raw `zoom`/shifts on the same keyframe.
    /// Reader-gated: an older save would drop the field and bake nothing in
    /// its place. Image and video layers (sprites included).
    #[serde(default, skip_serializing_if = "is_none")]
    pub placement: Option<Placement>,
    /// An SVG's elements at this keyframe (SVG-PLAN.md slice 3): element
    /// address → its keyed values — `visible`, `opacity`, `transform`
    /// (`move`, `scale`, `rotate`), `fill`, `stroke`, `fillStops`,
    /// `strokeStops`, `strokeWidth`. On an image layer showing a vector,
    /// each (element, key) is a track of its own on the layer's clock,
    /// held then eased like every keyframe value (colours mix as a
    /// background colour does; `visible` is a step held from the keyframe
    /// that says it). Keyed on the LAYER, so one SVG animates differently
    /// on two layers; the resource's static overrides are the base a key
    /// never written falls back to. Ignorable: a reader that does not know
    /// it keeps it and draws the static picture.
    #[serde(default, skip_serializing_if = "is_none")]
    pub nodes: Option<std::collections::BTreeMap<String, crate::vector::NodeKey>>,
    /// What this keyframe's musical time fields said before resolution —
    /// see `ProjectLayer::time_specs`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub time_specs: Option<crate::musical::TimeSpecs>,
    /// Unknown keys, preserved — see `ProjectMetadata::extra` (review
    /// 2026-09-27, P2-44: a keyframe field a newer build wrote was dropped by
    /// every re-encode here).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}
/// What a layer does once its local time runs past the end of its source.
///
/// One question rather than a family of features: looping is not a property of
/// a file, it is what this layer does when it runs out of material. Putting it
/// on the layer means the same recording can loop under one layer and freeze
/// under another.
///
/// `PingPong` is deliberately absent. It is expressible — reverse the cut once
/// with ffmpeg (about 0.3s for a few seconds of 1440x900) and play the reversed
/// copy forward — but as a cached derived artifact, not as a playback mode:
/// decoding an inter-frame codec backwards costs a seek per frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BeyondEnd {
    /// Freeze on the last frame. The default, and what happens today.
    Hold,
    /// Start over. Replaces the resource-level `looped` flag for layers that
    /// set it.
    Loop,
    /// Stop drawing. Useful when a layer is sized by something else — an
    /// attachment, say — and should simply not be there once its material is
    /// spent, rather than sitting on a frozen still.
    Hide,
}

/// A motion path: two anchors and the curve between them.
///
/// Deliberately the smallest thing that can be a route — a start, a finish,
/// and up to two control points. No colour, no width, no fill: a path is a
/// tool, not artwork, and every property that would only matter if it were
/// drawn is one more thing to explain. One path per resource, so there is
/// never a question of WHICH stroke a layer follows; drawing again replaces
/// what was there.
///
/// With no controls it is a straight line (the same route a layer takes with
/// no path at all, which makes "add a path" a safe, visible first step). One
/// control is a quadratic curve, two a cubic — the pen-tool shape everyone
/// already knows from vector editors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PathDocument {
    pub start: Point,
    pub end: Point,
    /// 0, 1 or 2 control points. Anything beyond the first two is ignored
    /// rather than refused — a future multi-segment path should not make
    /// today's files unreadable.
    #[serde(default)]
    pub controls: Vec<Point>,
}

impl CompositionSettings {
    /// Turns `@name` into the colour it names; anything else passes through.
    ///
    /// The ONE place a reference becomes a value, so every colour in the
    /// document gains palette support at once and none of them can disagree
    /// about what `@accent` means.
    ///
    /// An unknown name passes through UNCHANGED. It is not a fallback to the
    /// field's own default: the `@name` reaches the hex parser, fails, and
    /// lands on whatever that particular parser does — which in this engine
    /// is black everywhere (`rgba_from_hex`), and in the app's editing canvas
    /// is white for caption text. So an undefined name looks right while it
    /// is being edited and ships invisible. `promo_validate` names it, which
    /// is the only reason this is survivable rather than a hard error.
    pub fn resolve_color<'a>(&'a self, value: &'a str) -> &'a str {
        let Some(name) = value.strip_prefix('@') else {
            return value;
        };
        self.palette
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
            .map(|entry| entry.color_hex.as_str())
            .unwrap_or(value)
    }
}

/// The shape of a background gradient.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GradientKind {
    /// Colours run along the line from `start` to `end`.
    Linear,
    /// Colours run outward from `start`, reaching the last stop at the
    /// distance of `end`.
    Radial,
}

/// What happens outside the 0…1 span of the gradient.
///
/// `Repeat` and `Mirror` are what make a gradient SCROLL: with either of
/// them, animating `start` and `end` along the axis by exactly one period
/// moves the pattern without the ends ever coming into view. Under `Clamp`
/// the same animation just drags two flat regions across the canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum GradientRepeat {
    /// The end colours extend outward forever. The default.
    Clamp,
    /// The ramp tiles. Seamless only if the first and last stop match.
    Repeat,
    /// The ramp tiles, reversing each time, so it is seamless whatever the
    /// end colours are — the cheap way to a scroll that cannot band.
    Mirror,
}

/// One colour along a gradient.
///
/// Both fields decode TOLERANTLY, mirroring the Swift twin
/// (`GradientStop.init(from:)`): an omitted `colorHex` is black and an
/// omitted `at` is 0. A stop is hand-authorable — it is one of the shapes
/// schema.md teaches — and a required field here meant a file the app
/// opened happily made the engine refuse the whole project. Refusing to
/// decode is this format's version gate (see `ProjectResourceKind`), not
/// its authoring-mistake channel; `promo_validate` is that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GradientStop {
    #[serde(default = "default_black")]
    pub color_hex: String,
    /// Where it sits, 0…1 along the gradient.
    #[serde(default)]
    pub at: f64,
}

/// A multi-stop background gradient.
///
/// `start` and `end` are in UNIT canvas coordinates — (0,0) is the top-left
/// corner and (1,1) the bottom-right — so a gradient survives a change of
/// canvas size, and an App Store set rendered at several sizes keeps one
/// look. They also make a scroll expressible as a number rather than a pixel
/// count: shifting `start` and `end` by 1.0 along the axis is exactly one
/// period.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundGradient {
    pub kind: GradientKind,
    /// Ordered by position. Two or more; a gradient of one colour is a fill,
    /// and should be written as `backgroundColorHex` instead.
    pub stops: Vec<GradientStop>,
    /// Linear: where the ramp begins. Radial: the centre. ABSENT means
    /// "follow the surface underneath": a background layer keyframe's
    /// gradient without geometry pulls the PLATE's start/end at every
    /// read, so a recolour-only keyframe tracks later plate edits live;
    /// a plate without one uses the canonical default for its kind.
    #[serde(default, skip_serializing_if = "is_none")]
    pub start: Option<Point>,
    /// Linear: where it ends. Radial: a point at the outer edge, so the
    /// distance between the two is the radius. Absent inherits (see
    /// `start`).
    #[serde(default, skip_serializing_if = "is_none")]
    pub end: Option<Point>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub repeat: Option<GradientRepeat>,
}

impl BackgroundGradient {
    /// The most stops the renderer carries. Eight is far past what a
    /// background wants and keeps the per-frame uniform a fixed size.
    pub const MAX_STOPS: usize = 8;

    /// The canonical geometry for a gradient of `kind` that states none:
    /// linear runs top to bottom; radial blooms from the centre to a
    /// corner.
    pub fn default_geometry(kind: GradientKind) -> (Point, Point) {
        match kind {
            GradientKind::Radial => (Point(0.5, 0.5), Point(1.0, 1.0)),
            _ => (Point(0.5, 0.0), Point(0.5, 1.0)),
        }
    }

    /// This gradient with absent geometry and repeat RESOLVED — against
    /// `base` (the plate's gradient, when a keyframe rides one), else the
    /// canonical default. Everything that consumes geometry reads through
    /// this, which is what makes "no angle/width in the keyframe" mean
    /// "the plate's, live" rather than "whatever was frozen at write".
    pub fn resolved_geometry(&self, base: Option<&BackgroundGradient>) -> BackgroundGradient {
        let fallback = Self::default_geometry(self.kind);
        let base_start = base.and_then(|b| b.start);
        let base_end = base.and_then(|b| b.end);
        let mut resolved = self.clone();
        resolved.start = Some(self.start.or(base_start).unwrap_or(fallback.0));
        resolved.end = Some(self.end.or(base_end).unwrap_or(fallback.1));
        resolved.repeat = self.repeat.or(base.and_then(|b| b.repeat));
        resolved
    }

    pub fn effective_repeat(&self) -> GradientRepeat {
        self.repeat.unwrap_or(GradientRepeat::Clamp)
    }

    /// Stops as the renderer needs them: sorted, clamped into 0…1, capped,
    /// and never fewer than two — a malformed gradient still has to draw
    /// something rather than divide by an empty range.
    pub fn resolved_stops(&self) -> Vec<GradientStop> {
        let mut stops: Vec<GradientStop> = self
            .stops
            .iter()
            .take(Self::MAX_STOPS)
            .map(|stop| GradientStop {
                color_hex: stop.color_hex.clone(),
                at: stop.at.clamp(0.0, 1.0),
            })
            .collect();
        stops.sort_by(|a, b| a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal));
        match stops.len() {
            0 => vec![
                GradientStop {
                    color_hex: "000000".into(),
                    at: 0.0,
                },
                GradientStop {
                    color_hex: "000000".into(),
                    at: 1.0,
                },
            ],
            1 => {
                let only = stops[0].clone();
                vec![
                    GradientStop {
                        color_hex: only.color_hex.clone(),
                        at: 0.0,
                    },
                    GradientStop {
                        color_hex: only.color_hex,
                        at: 1.0,
                    },
                ]
            }
            _ => stops,
        }
    }

    /// Whether two gradients can be interpolated into one another, rather
    /// than cut between. Shape has to match: a three-stop linear cannot
    /// become a five-stop radial halfway.
    pub fn is_compatible_with(&self, other: &BackgroundGradient) -> bool {
        self.kind == other.kind
            && self.effective_repeat() == other.effective_repeat()
            && self.resolved_stops().len() == other.resolved_stops().len()
    }
}

/// How a resource's pixels are sampled when the renderer scales them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ResourceSampling {
    /// Bilinear. The default everywhere, and what a photograph wants.
    Smooth,
    /// Nearest-neighbour: a pixel stays a pixel however far it is scaled up.
    /// Pixel art needs this to look like itself, and a sprite sheet needs it
    /// so a cell's edge does not blend in the frame beside it.
    Nearest,
}

/// An image read as a GRID OF FRAMES rather than one picture.
///
/// A sprite sheet is not a new kind of media — it is an image plus the
/// arithmetic for which part of it to show. That is deliberate: the layer
/// path, the inventory rules and the still-image cache all keep working
/// unchanged, and a sprite layer moves, zooms, rotates and follows a motion
/// path exactly as any image layer does, because the frame is chosen when
/// SAMPLING and the movement happens in the geometry. The two never meet.
///
/// Frames run left to right, top to bottom — the order every exporter writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SpriteSheet {
    pub columns: u32,
    pub rows: u32,
    /// Frames actually used, for a sheet whose last row is short. `None`
    /// means the whole grid.
    #[serde(default, skip_serializing_if = "is_none")]
    pub frame_count: Option<u32>,
    /// Frames per second. `None` plays at 12, the rate hand-drawn animation
    /// has used for a century and a sane default for a sprite.
    #[serde(default, skip_serializing_if = "is_none")]
    pub fps: Option<f64>,
    /// Per-frame durations in seconds, when the source did not use a uniform
    /// rate — a GIF holding one frame for a beat says so here rather than
    /// having the hold averaged away. Length must match the frame count to
    /// be used; anything else falls back to `fps`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub frame_durations: Option<Vec<f64>>,
}

impl SpriteSheet {
    pub const DEFAULT_FPS: f64 = 12.0;

    /// Frames in the sheet: the declared count, clamped to what the grid can
    /// actually hold, and never zero — a malformed sheet still has to render
    /// something rather than divide by zero.
    pub fn frames(&self) -> u32 {
        let capacity = self.columns.max(1).saturating_mul(self.rows.max(1));
        self.frame_count.unwrap_or(capacity).clamp(1, capacity)
    }

    /// Seconds for one full cycle.
    pub fn cycle_duration(&self) -> f64 {
        match self.durations() {
            Some(durations) => durations.iter().sum(),
            None => self.frames() as f64 / self.effective_fps(),
        }
    }

    pub fn effective_fps(&self) -> f64 {
        match self.fps {
            Some(fps) if fps.is_finite() && fps > 0.0 => fps,
            _ => Self::DEFAULT_FPS,
        }
    }

    /// Per-frame durations, only when they are usable: right length, all
    /// finite and positive, summing to something. A half-written array is
    /// worse than none, so it is ignored rather than partially honoured.
    fn durations(&self) -> Option<&[f64]> {
        let durations = self.frame_durations.as_deref()?;
        if durations.len() != self.frames() as usize {
            return None;
        }
        if durations.iter().any(|d| !d.is_finite() || *d <= 0.0) {
            return None;
        }
        Some(durations)
    }

    /// The frame showing at `elapsed` seconds into the animation, looping.
    /// Negative time reads as the first frame rather than wrapping backwards.
    pub fn frame_at(&self, elapsed: f64) -> u32 {
        let frames = self.frames();
        if frames <= 1 || !elapsed.is_finite() || elapsed <= 0.0 {
            return 0;
        }
        match self.durations() {
            Some(durations) => {
                let cycle: f64 = durations.iter().sum();
                let mut remaining = elapsed % cycle;
                for (index, duration) in durations.iter().enumerate() {
                    if remaining < *duration {
                        return index as u32;
                    }
                    remaining -= duration;
                }
                frames - 1
            }
            None => {
                let index = (elapsed * self.effective_fps()).floor();
                // The modulo is taken on the FRAME index, not the time: at
                // 12fps a layer 3600s in is frame 43200, which stays exact in
                // f64 where `elapsed % cycle` would have drifted by then.
                let wrapped = index.rem_euclid(frames as f64);
                wrapped as u32
            }
        }
    }

    /// The part of the sheet frame `index` occupies, as `[u, v, w, h]` in
    /// 0…1 — what the compositor's `uv_rect` takes.
    pub fn uv_rect(&self, index: u32) -> [f64; 4] {
        let columns = self.columns.max(1);
        let rows = self.rows.max(1);
        let index = index.min(self.frames().saturating_sub(1));
        let (w, h) = (1.0 / columns as f64, 1.0 / rows as f64);
        let column = index % columns;
        let row = (index / columns).min(rows - 1);
        [column as f64 * w, row as f64 * h, w, h]
    }
}

/// A path a layer follows between two keyframes — its SHAPE, not its place.
///
/// The endpoints stay whatever the keyframes already say: the path's start is
/// fitted onto the previous keyframe's position and its end onto this one's,
/// which absorbs the path's own scale, rotation and place on the canvas. So
/// one curve is a swoop for any pair of keyframes, at any distance or angle,
/// and removing it leaves a straight line — exactly today's behaviour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MotionPath {
    /// The `path` resource to follow. Empty when the route is `points`;
    /// always written, so a reader that requires it still reads the key.
    #[serde(rename = "pathResourceID", default)]
    pub path_resource_id: String,
    /// The route itself, inline (issue #43): `[x, y]` points in any units
    /// — a footprint trail, a zigzag — fitted like a path resource's
    /// stroke, its first point onto where the move starts and its last onto
    /// where it ends. Wins over `pathResourceID`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub points: Option<Vec<[f64; 2]>>,
    /// Mirror the curve across the straight line between the keyframes, for
    /// when the arc bulges the wrong way and redrawing it is a chore.
    #[serde(default, skip_serializing_if = "is_none")]
    pub flipped: Option<bool>,
    /// Which stretch of the path to use, as fractions of its length. Absent
    /// is the whole of it (0 → 1).
    ///
    /// Two numbers instead of a pile of flags: `startAt` above `endAt` runs
    /// it backwards, a partial range trims a tail, and a closed path used
    /// from 0 to 0.5 is a half-circle arc rather than a degenerate loop. In
    /// the editor they are the two handles you drag along the drawn curve.
    #[serde(default, skip_serializing_if = "is_none")]
    pub start_at: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub end_at: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectLayer {
    pub id: String,
    pub name: String,
    pub sort_index: i64,
    pub kind: ProjectLayerKind,
    pub is_enabled: bool,
    #[schemars(with = "crate::musical::SecondsOrMusical")]
    pub start_time: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    #[schemars(with = "Option<crate::musical::SecondsOrMusical>")]
    pub duration: Option<f64>,
    /// Seconds of ramp from transparent at the layer's start, and to
    /// transparent at its end. Four opacity keyframes per fading layer was
    /// about 40% of every hand-written project, and they all said the same
    /// thing.
    ///
    /// An ENVELOPE: it multiplies whatever the opacity keyframes resolve to,
    /// so the two compose instead of one silently winning. A fade-out needs a
    /// known end, so it does nothing on a layer with no `duration` — that
    /// layer runs to the end of the project, which the layer itself cannot
    /// see.
    #[serde(default, skip_serializing_if = "is_none")]
    #[schemars(with = "Option<crate::musical::SecondsOrMusical>")]
    pub fade_in: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    #[schemars(with = "Option<crate::musical::SecondsOrMusical>")]
    pub fade_out: Option<f64>,
    /// How the layer enters and leaves, when a plain fade is not it.
    ///
    /// `fadeIn: 0.3` and `transitionIn: {"kind": "fade", "duration": 0.3}`
    /// say the same thing; the shorthand exists because that is what most
    /// layers want and it is one number instead of an object. When a layer
    /// carries both, this one wins and `promo validate` says so, rather than
    /// two fields quietly fighting.
    #[serde(default, skip_serializing_if = "is_none")]
    pub transition_in: Option<LayerTransition>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub transition_out: Option<LayerTransition>,
    /// This layer's own camera shutter. Absent means sharp — nothing
    /// inherits it, and a layer added tomorrow stays sharp until someone
    /// asks. Per LAYER by design: a composite never shared one exposure,
    /// and a caption that smears over sharp footage is the usual mistake,
    /// not the usual intent.
    #[serde(default, skip_serializing_if = "is_none")]
    pub motion_blur: Option<MotionBlur>,
    /// This layer's own colour grade — its pixels and nobody else's.
    /// Absent means untouched. The constants are the shorthand; the
    /// keyframe fields of the same names are the full form, and win
    /// per field when present.
    #[serde(default, skip_serializing_if = "is_none")]
    pub adjustments: Option<LayerAdjustments>,
    /// How this layer's pixels COMBINE with what is beneath them. Absent
    /// means source-over. A static attribute, deliberately not keyframed:
    /// there is nothing to interpolate between two blend functions —
    /// animate the layer's opacity or its grade instead.
    #[serde(default, skip_serializing_if = "is_none")]
    pub blend_mode: Option<BlendMode>,
    /// A chroma key on this layer's pixels (rung 22).
    #[serde(default, skip_serializing_if = "is_none")]
    pub chroma_key: Option<ChromaKey>,
    /// This layer's own image effects (rung 24): blur, glow, vignette,
    /// grain, sharpen. Constants; the keyframe fields of the same names
    /// win per field when present, like the grade.
    #[serde(default, skip_serializing_if = "is_none")]
    pub effects: Option<LayerEffects>,
    /// Follow the pointer of the recording this layer shows (rung 26).
    #[serde(default, skip_serializing_if = "is_none")]
    pub follow: Option<Follow>,
    /// Auto zoom's settings for this layer: what a re-plan reads. It renders
    /// nothing itself — the zooms are the ordinary viewport keyframes it
    /// wrote (each tagged `auto`).
    #[serde(default, skip_serializing_if = "is_none")]
    pub auto_zoom: Option<AutoZoom>,
    /// A stage (rung 30): every layer naming the same stage is drawn
    /// through ONE camera into ONE depth buffer — models turned in place,
    /// 2D layers as billboards at their keyframes' `depth` — and the
    /// picture rides the first member's (lowest sortIndex) own placement,
    /// opacity, transitions, masks and effects. The first member's
    /// `camera` and `light` are the stage's.
    #[serde(default, skip_serializing_if = "is_none")]
    pub stage: Option<String>,
    /// A STAGE LAYER's members (rung 33, `"kind": "stage"`): the bodies
    /// and pictures drawn through this layer's one camera into one depth
    /// buffer. The stage layer is what its parent sees — its placement,
    /// opacity, transitions and sort order are the stage's, and the
    /// `camera` and `light` on ITS keyframes are the stage's. Members keep
    /// the project clock and carry their own `depth`, `stageOffset` and
    /// turn (`camera` on a member is that member's own turn, as on any
    /// member that is not first). One depth: a member is never itself a
    /// stage and names no `stage`. A stage layer plays no resource of its
    /// own. Absent on every other kind. Renderers walk the flat form —
    /// see `ProjectMetadata::lowered`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub members: Option<Vec<ProjectLayer>>,
    /// What this stage's bodies stand on (rung 45), by name — one of
    /// [`Floor::NAMES`]: `none` (nothing, as before), `matte` (the key
    /// light's shadow and the darkening where a body touches), `satin`,
    /// `glossy`, `mirror` (the same, plus the stage mirrored in the
    /// floor, blurred less and less). The floor is the plane under the
    /// lowest body; what shows through it is whatever lies beneath the
    /// stage layer. Static: the light moves, the floor does not. On a
    /// stage layer — and, lowered, on the stage's first member.
    #[serde(default, skip_serializing_if = "is_none")]
    pub floor: Option<String>,
    /// The drawing whose ink is this layer's WINDOW: rasterized and
    /// stretched over the layer's rect, the layer only shows where the
    /// drawing has ink. Absent means the whole rect, as always. A static
    /// attribute (like `blend_mode`), and deliberately split from the
    /// keyframe `viewport`: the mask holds the window still on the canvas
    /// while the viewport pans and zooms the content behind it.
    /// A VIDEO here is a matte instead: a black-and-white clip of the
    /// content's own frame whose brightness keeps the content, read at the
    /// content's source time and through its crop — it rides the content.
    #[serde(default, skip_serializing_if = "is_none", rename = "maskResourceID")]
    pub mask_resource_id: Option<String>,
    /// Flips the mask: the ink becomes the hole instead of the window.
    #[serde(default, skip_serializing_if = "is_none")]
    pub mask_inverted: Option<bool>,
    #[serde(default, skip_serializing_if = "is_none", rename = "resourceID")]
    pub resource_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub image_filename: Option<String>,
    #[serde(default, skip_serializing_if = "is_none", rename = "imageCutID")]
    pub image_cut_id: Option<String>,
    /// Which named sub-range of the resource this layer plays. `None` plays
    /// the resource's own trim, which is what every existing project does.
    #[serde(default, skip_serializing_if = "is_none", rename = "mediaCutID")]
    pub media_cut_id: Option<String>,
    /// What happens once the layer outlives its source material. `None` holds
    /// the last frame, which is what every existing project does.
    #[serde(default, skip_serializing_if = "is_none")]
    pub beyond_end: Option<BeyondEnd>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub image_orientation: Option<ImageOrientation>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub image_border_color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub image_border_width: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub caption_text: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub caption_style: Option<SubtitleStyle>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub caption_voice_clip: Option<SubtitleVoiceClip>,
    /// While this layer sounds, every other sound is ducked (it never is).
    #[serde(default, skip_serializing_if = "is_none")]
    pub audio_focus: Option<bool>,
    /// How far an `audioFocus` layer ducks the others, in dB (negative).
    /// `None` is [`DEFAULT_DUCK_DB`]; clamped to `-60…0`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub duck_db: Option<f64>,
    /// Seconds an `audioFocus` layer's duck takes to fade in before it
    /// starts and out after it ends. `None` is [`DEFAULT_DUCK_RAMP`];
    /// clamped to `0…5`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub duck_ramp: Option<f64>,
    /// Duration derived by rule instead of stated outright. Like `timing`,
    /// the stored `duration` stays the resolved answer (and the floor, for
    /// `fitDependents`).
    #[serde(default, skip_serializing_if = "is_none", rename = "durationRule")]
    pub duration_rule: Option<DurationRule>,
    /// Timing derived from a neighbouring layer instead of stated outright.
    /// Authorable — documented in `schema.md`, guarded by `schema_doc_tests`.
    ///
    /// `start_time` and `duration` remain the resolved answer — every renderer
    /// keeps reading plain numbers, and this is only the rule that produced
    /// them. That split is deliberate: two renderers interpreting one spec
    /// differently is exactly how caption placement diverged.
    #[serde(default, skip_serializing_if = "is_none")]
    pub timing: Option<LayerTiming>,
    /// The layers whose start or end frees this layer's WAITING keyframes.
    ///
    /// A POOL, not a pairing: no keyframe is bound to a particular entry, and
    /// any release in the list frees the next keyframe still waiting. That is
    /// what lets the coupling live here instead of on every keyframe — and it
    /// is what makes deletion safe, since one fewer release is simply one
    /// fewer hold rather than a shift that mis-pairs everything after it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub releases: Vec<LayerRelease>,
    /// What this layer's musical time fields said before resolution put
    /// numbers there (`crate::musical`): the app form's side map, which a
    /// save folds back into the fields and never writes.
    #[serde(default, skip_serializing_if = "is_none")]
    pub time_specs: Option<crate::musical::TimeSpecs>,
    /// This layer's own beat clock, over the composition's.
    #[serde(default, skip_serializing_if = "is_none")]
    pub beat_clock: Option<crate::musical::BeatClock>,
    /// This layer's own speech clock, over the composition's.
    #[serde(default, skip_serializing_if = "is_none")]
    pub speech_clock: Option<crate::speech::SpeechClock>,
    /// Last while a span of a take is said: `startTime` and `duration`
    /// together (docs/SPEECH-SYNC.md §6.2).
    #[serde(default, skip_serializing_if = "is_none")]
    pub during: Option<crate::speech::During>,
    /// On a layer that plays a take: captions made from what it says, one
    /// per sentence or phrase, revealed on its words (§7.2).
    #[serde(default, skip_serializing_if = "is_none")]
    pub captions: Option<crate::speech::SpeechCaptions>,
    /// Start when another layer ends (by id), optionally offset.
    #[serde(default, skip_serializing_if = "is_none")]
    pub after: Option<crate::musical::After>,
    /// A punch on the beat grid, expanded into owned keyframes.
    #[serde(default, skip_serializing_if = "is_none")]
    pub pulse: Option<crate::musical::OneOrMany<crate::musical::Pulse>>,
    /// A shake on the beat grid, expanded into owned keyframes.
    #[serde(default, skip_serializing_if = "is_none")]
    pub shake: Option<crate::musical::OneOrMany<crate::musical::Shake>>,
    /// Set on a layer a beat generator made (`flash:<n>:<signature>`):
    /// regenerated on every load, never saved unless a person edited it.
    #[serde(default, skip_serializing_if = "is_none")]
    pub generated_by: Option<String>,
    /// Derived, the app form only (a save drops it): this caption's word
    /// arrivals when the reveal it shows is not its own — a caption
    /// resource's, or `compositionSettings.subtitleReveal` — synced to a
    /// take. The renderer reads it as that reveal's `unitTimes`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub reveal_times: Option<crate::speech::RevealTimes>,
    /// On a layer showing a drawing build: its anchors set by name, in
    /// layer-local seconds (core-private docs/DRAWING-BUILDS.md §2).
    #[serde(default, skip_serializing_if = "is_none")]
    pub anchors: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    #[serde(default)]
    pub keyframes: Vec<ProjectLayerKeyframe>,
    /// Unknown keys, preserved — see `ProjectMetadata::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Where a layer's start and end come from, when they come from its
/// neighbour.
///
/// Anchors point at an ADJACENT layer — the next-lower or next-higher
/// `sortIndex`, whatever kind it is. Reaching both ways matters because
/// z-order is fixed by what has to draw on top: a caption sits above its
/// clip, and without a forward anchor the relationship between them could
/// only be written from one side.
///
/// Only neighbours, though, and that is what keeps it cheap. Every dependency
/// joins adjacent layers, so a connected group of them is always a CONTIGUOUS
/// run — a UI can treat one as a group without storing a group. Cycles become
/// possible (two neighbours each waiting on the other) and are found while
/// resolving rather than prevented by the shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerTiming {
    /// Absent means the layer's own `start_time` stands.
    #[serde(default, skip_serializing_if = "is_none")]
    pub start: Option<TimingAnchor>,
    /// Absent means the layer's own `duration` stands. When present, duration
    /// is derived and whatever is stored is only a cache.
    #[serde(default, skip_serializing_if = "is_none")]
    pub end: Option<TimingAnchor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TimingAnchor {
    pub from: TimingReference,
    #[serde(default)]
    pub offset: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TimingReference {
    PreviousStart,
    PreviousEnd,
    NextStart,
    NextEnd,
    /// The nearest layer of the SAME KIND in that direction — what lets a
    /// slide chain to the previous slide across the narration between them,
    /// so no slide's start ever depends on how long a sound turned out.
    PreviousPeerStart,
    PreviousPeerEnd,
    NextPeerStart,
    NextPeerEnd,
}

/// How a layer's DURATION is derived, when it is a rule rather than a number.
///
/// The time-twin of `placement`: stored, never baked, resolved on every open.
/// `start_time`/`duration` remain the resolved answer — every renderer keeps
/// reading plain numbers, exactly as with anchors.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DurationRule {
    pub kind: DurationRuleKind,
    /// Seconds of air after whatever the rule fits. Absent means none.
    #[serde(default, skip_serializing_if = "is_none")]
    pub tail: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DurationRuleKind {
    /// Duration is the RESOURCE's content length — an audio layer that plays
    /// its file out, however long the file turns out to be. Falls back to
    /// the stored duration while the content's length is unknown (a speech
    /// draft not yet synthesized).
    FitContent,
    /// Duration is AT LEAST the stored number, extended so every layer whose
    /// START is anchored to this one finishes inside it, plus `tail`. The
    /// stored duration is the floor — "the slide stays N seconds or waits
    /// for its narration", as a rule instead of a policy.
    FitDependents,
}

/// An `audioFocus` layer's duck when it names no `duckDb`: the apps' long
/// standing amplitude factor 0.2, ≈ −14 dB.
pub const DEFAULT_DUCK_DB: f64 = -13.979_400_086_720_377;
/// An `audioFocus` layer's ramp when it names no `duckRamp`, in seconds.
pub const DEFAULT_DUCK_RAMP: f64 = 0.1;

impl ProjectLayer {
    /// The layer's answer to what it plays changing length from `old_len` to
    /// `new_len`: a layer that played all of it follows, one shortened by
    /// hand is only clamped if it now overruns. A layer on a cut plays the
    /// cut, not the resource, and one with a beyond-end policy is stretched
    /// on purpose.
    pub fn follow_length(&mut self, old_len: f64, new_len: f64) {
        if self.media_cut_id.is_some() || self.beyond_end.is_some() {
            return;
        }
        let current = self.duration.unwrap_or(old_len);
        if current >= old_len - 0.05 || current > new_len {
            self.duration = Some(new_len.max(0.1));
        }
    }

    pub fn is_audio_focused(&self) -> bool {
        self.audio_focus.unwrap_or(false)
    }

    /// The linear amplitude every other sound is multiplied by while this
    /// focused layer plays — `duckDb` as a factor, clamped to −60…0 dB.
    pub fn duck_factor(&self) -> f32 {
        match self.duck_db.filter(|d| d.is_finite()) {
            Some(db) => 10f64.powf(db.clamp(-60.0, 0.0) / 20.0) as f32,
            // Exactly the factor the apps have always used.
            None => 0.2,
        }
    }

    /// Seconds of fade into and out of this layer's duck, clamped to 0…5.
    pub fn duck_ramp_seconds(&self) -> f64 {
        self.duck_ramp
            .filter(|r| r.is_finite())
            .unwrap_or(DEFAULT_DUCK_RAMP)
            .clamp(0.0, 5.0)
    }
}

// ---------------------------------------------------------------------------
// Resources

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VideoTrimKeyframe {
    pub id: String,
    pub time: f64,
    pub is_included: bool,
    #[serde(default, skip_serializing_if = "is_none")]
    pub extended_pause_duration: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct VideoTrimRange {
    pub start: f64,
    pub end: f64,
}

impl VideoTrimRange {
    pub fn duration(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

/// The Mac editor's `extendBackgroundOverContent`: every background layer
/// lasts at least as long as the content above it.
pub fn extend_background_over_content(layers: &mut [ProjectLayer]) {
    let content_end = layers
        .iter()
        .filter(|l| l.kind != ProjectLayerKind::Background)
        .fold(0.1f64, |end, l| {
            end.max(l.start_time + l.duration.unwrap_or(0.0))
        });
    for layer in layers
        .iter_mut()
        .filter(|l| l.kind == ProjectLayerKind::Background)
    {
        layer.duration = Some(layer.duration.unwrap_or(0.0).max(content_end));
    }
}

/// Swift `videoTrimRanges()`.
pub fn video_trim_ranges(res: &ProjectResource) -> Vec<VideoTrimRange> {
    let end = res
        .duration
        .unwrap_or(0.0)
        .max(res.trim_end.unwrap_or(0.0))
        .max(0.0);
    if end <= 0.0 {
        return Vec::new();
    }

    let mut sorted: Vec<_> = res
        .trim_keyframes
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|k| k.time >= 0.0 && k.time <= end)
        .collect();
    sorted.sort_by(|a, b| {
        a.time
            .partial_cmp(&b.time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    if sorted.is_empty() {
        let start = res.trim_start.unwrap_or(0.0).max(0.0);
        let stop = if res.trim_end.unwrap_or(0.0) > 0.0 {
            res.trim_end.unwrap_or(end).min(end)
        } else {
            end
        };
        return if stop > start {
            vec![VideoTrimRange { start, end: stop }]
        } else {
            Vec::new()
        };
    }

    let mut ranges = Vec::new();
    let mut included = if sorted.first().map(|k| k.time) == Some(0.0) {
        sorted.first().map(|k| k.is_included).unwrap_or(true)
    } else {
        true
    };
    let mut cursor = 0.0_f64;

    for keyframe in &sorted {
        let t = keyframe.time.clamp(0.0, end);
        if included && t > cursor {
            ranges.push(VideoTrimRange {
                start: cursor,
                end: t,
            });
        }
        included = keyframe.is_included;
        cursor = t;
    }

    if included && end > cursor {
        ranges.push(VideoTrimRange { start: cursor, end });
    }

    ranges.retain(|r| r.end > r.start);
    ranges
}

/// A named sub-range of a video or audio resource.
///
/// The same idea as an image cut, in time rather than space: one recording
/// becomes several usable pieces without copying a file. A cut carries its own
/// trim — including the keyframed include/exclude ranges — so "the part where
/// the formula autocompletes" is a thing a layer can point at.
///
/// A cut's fields shadow the resource's. Nothing else changes: a layer that
/// names one is mapped through exactly the same code as a layer that does
/// not, because the cut is resolved into a resource before mapping sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MediaCut {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "is_none")]
    pub trim_start: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub trim_end: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub trim_keyframes: Option<Vec<VideoTrimKeyframe>>,
    /// Playback rate. 1.5 plays half again as fast, so the cut occupies
    /// two thirds of the timeline it otherwise would. `None` is 1.0.
    ///
    /// Audio is stretched with pitch preserved, so a narration line can be
    /// nudged to fit its beat without the voice changing — which beats
    /// re-synthesizing it, since TTS returns a different duration each time
    /// it is asked.
    #[serde(default, skip_serializing_if = "is_none")]
    pub speed: Option<f64>,
    /// Unknown keys, preserved — see `ProjectMetadata::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Mirrors `ProjectImageCut` custom decode: `filename` defaults to "", the
/// rect is re-normalized into the unit square.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectImageCut {
    pub id: String,
    pub rect: Rect,
    pub filename: String,
    pub created_at: f64,
    #[serde(skip_serializing_if = "is_none")]
    pub frame: Option<ResourceFrame>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectImageCutWire {
    id: String,
    rect: Rect,
    #[serde(default)]
    filename: Option<String>,
    created_at: f64,
    #[serde(default)]
    frame: Option<ResourceFrame>,
}

impl<'de> Deserialize<'de> for ProjectImageCut {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = ProjectImageCutWire::deserialize(d)?;
        Ok(ProjectImageCut {
            id: w.id,
            rect: w.rect.normalized_unit_rect(),
            filename: w.filename.unwrap_or_default(),
            created_at: w.created_at,
            frame: w.frame,
        })
    }
}

/// Mirrors `ResourceFrame`: every field decodes tolerantly to its default and
/// every field is always encoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct ResourceFrame {
    pub kind: ResourceFrameKind,
    pub border_color_hex: String,
    pub border_width: f64,
    pub corner_radius: f64,
    pub material: FrameMaterial,
    pub tilt_y: f64,
    pub tilt_x: f64,
    pub bezel_fraction: f64,
    pub depth_fraction: f64,
    /// Per-resource drop shadow, each field falling back to the
    /// composition's `video_shadow_*` default when `None` — the caption
    /// per-field-fallback rule. Radius and offset here are authored against
    /// the same 1080-wide reference as `border_width`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_color_hex: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_opacity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_radius: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shadow_offset: Option<[f64; 2]>,
}

impl Default for ResourceFrame {
    fn default() -> Self {
        ResourceFrame {
            kind: ResourceFrameKind::None,
            // The theme's `edge` role, matching the Swift default
            // (`ResourceFrame.borderColorHex`). A frame that states no
            // border colour takes the one the palette calls `edge`;
            // `resolve_color` turns it into digits at render.
            border_color_hex: "@edge".into(),
            border_width: 12.0,
            corner_radius: 0.0,
            material: FrameMaterial::SpaceBlack,
            tilt_y: 0.0,
            tilt_x: 0.0,
            bezel_fraction: 0.03,
            depth_fraction: 0.06,
            shadow_color_hex: None,
            shadow_opacity: None,
            shadow_radius: None,
            shadow_offset: None,
        }
    }
}

// Drawings ------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DrawingShape {
    pub id: String,
    pub kind: DrawingShapeKind,
    pub points: Vec<Point>,
    pub stroke_color_hex: String,
    pub stroke_width: f64,
    /// Swift `Float?`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub stroke_opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub fill_color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub fill_opacity: Option<f32>,
    pub arrow_start: bool,
    pub arrow_end: bool,
    #[serde(default, skip_serializing_if = "is_none")]
    pub even_odd_fill: Option<bool>,
    /// A `rect`'s corner radius in canvas px (rung 42); absent is square
    /// corners. Clamped to half the shorter side, so a big radius gives a
    /// pill rather than a knot.
    #[serde(default, skip_serializing_if = "is_none")]
    pub corner_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "is_none", rename = "groupID")]
    pub group_id: Option<String>,
}

/// Mirrors `DrawingDocument`: legacy `canvasSize` is ignored on decode and
/// never re-encoded.
#[derive(Debug, Clone, Default, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DrawingDocument {
    pub shapes: Vec<DrawingShape>,
    #[serde(skip_serializing_if = "is_none")]
    pub background_color_hex: Option<String>,
    /// A build's named moments, with their default times
    /// (`crate::build`). A layer showing the drawing may set any of them.
    #[serde(default, skip_serializing_if = "is_none")]
    pub anchors: Option<Vec<crate::build::DrawingAnchor>>,
    /// A build's steps: shapes arriving and leaving at anchors. Without
    /// them the drawing is a still picture.
    #[serde(default, skip_serializing_if = "is_none")]
    pub steps: Option<Vec<crate::build::DrawingStep>>,
    /// Seconds the finished build holds after its last step (default 1).
    #[serde(default, skip_serializing_if = "is_none")]
    pub hold: Option<f64>,
    /// Unknown keys, preserved.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DrawingDocumentWire {
    #[serde(default)]
    shapes: Option<Vec<DrawingShape>>,
    #[serde(default)]
    background_color_hex: Option<String>,
    #[serde(default)]
    anchors: Option<Vec<crate::build::DrawingAnchor>>,
    #[serde(default)]
    steps: Option<Vec<crate::build::DrawingStep>>,
    #[serde(default)]
    hold: Option<f64>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for DrawingDocument {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = DrawingDocumentWire::deserialize(d)?;
        let mut extra = w.extra;
        // Legacy, ignored on decode and never re-encoded.
        extra.remove("canvasSize");
        Ok(DrawingDocument {
            shapes: w.shapes.unwrap_or_default(),
            background_color_hex: w.background_color_hex,
            anchors: w.anchors,
            steps: w.steps,
            hold: w.hold,
            extra,
        })
    }
}

/// Mirrors `ProjectResource` including its decode-time migrations: legacy
/// What a BACKGROUND resource paints: a plain colour, a gradient (wins
/// over the colour), and optionally an image drawn per `fill`. A
/// background is scenery, not media — it never takes borders, corner
/// radius or shadows. Rung 16 rides on the KIND, not these fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct BackgroundStyle {
    pub fill: BackgroundFill,
    #[serde(skip_serializing_if = "is_none")]
    pub color_hex: Option<String>,
    #[serde(skip_serializing_if = "is_none")]
    pub gradient: Option<BackgroundGradient>,
    /// The tiling's starting point in UNIT canvas coordinates (the
    /// gradient precedent). The background layer's shift keyframes MOVE it
    /// — the eased position track scrolls the pattern.
    #[serde(skip_serializing_if = "is_none")]
    pub anchor: Option<[f64; 2]>,
    /// Tile size multiplier: 2 draws each tile twice as large. `None` is 1
    /// — the image's own pixel size. Tiled fill only.
    #[serde(skip_serializing_if = "is_none")]
    pub scale: Option<f64>,
}

impl Default for BackgroundStyle {
    fn default() -> Self {
        BackgroundStyle {
            fill: BackgroundFill::Stretch,
            color_hex: None,
            gradient: None,
            anchor: None,
            scale: None,
        }
    }
}

tolerant_enum!(
    BackgroundFill,
    Stretch,
    [(Stretch, "stretch"), (Fit, "fit"), (Tile, "tile"),]
);

// Not derivable: `BackgroundFill` is produced by `tolerant_enum!`, whose
// variants are emitted in a repetition, so `#[default]` cannot be attached to
// the fallback one. The impl says the same thing the macro's `$fallback`
// argument already says.
#[allow(clippy::derivable_impls)]
impl Default for BackgroundFill {
    fn default() -> Self {
        BackgroundFill::Stretch
    }
}

/// One layer's start or end, as something that frees a waiting keyframe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LayerRelease {
    /// The layer whose moment this is.
    pub layer_id: String,
    /// Which moment. Absent means its END, which is what "wait for the
    /// narration" means nearly every time.
    #[serde(default, skip_serializing_if = "is_none")]
    pub on: Option<ReleaseMoment>,
}

impl LayerRelease {
    pub fn moment(&self) -> ReleaseMoment {
        self.on.unwrap_or(ReleaseMoment::End)
    }
}

tolerant_enum!(ReleaseMoment, End, [(Start, "start"), (End, "end"),]);

/// A composition inside a composition — the document a COMPOSITION-kind
/// resource carries. Layers here are ordinary [`ProjectLayer`]s of every
/// kind and reference the PARENT project's resources by id: one media
/// folder, one library, one inventory. A nested layer may itself show a
/// composition resource; `nesting::problems` refuses a composition that
/// contains itself and a nesting deeper than [`nesting::MAX_DEPTH`].
/// Settings (typography, palette) are the parent's. The plate under the
/// nested layers is `backgroundColorHex`, or transparent when absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Composition {
    pub canvas_width: f64,
    pub canvas_height: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    pub background_color_hex: Option<String>,
    #[serde(default)]
    pub layers: Vec<ProjectLayer>,
    /// The composition's own beat clock — a nested composition never
    /// inherits its parent's, since it may be placed at several times.
    #[serde(default, skip_serializing_if = "is_none")]
    pub beat_clock: Option<crate::musical::BeatClock>,
    /// The composition's own speech clock, likewise.
    #[serde(default, skip_serializing_if = "is_none")]
    pub speech_clock: Option<crate::speech::SpeechClock>,
    /// Layers laid back to back (see `CompositionSettings::sequence`).
    #[serde(default, skip_serializing_if = "is_none")]
    pub sequence: Option<Vec<crate::musical::SequenceEntry>>,
    /// Flashes on the beat grid — parsed and kept; expanded from slice 6.
    #[serde(default, skip_serializing_if = "is_none")]
    pub flash: Option<crate::musical::OneOrMany<crate::musical::Flash>>,
}

/// `audioGain` (0…4) collapses into `volume` (0…1) when `volume` is absent,
/// and `disabledAudioTrackIndices` is deduped / filtered / sorted.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectResource {
    pub id: String,
    pub kind: ProjectResourceKind,
    pub filename: String,
    pub display_name: String,
    pub added_at: f64,
    #[serde(skip_serializing_if = "is_none")]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "is_none")]
    pub trim_start: Option<f64>,
    #[serde(skip_serializing_if = "is_none")]
    pub trim_end: Option<f64>,
    #[serde(skip_serializing_if = "is_none")]
    pub trim_keyframes: Option<Vec<VideoTrimKeyframe>>,
    #[serde(skip_serializing_if = "is_none")]
    pub caption_text: Option<String>,
    #[serde(skip_serializing_if = "is_none")]
    pub caption_style: Option<SubtitleStyle>,
    #[serde(skip_serializing_if = "is_none")]
    pub caption_voice_clip: Option<SubtitleVoiceClip>,
    #[serde(skip_serializing_if = "is_none")]
    pub drawing: Option<DrawingDocument>,
    /// A particle system (rung 36) — a resource of kind `particles`
    /// carries its recipe here, and a DRAWING layer plays it.
    #[serde(default, skip_serializing_if = "is_none")]
    pub particles: Option<ParticleRecipe>,
    /// Set on `path` resources, and only on them.
    #[serde(default, skip_serializing_if = "is_none")]
    pub path: Option<PathDocument>,
    /// A path resource's ROUTE in the stage (rung 40): points in stage
    /// radii, its own origin anywhere, for a `motionPath` on a stage
    /// member's keyframe or on a camera.
    #[serde(default, skip_serializing_if = "is_none")]
    pub route: Option<Route>,
    /// Present when an IMAGE is a sprite sheet: the same file, read as a grid
    /// of frames that cycle over the layer's local time.
    #[serde(default, skip_serializing_if = "is_none")]
    pub sprite: Option<SpriteSheet>,
    /// What a BACKGROUND-kind resource paints.
    #[serde(default, skip_serializing_if = "is_none")]
    pub background: Option<BackgroundStyle>,
    /// A PALETTE-kind resource's entries — the shape of
    /// `settings.palette`, which a selected palette materializes into.
    #[serde(default, skip_serializing_if = "is_none")]
    pub palette: Option<Vec<PaletteColor>>,
    /// A COMPOSITION-kind resource's document: its own canvas and clock,
    /// ordinary layers inside that reference THIS project's resources by
    /// id. Shown by a video-kind layer, whose trims, speed, loop and cuts
    /// run the composition's clock exactly as they run a clip's; the
    /// resource's `duration` is the composition's length and its
    /// `pixelWidth`/`pixelHeight` mirror the canvas so placement rules
    /// resolve without knowing the kind.
    #[serde(default, skip_serializing_if = "is_none")]
    pub composition: Option<Composition>,
    /// How the renderer samples this resource. `None` is smooth, which is
    /// right for photographs and screen captures and wrong for pixel art.
    #[serde(default, skip_serializing_if = "is_none")]
    pub sampling: Option<ResourceSampling>,
    pub image_cuts: Vec<ProjectImageCut>,
    /// Playback rate for the resource's own trim, as `MediaCut::speed` is for
    /// a cut. `None` is 1.0.
    #[serde(default, skip_serializing_if = "is_none")]
    pub speed: Option<f64>,
    /// Named sub-ranges of this video or audio. Empty for most resources.
    ///
    /// Always serialized, even when empty, because `imageCuts` is and the
    /// Swift↔Rust parity harness compares key sets exactly — one side quietly
    /// omitting a field is precisely what it exists to catch.
    #[serde(default)]
    pub media_cuts: Vec<MediaCut>,
    /// Swift `Float?` — legacy field, retained on the wire.
    #[serde(skip_serializing_if = "is_none")]
    pub audio_gain: Option<f32>,
    #[serde(skip_serializing_if = "is_none")]
    pub volume: Option<f32>,
    pub disabled_audio_track_indices: Vec<i64>,
    /// The resource's audio effect chain (rung 21), applied before the mix.
    #[serde(default, skip_serializing_if = "is_none")]
    pub audio_effects: Option<Vec<AudioEffect>>,
    #[serde(skip_serializing_if = "is_none")]
    pub video_natural_width: Option<f64>,
    #[serde(skip_serializing_if = "is_none")]
    pub video_natural_height: Option<f64>,
    /// The pointer's path while this was recorded (rung 26), for a layer's
    /// `follow` rule. Written by the recorder; absent for everything else.
    #[serde(default, skip_serializing_if = "is_none")]
    pub pointer: Option<PointerTrack>,
    /// Where the picture changed while this was recorded, measured once
    /// from the pixels (`promo-media`'s activity meter) so Auto zoom can
    /// re-plan without decoding again. Absent until measured.
    #[serde(default, skip_serializing_if = "is_none")]
    pub activity: Option<ActivityTrack>,
    /// A MODEL resource's material slots, by the names the file exports,
    /// each bound to a colour or a resource (rung 29). Slots left out
    /// keep the file's own material.
    #[serde(default, skip_serializing_if = "is_none")]
    pub materials: Option<std::collections::BTreeMap<String, MaterialBinding>>,
    /// A model's animation clips, written at import.
    #[serde(default, skip_serializing_if = "is_none")]
    pub clips: Option<Vec<ModelClip>>,
    /// Radius of the sphere round a model's geometry, in the file's
    /// units, written at import: what a camera `distance` is measured in
    /// and what placement sizes before any pixel exists.
    #[serde(default, skip_serializing_if = "is_none")]
    pub bounds_radius: Option<f64>,
    /// A GENERATED body (rung 34): the recipe the engine builds this model
    /// from at load, in place of `filename`. See `BodyRecipe`.
    #[serde(default, skip_serializing_if = "is_none")]
    pub recipe: Option<BodyRecipe>,
    /// Pixel size of an IMAGE resource, stamped at import. Placement intents
    /// resolve width/anchoring against it (videos use `videoNatural*`, a
    /// sprite divides by its grid). Optional — a hand-written project may
    /// omit it, and placement then assumes a square source, which
    /// `promo_validate` names.
    #[serde(skip_serializing_if = "is_none")]
    pub pixel_width: Option<f64>,
    #[serde(skip_serializing_if = "is_none")]
    pub pixel_height: Option<f64>,
    #[serde(skip_serializing_if = "is_none")]
    pub frame: Option<ResourceFrame>,
    #[serde(skip_serializing_if = "is_none")]
    pub looped: Option<bool>,
    /// A beat grid stated by hand on an audio resource: no detection.
    #[serde(skip_serializing_if = "is_none")]
    pub beat_grid: Option<crate::musical::BeatGrid>,
    /// The tempo the song's beat analysis is steered toward (a window
    /// around it, its half and double) — kept so every later measure, by
    /// any tool, hears the same tempo.
    #[serde(skip_serializing_if = "is_none")]
    pub bpm_hint: Option<f64>,
    /// Where the resource came from (tool, licence, prompt, cost).
    #[serde(skip_serializing_if = "is_none")]
    pub provenance: Option<crate::musical::Provenance>,
    /// What a recording says — an imported voice-over, or a video with a
    /// voice track — the script its words are timed against
    /// (docs/SPEECH-SYNC.md §1.3). A narration's `speech.text` wins over
    /// it: that is what the take was bought from.
    #[serde(skip_serializing_if = "is_none")]
    pub transcript: Option<String>,
    /// Set on a resource a beat generator made — see
    /// `ProjectLayer::generated_by`.
    #[serde(skip_serializing_if = "is_none")]
    pub generated_by: Option<String>,
    /// Unknown keys, preserved — see `ProjectMetadata::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectResourceWire {
    id: String,
    kind: ProjectResourceKind,
    filename: String,
    display_name: String,
    added_at: f64,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    trim_start: Option<f64>,
    #[serde(default)]
    trim_end: Option<f64>,
    #[serde(default)]
    trim_keyframes: Option<Vec<VideoTrimKeyframe>>,
    #[serde(default)]
    caption_text: Option<String>,
    #[serde(default)]
    caption_style: Option<SubtitleStyle>,
    #[serde(default)]
    background: Option<BackgroundStyle>,
    #[serde(default)]
    palette: Option<Vec<PaletteColor>>,
    #[serde(default)]
    composition: Option<Composition>,
    #[serde(default)]
    caption_voice_clip: Option<SubtitleVoiceClip>,
    #[serde(default)]
    drawing: Option<DrawingDocument>,
    #[serde(default)]
    particles: Option<ParticleRecipe>,
    route: Option<Route>,
    #[serde(default)]
    path: Option<PathDocument>,
    #[serde(default)]
    sprite: Option<SpriteSheet>,
    #[serde(default)]
    sampling: Option<ResourceSampling>,
    #[serde(default)]
    image_cuts: Option<Vec<ProjectImageCut>>,
    #[serde(default)]
    media_cuts: Option<Vec<MediaCut>>,
    #[serde(default)]
    speed: Option<f64>,
    #[serde(default)]
    audio_gain: Option<f32>,
    #[serde(default)]
    volume: Option<f32>,
    #[serde(default)]
    disabled_audio_track_indices: Option<Vec<i64>>,
    #[serde(default)]
    audio_effects: Option<Vec<AudioEffect>>,
    #[serde(default)]
    video_natural_width: Option<f64>,
    #[serde(default)]
    pixel_width: Option<f64>,
    #[serde(default)]
    pixel_height: Option<f64>,
    #[serde(default)]
    video_natural_height: Option<f64>,
    #[serde(default)]
    pointer: Option<PointerTrack>,
    #[serde(default)]
    activity: Option<ActivityTrack>,
    #[serde(default)]
    materials: Option<std::collections::BTreeMap<String, MaterialBinding>>,
    #[serde(default)]
    clips: Option<Vec<ModelClip>>,
    #[serde(default)]
    bounds_radius: Option<f64>,
    #[serde(default)]
    recipe: Option<BodyRecipe>,
    #[serde(default)]
    frame: Option<ResourceFrame>,
    #[serde(default)]
    looped: Option<bool>,
    #[serde(default)]
    beat_grid: Option<crate::musical::BeatGrid>,
    #[serde(default)]
    bpm_hint: Option<f64>,
    #[serde(default)]
    provenance: Option<crate::musical::Provenance>,
    #[serde(default)]
    transcript: Option<String>,
    #[serde(default)]
    generated_by: Option<String>,
    /// Unknown keys captured on decode; the conversion below carries them
    /// into the model so encode preserves them.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl ProjectResource {
    /// An image resource that exists only to carry a pixel size — what a
    /// renderer hands a placement rule for a picture it drew itself and
    /// that no stored resource describes (a stage layer's picture, rung
    /// 33). Never written to a document.
    pub fn stand_in_picture(id: &str, width: f64, height: f64) -> ProjectResource {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": "image", "filename": "", "displayName": "stand-in",
            "addedAt": 0, "pixelWidth": width, "pixelHeight": height
        }))
        .expect("a stand-in picture is a well-formed resource")
    }
}

impl<'de> Deserialize<'de> for ProjectResource {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let w = ProjectResourceWire::deserialize(d)?;
        let volume = w.volume.or_else(|| w.audio_gain.map(|g| g.clamp(0.0, 1.0)));
        let mut indices: Vec<i64> = w
            .disabled_audio_track_indices
            .unwrap_or_default()
            .into_iter()
            .filter(|&i| i >= 0)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        Ok(ProjectResource {
            id: w.id,
            kind: w.kind,
            background: w.background,
            palette: w.palette,
            composition: w.composition,
            media_cuts: w.media_cuts.unwrap_or_default(),
            speed: w.speed,
            filename: w.filename,
            display_name: w.display_name,
            added_at: w.added_at,
            duration: w.duration,
            trim_start: w.trim_start,
            trim_end: w.trim_end,
            trim_keyframes: w.trim_keyframes,
            caption_text: w.caption_text,
            caption_style: w.caption_style,
            caption_voice_clip: w.caption_voice_clip,
            drawing: w.drawing,
            particles: w.particles,
            route: w.route,
            path: w.path,
            sprite: w.sprite,
            sampling: w.sampling,
            image_cuts: w.image_cuts.unwrap_or_default(),
            audio_gain: w.audio_gain,
            volume,
            disabled_audio_track_indices: indices,
            audio_effects: w.audio_effects,
            video_natural_width: w.video_natural_width,
            pixel_width: w.pixel_width,
            pixel_height: w.pixel_height,
            video_natural_height: w.video_natural_height,
            pointer: w.pointer,
            activity: w.activity,
            materials: w.materials,
            recipe: w.recipe,
            clips: w.clips,
            bounds_radius: w.bounds_radius,
            frame: w.frame,
            looped: w.looped,
            beat_grid: w.beat_grid,
            bpm_hint: w.bpm_hint,
            provenance: w.provenance,
            transcript: w.transcript,
            generated_by: w.generated_by,
            extra: w.extra,
        })
    }
}

impl ProjectResource {
    pub fn is_looped(&self) -> bool {
        self.looped.unwrap_or(false)
    }

    /// Resolved playback volume in 0…1 (Swift `effectiveVolume`).
    pub fn effective_volume(&self) -> f32 {
        self.volume.unwrap_or(1.0).clamp(0.0, 1.0)
    }
}

// ---------------------------------------------------------------------------
// Palette + exports + top level

/// A colour with a name, so a project can say a thing ONCE.
///
/// Ten hand-authored templates carried 106 colour values between them, 40 of
/// them distinct, spread across gradient stops, borders, caption styles and
/// background keyframes. Re-skinning one meant finding every occurrence.
/// A palette entry is the indirection that turns that into a single edit.
///
/// An ENTRY is deliberately not a resource: resources are things a LAYER
/// points at by id and that mostly have files, while a colour is referenced
/// by fields all over the document, and giving six characters of hex a UUID
/// and a row next to the videos would be noise. The SET is a resource —
/// `ProjectResourceKind::Palette`, which is how a whole theme is shared and
/// swapped — but that is a different object at a different grain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaletteColor {
    /// Referenced as `@name`. Matched case-insensitively, because a person
    /// typing `@Accent` after naming it `accent` means the same colour.
    pub name: String,
    pub color_hex: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectExport {
    pub id: String,
    pub kind: ProjectExportKind,
    pub created_at: f64,
    pub filenames: Vec<String>,
    /// Whether the free-tier watermark was baked into these files (Swift
    /// `ProjectExport.watermarked`; absent on records from before the field).
    #[serde(default, skip_serializing_if = "is_none")]
    pub watermarked: Option<bool>,
    /// The language these files show (`crate::localized`); absent for the
    /// source of a project that lists none.
    #[serde(default, skip_serializing_if = "is_none")]
    pub language: Option<String>,
    /// Unknown keys, preserved — see `ProjectMetadata::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// Top-level `metadata.json` (Swift `ProjectMetadata`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectMetadata {
    pub id: String,
    pub name: String,
    pub created_at: f64,
    pub subtitles: Vec<SubtitleEntry>,
    pub trim_start: f64,
    pub trim_end: f64,
    #[serde(default, skip_serializing_if = "is_none")]
    pub trim_keyframes: Option<Vec<VideoTrimKeyframe>>,
    pub video_duration: f64,
    pub composition_settings: CompositionSettings,
    #[serde(default, skip_serializing_if = "is_none")]
    pub layers: Option<Vec<ProjectLayer>>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub resources: Option<Vec<ProjectResource>>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub exports: Option<Vec<ProjectExport>>,
    /// Markers and chapters on the output timeline (rung 20).
    #[serde(default, skip_serializing_if = "is_none")]
    pub markers: Option<Vec<Marker>>,
    #[serde(default, skip_serializing_if = "is_none")]
    pub updated_at: Option<f64>,
    pub state: String,
    /// Format version the writer produced. Absent means 1 — the era before
    /// the field existed.
    #[serde(default, skip_serializing_if = "is_none")]
    pub format_version: Option<i64>,
    /// Oldest reader allowed to open this file for WRITING. A reader below
    /// this must refuse or open read-only: the Swift twin's Codable drops
    /// fields it does not know, so saving from an old binary silently
    /// destroys newer features — that is the data loss this gates.
    #[serde(default, skip_serializing_if = "is_none")]
    pub min_reader_version: Option<i64>,
    /// Every key this version does not model, preserved through the round
    /// trip. Tolerant-read PLUS lossy-write is how a project loses data to
    /// an older writer; with this bag the Rust side is lossless, and can be
    /// the single writer once the editor migration completes.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl ProjectResource {
    /// A resource with nothing but its kind decided — the defaults a file
    /// gets when it is adopted from `Resources/` without an entry. Fields the
    /// app fills in on demand (duration, natural size) stay `None`: absent
    /// means "not measured yet", which the render paths already handle.
    pub fn placeholder(kind: ProjectResourceKind) -> Self {
        ProjectResource {
            background: None,
            palette: None,
            composition: None,
            id: String::new(),
            kind,
            media_cuts: Vec::new(),
            speed: None,
            filename: String::new(),
            display_name: String::new(),
            added_at: 0.0,
            duration: None,
            trim_start: None,
            trim_end: None,
            trim_keyframes: None,
            caption_text: None,
            caption_style: None,
            caption_voice_clip: None,
            drawing: None,
            path: None,
            sprite: None,
            sampling: None,
            image_cuts: Vec::new(),
            audio_gain: None,
            volume: None,
            disabled_audio_track_indices: Vec::new(),
            audio_effects: None,
            video_natural_width: None,
            pixel_width: None,
            pixel_height: None,
            video_natural_height: None,
            pointer: None,
            activity: None,
            materials: None,
            recipe: None,
            particles: None,
            route: None,
            clips: None,
            bounds_radius: None,
            frame: None,
            looped: None,
            beat_grid: None,
            bpm_hint: None,
            provenance: None,
            transcript: None,
            generated_by: None,
            extra: Default::default(),
        }
    }
}

/// Stage layers (rung 33) expanded into the flat form the renderers walk.
fn lower_layers(layers: &[ProjectLayer]) -> Vec<ProjectLayer> {
    if !layers.iter().any(|l| l.kind == ProjectLayerKind::Stage) {
        return layers.to_vec();
    }
    let mut ordered: Vec<&ProjectLayer> = layers.iter().collect();
    ordered.sort_by_key(|l| l.sort_index);
    let mut out = Vec::with_capacity(layers.len());
    let mut next = 0i64;
    for layer in ordered {
        if layer.kind != ProjectLayerKind::Stage {
            let mut plain = layer.clone();
            plain.sort_index = next;
            next += 1;
            out.push(plain);
            continue;
        }
        // The stage layer becomes the stage's FIRST member: a model-kind
        // layer with no resource, drawing nothing of its own, carrying the
        // placement, opacity, transitions, camera and light. Its id names
        // the stage, so two stage layers never share one.
        let stage = layer.id.clone();
        let mut owner = layer.clone();
        owner.kind = ProjectLayerKind::Model;
        owner.resource_id = None;
        owner.members = None;
        owner.stage = Some(stage.clone());
        owner.sort_index = next;
        next += 1;
        out.push(owner);
        let mut members = layer.members.clone().unwrap_or_default();
        members.sort_by_key(|m| m.sort_index);
        for mut member in members {
            member.stage = Some(stage.clone());
            member.members = None;
            member.sort_index = next;
            next += 1;
            out.push(member);
        }
    }
    out
}

/// A UUID-shaped id derived from another — for the layer and keyframes a
/// lift must mint (the member half of a flat stage's first member). Stable:
/// the same input gives the same id, so lifting twice never diverges, and
/// the app decodes it as a UUID like any other.
fn derived_id(base: &str, tag: &str) -> String {
    fn fnv(seed: u64, text: &str) -> u64 {
        let mut h = seed;
        for b in text.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }
    let a = fnv(0xcbf2_9ce4_8422_2325, &format!("{base}\u{1f}{tag}"));
    let b = fnv(0x8422_2325_cbf2_9ce4, &format!("{tag}\u{1f}{base}"));
    let hex = format!("{a:016X}{b:016X}");
    format!(
        "{}-{}-4{}-8{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..32]
    )
}

/// Flat stages (rung 30: members sharing a `stage` name, the first by sort
/// order owning the picture) gathered into stage LAYERS (rung 33).
fn lift_layers(layers: &[ProjectLayer]) -> Vec<ProjectLayer> {
    let is_flat_member = |l: &ProjectLayer| l.stage.is_some() && l.kind != ProjectLayerKind::Stage;
    if !layers.iter().any(is_flat_member) {
        return layers.to_vec();
    }
    let mut out: Vec<ProjectLayer> = Vec::with_capacity(layers.len());
    let mut lifted: Vec<String> = Vec::new();
    for layer in layers {
        let Some(name) = layer.stage.as_deref().filter(|_| is_flat_member(layer)) else {
            out.push(layer.clone());
            continue;
        };
        if lifted.iter().any(|n| n == name) {
            continue;
        }
        lifted.push(name.to_string());
        let mut members: Vec<&ProjectLayer> = layers
            .iter()
            .filter(|l| l.stage.as_deref() == Some(name) && is_flat_member(l))
            .collect();
        members.sort_by_key(|l| l.sort_index);
        let first = members[0];

        // The stage layer: the first member's layer-ness — timing, fades,
        // transitions, masks, effects, and the camera, light and placement
        // on its keyframes — under the stage's name and the first member's
        // id, so anything that named that layer still names the stage.
        let mut stage = first.clone();
        stage.kind = ProjectLayerKind::Stage;
        stage.name = name.to_string();
        stage.stage = None;
        stage.resource_id = None;
        stage.image_filename = None;
        stage.image_cut_id = None;
        stage.media_cut_id = None;
        stage.beyond_end = None;
        stage.image_orientation = None;
        stage.image_border_color_hex = None;
        stage.image_border_width = None;
        stage.caption_text = None;
        stage.caption_style = None;
        stage.caption_voice_clip = None;
        stage.audio_focus = None;
        stage.duck_db = None;
        stage.duck_ramp = None;
        stage.keyframes = first
            .keyframes
            .iter()
            .cloned()
            .map(|mut k| {
                k.depth = None;
                k.stage_offset = None;
                k.clip = None;
                k
            })
            .collect();

        // The first member, as a member: its body and its place in the
        // world, nothing of the picture's — a derived id, since the stage
        // kept the original.
        let mut head = first.clone();
        head.id = derived_id(&first.id, "member");
        head.stage = None;
        head.members = None;
        head.fade_in = None;
        head.fade_out = None;
        head.transition_in = None;
        head.transition_out = None;
        head.motion_blur = None;
        head.adjustments = None;
        head.blend_mode = None;
        head.chroma_key = None;
        head.effects = None;
        head.follow = None;
        head.mask_resource_id = None;
        head.mask_inverted = None;
        head.floor = None;
        head.duration_rule = None;
        head.timing = None;
        head.releases = Vec::new();
        head.keyframes = first
            .keyframes
            .iter()
            // A member keyframe is anything that places, poses, routes or
            // paces it: `motionPath` is its ROUTE (rung 40) and `progress`
            // drives a morph (rung 39), so neither may be filtered out here.
            .filter(|k| {
                k.depth.is_some()
                    || k.stage_offset.is_some()
                    || k.clip.is_some()
                    || k.progress.is_some()
                    || k.motion_path.is_some()
            })
            .map(|k| {
                let mut m = k.clone();
                m.id = derived_id(&k.id, "member");
                m.zoom = None;
                m.font_size = None;
                m.vertical_shift = None;
                m.horizontal_shift = None;
                m.color_hex = None;
                m.resource_id = None;
                m.transition = None;
                m.gradient = None;
                m.gain = None;
                m.rotation = None;
                m.tilt_x = None;
                m.tilt_y = None;
                m.camera = None;
                m.light = None;
                m.opacity = None;
                m.shutter = None;
                m.saturation = None;
                m.contrast = None;
                m.brightness = None;
                m.tint_amount = None;
                m.blur = None;
                m.glow = None;
                m.vignette = None;
                m.mask_offset_x = None;
                m.mask_offset_y = None;
                m.mask_zoom = None;
                m.mask_zoom_y = None;
                m.mask_rotation = None;
                // NOT `motion_path`: on a stage member that is its route
                // through the stage (rung 40), not a canvas path.
                m.viewport = None;
                m.placement = None;
                m
            })
            .collect();

        // A LOWERED stage's first row is the stage itself — a model-kind
        // row with no resource — not a body: lifting it back yields the
        // members alone, so lower → edit → lift is a round trip.
        let synthetic = first.kind == ProjectLayerKind::Model && first.resource_id.is_none();
        let mut inner: Vec<ProjectLayer> = if synthetic { Vec::new() } else { vec![head] };
        for member in members.iter().skip(1) {
            let mut m = (*member).clone();
            m.stage = None;
            m.members = None;
            inner.push(m);
        }
        stage.members = Some(inner);
        out.push(stage);
    }
    out
}

impl ProjectMetadata {
    /// The document with every FLAT stage (rung 30: members sharing a
    /// `stage` name, the first by sort order owning the picture) gathered
    /// into a stage LAYER (rung 33): the first member's timing, fades,
    /// transitions, masks, effects, camera, light and placement become the
    /// stage layer's, under the stage's name and that member's id; the
    /// member itself follows inside with only its body, `depth`,
    /// `stageOffset` and clip, under a derived id; the other members follow
    /// unchanged. Stages inside composition documents are lifted the same
    /// way. A document with no flat stage comes back unchanged — so the
    /// lift is the canonical form: read the flat form forever, write it no
    /// more. `lifted().lowered()` draws what the flat document drew.
    pub fn lifted(&self) -> ProjectMetadata {
        let mut out = self.clone();
        if let Some(layers) = out.layers.as_mut() {
            *layers = lift_layers(layers);
        }
        if let Some(resources) = out.resources.as_mut() {
            for resource in resources.iter_mut() {
                if let Some(composition) = resource.composition.as_mut() {
                    composition.layers = lift_layers(&composition.layers);
                }
            }
        }
        out
    }

    /// The document with every STAGE LAYER (rung 33) expanded into the
    /// flat form the renderers walk: the stage layer itself becomes the
    /// stage's first member — a model-kind layer with no resource that
    /// draws nothing of its own but carries the placement, opacity,
    /// transitions, camera and light — and its members follow it, each
    /// naming the stage by the layer's id. Sort indices are renumbered so
    /// z-order is kept and members sit right behind their stage; the
    /// members' own `camera` stays their own turn, as for any member that
    /// is not first. Stage layers inside composition documents are lowered
    /// the same way. A document with no stage layer comes back unchanged.
    pub fn lowered(&self) -> ProjectMetadata {
        let mut out = self.clone();
        if let Some(layers) = out.layers.as_mut() {
            *layers = lower_layers(layers);
        }
        if let Some(resources) = out.resources.as_mut() {
            for resource in resources.iter_mut() {
                if let Some(composition) = resource.composition.as_mut() {
                    composition.layers = lower_layers(&composition.layers);
                }
            }
        }
        out
    }
}

impl ProjectMetadata {
    /// The oldest reader that may open this project FOR WRITING.
    ///
    /// Per file, not per binary: a project using none of these features is
    /// still a version-1 document, and stamping every save with the current
    /// version would lock projects out of the previous release over a feature
    /// they do not use. A version is claimed only for a change an older
    /// reader would DESTROY by saving — a field it drops on the way through —
    /// not for one it merely ignores while rendering.
    ///
    /// 9 transitions — a layer's own entry and exit, and the one at a
    /// resource swap (dropped, they all become cuts),
    /// 8 layer fades (an older reader drops `fadeIn`/`fadeOut` on save and
    /// the ramp is simply gone),
    /// 7 placement (a rule an older reader replaces with zoom 1 in a corner),
    /// 6 keyframe viewport (drops the window, un-zooming the edit),
    /// 5 keyframe resource swap (turns a sequence back into one still),
    /// 4 background gradient (falls back to the flat colour, then drops it),
    /// 3 sprite sheets (draws the whole sheet as one still, then drops the
    /// sprite fields), 2 motion paths (`path` is a resource KIND and kinds
    /// decode strictly, so an older binary cannot open the file at all).
    ///
    /// The twin of `ProjectStore.minimumReaderVersion(for:)` in the app, so a
    /// project written from the CLI carries the same stamp as one saved from
    /// the editor; `a_project_is_stamped_by_what_it_uses` walks the same
    /// ladder the Swift tests do.
    pub fn minimum_reader_version(&self) -> i64 {
        let layers = self.layers.as_deref().unwrap_or(&[]);
        let resources = self.resources.as_deref().unwrap_or(&[]);
        let any_keyframe = |pick: fn(&ProjectLayerKeyframe) -> bool| {
            layers.iter().any(|l| l.keyframes.iter().any(pick))
        };

        // 49 is musical time (`crate::musical`): an older reader decodes a
        // time field as a number and cannot open a file with `{"beats": 4}`
        // there — and `sequence`, `after` and the beat generators derive
        // numbers an older writer would edit around and contradict. Only a
        // musical value a save KEEPS counts: one a person edited to seconds
        // folds flat.
        // 50 is speech time (`crate::speech`): `{"word": 12}` in a time field
        // is refused by a 49 reader's musical decode, and `during` derives
        // numbers an older writer would edit around.
        // 51 is the vector resource (`crate::vector`): a strict kind, so a
        // reader before it cannot open the file at all.
        if crate::vector::carries_vector(self) {
            return crate::vector::VECTOR_READER;
        }
        if crate::speech::needs_speech_reader(self) {
            return crate::speech::SPEECH_READER;
        }
        if crate::musical::needs_musical_reader(self) {
            return crate::musical::MUSICAL_READER;
        }

        // 48 is the lossless reader (`crate::LOSSLESS_READER`): from it
        // every writer keeps what it does not read, so a field added from
        // here that an older reader may simply ignore returns 48 in this
        // ladder rather than a number of its own. Nothing this build knows
        // needs it — a file is stamped 48 only for content a newer build
        // wrote that this one carries (`unread::floor_stamp`).
        //
        // 47 is the consumer's transport — a seek or a pause on a keyframe
        // — and a swap on a VIDEO layer to a composition, the takeover.
        // An older reader drops the fields on save and the material runs
        // on, or ignores the swap and never switches: a different film.
        let all = crate::nesting::all_layers(self);
        if all.iter().any(|l| {
            l.auto_zoom.is_some()
                || l.anchors.is_some()
                || l.duck_db.is_some()
                || l.duck_ramp.is_some()
                || l.keyframes.iter().any(|k| k.needs_rung_48())
        }) || resources.iter().any(|r| {
            r.activity.is_some()
                // A drawing build: a pre-48 writer's drawing kept only its
                // shapes, so it would save the build away.
                || r.drawing.as_ref().is_some_and(|d| {
                    d.anchors.is_some() || d.steps.is_some() || d.hold.is_some()
                })
                || r.particles.as_ref().is_some_and(|p| p.preset.is_some())
                || r.caption_style
                    .as_ref()
                    .is_some_and(SubtitleStyle::needs_rung_48)
        }) || all.iter().any(|l| {
            l.caption_style
                .as_ref()
                .is_some_and(SubtitleStyle::needs_rung_48)
        }) || crate::musical::carries_ignorable_beat_fields(self)
            || crate::localized::carries_languages(self)
            || crate::speech::carries_ignorable_speech_fields(self)
            || crate::midi::carries_midi(self)
        {
            return crate::LOSSLESS_READER;
        }
        if all
            .iter()
            .any(|l| l.keyframes.iter().any(|k| k.needs_rung_47()))
        {
            return 47;
        }
        // A picture layer swapping across kinds — a video layer to a
        // composition (the takeover), a clip or a still; an image layer to a
        // clip or a composition — is one an older reader ignores: it never
        // switches. Stamped with the takeover's rung, which every reader
        // that draws these swaps also reads.
        if all.iter().any(|l| {
            matches!(l.kind, ProjectLayerKind::Video | ProjectLayerKind::Image)
                && l.keyframes.iter().any(|k| {
                    k.resource_id.as_deref().is_some_and(|id| {
                        resources.iter().any(|r| {
                            r.id == id
                                && match l.kind {
                                    ProjectLayerKind::Video => matches!(
                                        r.kind,
                                        ProjectResourceKind::Composition
                                            | ProjectResourceKind::Video
                                            | ProjectResourceKind::Image
                                    ),
                                    _ => matches!(
                                        r.kind,
                                        ProjectResourceKind::Composition
                                            | ProjectResourceKind::Video
                                    ),
                                }
                        })
                    })
                })
        }) {
            return 47;
        }

        // 46 is a PICTURE of the world as the environment. An older
        // reader drops `resourceID` on save and the bodies mirror the
        // preset, or the synthetic sky, instead: a different picture.
        if self
            .composition_settings
            .environment
            .as_ref()
            .is_some_and(|e| e.needs_rung_46())
        {
            return 46;
        }

        // 45 is a FLOOR word on a stage — what the bodies stand on: a
        // shadow, a contact, a mirror. An older reader drops the key on
        // save and the bodies float again, silently.
        if crate::nesting::all_layers(self)
            .iter()
            .any(|l| l.floor.is_some())
        {
            return 45;
        }

        // 44 is a finish WORD on a slot — what a surface is, named. An
        // older reader drops the key on save and the body goes back to
        // the file's own numbers: chrome turns to grey plastic, silently.
        let worded = resources.iter().any(|r| {
            r.kind == ProjectResourceKind::Model
                && r.materials
                    .iter()
                    .flat_map(|m| m.values())
                    .any(|b| b.needs_rung_44())
        });
        if worded {
            return 44;
        }

        // 43 is a composition on a slot — a screen that plays a document.
        // An older reader binds nothing there and shows the file's own
        // screen: the reel is gone, silently.
        let reel = resources.iter().any(|r| {
            r.kind == ProjectResourceKind::Model
                && r.materials
                    .iter()
                    .flat_map(|m| m.values())
                    .filter_map(|b| b.resource_id())
                    .any(|id| {
                        resources
                            .iter()
                            .any(|c| c.id == id && c.kind == ProjectResourceKind::Composition)
                    })
        });
        if reel {
            return 43;
        }

        // 42 is type a designer would ask for and a rectangle: letter
        // spacing, a weight beyond bold, a line height, and a `rect` shape
        // with its corner radius. An older reader drops each of them, and
        // the caption or the plate it draws is a different picture.
        let styles = crate::nesting::all_layers(self)
            .iter()
            .filter_map(|l| l.caption_style.as_ref())
            .chain(resources.iter().filter_map(|r| r.caption_style.as_ref()))
            .any(|s| s.tracking.is_some() || s.weight.is_some() || s.line_height.is_some());
        let rects = resources.iter().any(|r| {
            r.drawing
                .iter()
                .flat_map(|d| d.shapes.iter())
                .any(|s| s.kind == DrawingShapeKind::Rect || s.corner_radius.is_some())
        });
        if styles || rects {
            return 42;
        }

        // 41 is `smooth` easing. Every other curve merely LOOKS different in
        // an older reader; smooth is the one such a reader rewrites to
        // "linear" on save, turning authored motion into a straight lerp
        // for good — so the rung refuses rather than let that happen.
        if crate::nesting::all_layers(self).iter().any(|l| {
            l.keyframes
                .iter()
                .any(|k| k.easing.is_some_and(|e| e.is_smooth()))
        }) {
            return 41;
        }

        // 40 is a path in the stage — a route on a path resource, or a
        // camera with a route or a target. Dropped by an older reader, a
        // fly-through goes straight and a gaze stays on the centre: a
        // different picture, so the rung refuses.
        let route = resources.iter().any(|r| r.route.is_some());
        let flown = crate::nesting::all_layers(self).iter().any(|l| {
            l.keyframes.iter().any(|k| {
                k.camera
                    .as_ref()
                    .is_some_and(|c| c.motion_path.is_some() || c.target.is_some())
            })
        });
        if route || flown {
            return 40;
        }

        // 39 is particles in a stage (a morph), a box with faces, or a
        // member's progress — each dropped by an older reader for a
        // different picture, so the rung refuses.
        let morph = resources
            .iter()
            .any(|r| r.particles.as_ref().is_some_and(|p| p.morph.is_some()));
        let faces = resources.iter().any(|r| {
            matches!(&r.recipe, Some(BodyRecipe::Parts(parts))
                if parts.iter().any(|p| matches!(&p.shape, PartShape::Box(b) if b.faces == Some(true))))
        });
        let progress = crate::nesting::all_layers(self)
            .iter()
            .any(|l| l.keyframes.iter().any(|k| k.progress.is_some()));
        if morph || faces || progress {
            return 39;
        }

        // 38 is a picture WORN by its slot — a binding's mode, repeat or
        // offset. Dropped by an older reader, the picture goes back to an
        // unlit screen: a different picture, so the rung refuses.
        if resources.iter().any(|r| {
            r.materials
                .iter()
                .flat_map(|m| m.values())
                .any(|b| b.needs_rung_38())
        }) {
            return 38;
        }

        // 37 is a parts body — a recipe variant a rung-34 reader cannot
        // decode, so the rung refuses the file up front.
        if resources
            .iter()
            .any(|r| matches!(r.recipe, Some(BodyRecipe::Parts(_))))
        {
            return 37;
        }

        // 36 is a particle system — a resource KIND, so an older reader
        // refuses the file rather than failing mid-decode.
        if resources
            .iter()
            .any(|r| r.kind == ProjectResourceKind::Particles)
        {
            return 36;
        }

        // 35 is a scene environment. Dropped by an older reader, every
        // metal in the project goes back to the synthetic sky — a
        // different picture, so the rung refuses.
        if self.composition_settings.environment.is_some() {
            return 35;
        }

        // 34 is a generated body — a model resource with a `recipe` and
        // no file. An older reader looks for the file, finds none and
        // draws nothing: a different picture, so the rung refuses.
        if resources.iter().any(|r| r.recipe.is_some()) {
            return 34;
        }

        // 33 is a stage as one layer, a KIND — here or inside a
        // composition — so an older reader refuses the file rather than
        // failing mid-decode.
        if crate::nesting::all_layers(self)
            .iter()
            .any(|l| l.kind == ProjectLayerKind::Stage)
        {
            return 33;
        }

        // 32 is a slot binding written as an object with a colour or a
        // finish (`metallic`, `roughness`). A rung-29 reader decodes
        // only `resourceID` in that object and fails on the file, so
        // the rung refuses it up front.
        if resources.iter().any(|r| {
            r.materials
                .iter()
                .flat_map(|m| m.values())
                .any(MaterialBinding::needs_rung_32)
        }) {
            return 32;
        }

        // 31 is a stage member's offset across the stage. Dropped by an
        // older reader, the member falls back onto the camera axis — a
        // different picture, so the rung refuses.
        if layers
            .iter()
            .any(|l| l.stage.is_some() && l.keyframes.iter().any(|k| k.stage_offset.is_some()))
        {
            return 31;
        }

        // 30 is a stage on a layer. An older reader would draw the members
        // flat and in sort order — a different picture, so it refuses.
        if layers.iter().any(|l| l.stage.is_some()) {
            return 30;
        }

        // 29 is a model — a KIND on a resource or a layer, so an older
        // reader refuses the file rather than failing mid-decode.
        if resources
            .iter()
            .any(|r| r.kind == ProjectResourceKind::Model)
            || layers.iter().any(|l| l.kind == ProjectLayerKind::Model)
        {
            return 29;
        }

        // 28 is a kinetic reveal mode — flip, tumble, slide — on a caption
        // style or the composition default. An older reader types it on
        // and saves it as a wipe.
        let kinetic =
            |reveal: &Option<TextReveal>| reveal.as_ref().is_some_and(|r| r.mode.is_rung_28());
        if kinetic(&self.composition_settings.subtitle_reveal)
            || layers
                .iter()
                .any(|l| l.caption_style.as_ref().is_some_and(|s| kinetic(&s.reveal)))
            || resources
                .iter()
                .any(|r| r.caption_style.as_ref().is_some_and(|s| kinetic(&s.reveal)))
        {
            return 28;
        }

        // 27 is extruded type on a caption style. Dropped by an older
        // reader's save, the letters go flat.
        let extruded =
            |style: &Option<SubtitleStyle>| style.as_ref().is_some_and(|s| s.depth.is_some());
        if layers.iter().any(|l| extruded(&l.caption_style))
            || resources.iter().any(|r| extruded(&r.caption_style))
        {
            return 27;
        }

        // 26 is a pointer track on a resource or a follow rule on a layer.
        // Dropped by an older reader's save, the recording forgets where
        // the pointer went and the zoom stops following it.
        if layers.iter().any(|l| l.follow.is_some())
            || resources.iter().any(|r| r.pointer.is_some())
        {
            return 26;
        }

        // 25 is a transition of one of the newer kinds — blur dissolve,
        // zoom, flash, glitch, dip. An older reader plays it as a fade and
        // saves it as one.
        let newer = |t: &Option<LayerTransition>| t.as_ref().is_some_and(|t| t.kind.is_rung_25());
        if layers.iter().any(|l| {
            newer(&l.transition_in)
                || newer(&l.transition_out)
                || l.keyframes.iter().any(|k| newer(&k.transition))
        }) {
            return 25;
        }

        // 24 is image effects on a layer or its keyframes. Dropped by an
        // older reader's save, the blur, glow and vignette are simply gone.
        if layers
            .iter()
            .any(|l| l.effects.as_ref().is_some_and(|e| !e.is_empty()))
            || any_keyframe(|k| k.blur.is_some() || k.glow.is_some() || k.vignette.is_some())
        {
            return 24;
        }

        // 23 is a LUT resource — a kind, so an older reader refuses the
        // file rather than failing mid-decode.
        if resources.iter().any(|r| r.kind == ProjectResourceKind::Lut) {
            return 23;
        }

        // 22 is a chroma key on a layer. Dropped by an older reader's save,
        // the green plate comes back.
        if layers.iter().any(|l| l.chroma_key.is_some()) {
            return 22;
        }

        // 21 is a resource's audio effect chain. Dropped by an older
        // reader's save, the mix silently loses its loudness and tone.
        if resources
            .iter()
            .any(|r| r.audio_effects.as_ref().is_some_and(|e| !e.is_empty()))
        {
            return 21;
        }

        // 20 is markers and chapters. Dropped by an older reader's save, the
        // chapter list is simply gone.
        if self.markers.as_ref().is_some_and(|m| !m.is_empty()) {
            return 20;
        }

        // 19 is a COMPOSITION resource — a document inside the document.
        // Kinds decode strictly, so an older binary refuses the file.
        if resources
            .iter()
            .any(|r| r.kind == ProjectResourceKind::Composition)
        {
            return 19;
        }

        // 18 is caption typography said in its own words: a keyframe
        // `fontSize`, or a caption `placement`. Saved by an older reader the
        // fields drop, the caption snaps back to zoom-as-points and margin
        // position — the same destruction test every rung passed.
        let caption_placed =
            |style: &Option<SubtitleStyle>| style.as_ref().is_some_and(|s| s.placement.is_some());
        if any_keyframe(|k| k.font_size.is_some())
            || layers.iter().any(|l| caption_placed(&l.caption_style))
            || resources.iter().any(|r| caption_placed(&r.caption_style))
        {
            return 18;
        }

        // 17 is a PALETTE resource — the same strict-kind rule as 16.
        if resources
            .iter()
            .any(|r| r.kind == ProjectResourceKind::Palette)
        {
            return 17;
        }

        // 16 is a BACKGROUND resource: kinds decode strictly, so an older
        // binary must refuse the file rather than throw mid-decode.
        if resources
            .iter()
            .any(|r| r.kind == ProjectResourceKind::Background)
        {
            return 16;
        }

        // 10 is a per-layer motion blur. Dropped by an older reader's
        // save, the shot silently goes sharp — the same destruction test
        // every rung on this ladder passed.
        // 15 is a duration RULE, or a peer-reaching anchor. Dropped by an
        // older reader's save, a slide that waits for its narration stops
        // waiting and the chain built through peers collapses onto stale
        // numbers — the same destruction test as every rung.
        let peer = |anchor: &Option<TimingAnchor>| {
            anchor.as_ref().is_some_and(|a| {
                matches!(
                    a.from,
                    TimingReference::PreviousPeerStart
                        | TimingReference::PreviousPeerEnd
                        | TimingReference::NextPeerStart
                        | TimingReference::NextPeerEnd
                )
            })
        };
        if layers.iter().any(|l| {
            l.duration_rule.is_some()
                || l.timing
                    .as_ref()
                    .is_some_and(|t| peer(&t.start) || peer(&t.end))
        }) {
            return 15;
        }
        // 14 is a mask that MOVES. Dropped by an older reader's save, the
        // flying window parks in the rect's centre — the composition stops
        // showing what it showed, the same destruction test as every rung.
        if any_keyframe(|k| {
            k.mask_offset_x.is_some()
                || k.mask_offset_y.is_some()
                || k.mask_zoom.is_some()
                || k.mask_zoom_y.is_some()
                || k.mask_rotation.is_some()
        }) {
            return 14;
        }
        // 13 is a shape mask — dropped by an older reader's save, the
        // porthole vanishes and the full rectangle floods back over
        // whatever it was framing. `maskInverted` rides the same rung: it
        // shipped in the same format version, so no reader has ever
        // understood 13 without it.
        if layers
            .iter()
            .any(|l| l.mask_resource_id.is_some() || l.mask_inverted.is_some())
        {
            return 13;
        }
        // 12 is a blend mode — dropped, a screen-blended glow becomes an
        // opaque black card over the footage, which is far worse than the
        // look merely reverting.
        if layers.iter().any(|l| l.blend_mode.is_some()) {
            return 12;
        }
        // 11 is a per-layer colour grade — dropped by an older reader's
        // save, the look silently reverts.
        if layers.iter().any(|l| {
            l.adjustments.is_some()
                || l.keyframes.iter().any(|k| {
                    k.saturation.is_some()
                        || k.contrast.is_some()
                        || k.brightness.is_some()
                        || k.tint_amount.is_some()
                })
        }) {
            return 11;
        }
        // Keyframed shutters ride the same rung as the constant: both
        // landed in one unreleased batch, so no reader has ever understood
        // 10 without them.
        if layers
            .iter()
            .any(|l| l.motion_blur.is_some() || l.keyframes.iter().any(|k| k.shutter.is_some()))
        {
            return 10;
        }
        // A text reveal rides the same rung: it landed in the same
        // unreleased batch as transitions, so no reader has ever understood
        // 9 without it — and dropped, a typewriter becomes a caption that
        // was simply there.
        let has_reveal =
            |style: &Option<SubtitleStyle>| style.as_ref().is_some_and(|s| s.reveal.is_some());
        let reveals = self.composition_settings.subtitle_reveal.is_some()
            || layers.iter().any(|l| has_reveal(&l.caption_style))
            || resources.iter().any(|r| has_reveal(&r.caption_style));
        if reveals
            || layers.iter().any(|l| {
                l.transition_in.is_some()
                    || l.transition_out.is_some()
                    || l.keyframes.iter().any(|k| k.transition.is_some())
            })
        {
            return 9;
        }
        if layers
            .iter()
            .any(|l| l.fade_in.is_some() || l.fade_out.is_some())
        {
            return 8;
        }
        if any_keyframe(|k| k.placement.is_some()) {
            return 7;
        }
        if any_keyframe(|k| k.viewport.is_some()) {
            return 6;
        }
        if any_keyframe(|k| k.resource_id.is_some()) {
            return 5;
        }
        if self.composition_settings.background_gradient.is_some()
            || any_keyframe(|k| k.gradient.is_some())
        {
            return 4;
        }
        if resources
            .iter()
            .any(|r| r.sprite.is_some() || r.sampling.is_some())
        {
            return 3;
        }
        if resources
            .iter()
            .any(|r| r.kind == ProjectResourceKind::Path)
            || any_keyframe(|k| k.motion_path.is_some() || k.transition_percent.is_some())
        {
            return 2;
        }
        1
    }

    /// Decodes a project — the file form or the app form. A musical value
    /// in a time field (`{"beats": 4}`) is lifted aside into its entity's
    /// `timeSpecs` first (`crate::musical::lift`); a file with none decodes
    /// exactly as it always has, straight from the text.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let plain = serde_json::from_str(json);
        if plain.is_ok() {
            return plain;
        }
        let result = match lifted_value(json) {
            Some(Ok(value)) => serde_json::from_value(value),
            Some(Err(message)) => return Err(serde::de::Error::custom(message)),
            None => plain,
        };
        result.map_err(|e| Self::located(json, e))
    }

    /// A decode error with the record it is in — `layers[0].keyframes[2]:
    /// missing field `id`` — found by decoding again with the path kept
    /// (issue #15: a minified file's "line 1 column 790" said nowhere).
    fn located(json: &str, error: serde_json::Error) -> serde_json::Error {
        if !error.is_data() {
            return error;
        }
        let value = match lifted_value(json) {
            Some(Ok(value)) => value,
            _ => match serde_json::from_str::<serde_json::Value>(json) {
                Ok(value) => value,
                Err(_) => return error,
            },
        };
        let found = serde_path_to_error::deserialize::<_, ProjectMetadata>(&value);
        let Err(at) = found else {
            return error;
        };
        let path = at.path().to_string();
        if path.is_empty() || path == "." {
            return error;
        }
        serde::de::Error::custom(format!("{path}: {error}"))
    }

    /// Every key in `json` that the model does not read (review 2026-09-27,
    /// P1-18). Two kinds: keys serde IGNORES while decoding (types without a
    /// preserved-unknown bag — keyframes, styles, settings — drop them),
    /// found with `serde_ignored`, which counts an alias as read; and keys
    /// that land in a bag (`extra` on the project, layers, resources, media
    /// cuts, exports), which the core keeps for other readers and never
    /// renders. The validator turns these into "has no effect" — a
    /// misspelt or misplaced field used to pass validation silently.
    ///
    /// Some bag keys ARE read — by the apps (`speech`, `libraryID`, …) or
    /// by the author tools (`handles`); telling those apart is the
    /// validator's job, not this walk's.
    pub fn unread_keys(json: &str) -> Result<Vec<UnreadKey>, serde_json::Error> {
        fn steps(path: &serde_ignored::Path, out: &mut Vec<PathStep>) {
            match path {
                serde_ignored::Path::Root => {}
                serde_ignored::Path::Seq { parent, index } => {
                    steps(parent, out);
                    out.push(PathStep::Index(*index));
                }
                serde_ignored::Path::Map { parent, key } => {
                    steps(parent, out);
                    out.push(PathStep::Key(key.clone()));
                }
                serde_ignored::Path::Some { parent }
                | serde_ignored::Path::NewtypeStruct { parent }
                | serde_ignored::Path::NewtypeVariant { parent } => steps(parent, out),
            }
        }
        let mut out = Vec::new();
        // A musical value is read — it is lifted aside, as `from_json` does.
        let lifted = match lifted_value(json) {
            Some(Ok(value)) => Some(value.to_string()),
            Some(Err(message)) => return Err(serde::de::Error::custom(message)),
            None => None,
        };
        let json = lifted.as_deref().unwrap_or(json);
        let mut de = serde_json::Deserializer::from_str(json);
        let meta: ProjectMetadata = serde_ignored::deserialize(&mut de, |path| {
            let mut path_steps = Vec::new();
            steps(&path, &mut path_steps);
            if let Some(PathStep::Key(key)) = path_steps.pop() {
                out.push(UnreadKey {
                    path: path_steps,
                    key,
                });
            }
        })?;
        let key = |path: &[PathStep], key: &str| UnreadKey {
            path: path.to_vec(),
            key: key.to_string(),
        };
        let field = |name: &str| PathStep::Key(name.to_string());
        for name in meta.extra.keys() {
            out.push(key(&[], name));
        }
        for name in meta.composition_settings.extra.keys() {
            out.push(key(&[field("compositionSettings")], name));
        }
        fn walk(layers: &[ProjectLayer], at: &[PathStep], out: &mut Vec<UnreadKey>) {
            for (index, layer) in layers.iter().enumerate() {
                let mut here = at.to_vec();
                here.push(PathStep::Index(index));
                for name in layer.extra.keys() {
                    out.push(UnreadKey {
                        path: here.clone(),
                        key: name.clone(),
                    });
                }
                for (k, keyframe) in layer.keyframes.iter().enumerate() {
                    for name in keyframe.extra.keys() {
                        let mut at = here.clone();
                        at.push(PathStep::Key("keyframes".into()));
                        at.push(PathStep::Index(k));
                        out.push(UnreadKey {
                            path: at,
                            key: name.clone(),
                        });
                    }
                }
                if let Some(members) = layer.members.as_deref() {
                    let mut inner = here.clone();
                    inner.push(PathStep::Key("members".into()));
                    walk(members, &inner, out);
                }
            }
        }
        walk(
            meta.layers.as_deref().unwrap_or(&[]),
            &[field("layers")],
            &mut out,
        );
        for (index, resource) in meta.resources.as_deref().unwrap_or(&[]).iter().enumerate() {
            let here = [field("resources"), PathStep::Index(index)];
            for name in resource.extra.keys() {
                out.push(key(&here, name));
            }
            for (cut_index, cut) in resource.media_cuts.iter().enumerate() {
                let at = [
                    here.to_vec(),
                    vec![field("mediaCuts"), PathStep::Index(cut_index)],
                ]
                .concat();
                for name in cut.extra.keys() {
                    out.push(key(&at, name));
                }
            }
            if let Some(composition) = resource.composition.as_ref() {
                let at = [here.to_vec(), vec![field("composition"), field("layers")]].concat();
                walk(&composition.layers, &at, &mut out);
            }
        }
        for (index, export) in meta.exports.as_deref().unwrap_or(&[]).iter().enumerate() {
            for name in export.extra.keys() {
                out.push(key(&[field("exports"), PathStep::Index(index)], name));
            }
        }
        Ok(out)
    }

    /// The FILE form: every musical value whose field still holds what it
    /// resolved to goes back at its field, and no `timeSpecs` is written
    /// (`crate::musical::fold`). A project with no side map encodes exactly
    /// as it always has.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        if !crate::musical::carries_specs(self) {
            return serde_json::to_string(self);
        }
        let mut value = serde_json::to_value(self)?;
        crate::musical::fold(&mut value);
        serde_json::to_string(&value)
    }

    /// The APP form: numbers in every time field, each musical value's spec
    /// and resolved seconds beside it in `timeSpecs`. What the FFI hands the
    /// apps (their decoders read numbers) and what the editor's history
    /// snapshots hold, so an undo keeps the resolved seconds.
    pub fn to_app_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// The caption resource with this id, if it is one.
    ///
    /// Separate from the layer so a caller that already knows WHICH resource
    /// is showing — a keyframe swap resolves that per time — can ask for it
    /// by name. Reading the layer's own id is only ever right before the
    /// first swap.
    /// The style of the caption resource a layer shows, when it has one —
    /// which wins over the layer's own (`caption_style_showing`).
    pub fn caption_resource_style(&self, layer: &ProjectLayer) -> Option<SubtitleStyle> {
        self.caption_resource_named(layer.resource_id.as_deref())
            .and_then(|r| r.caption_style.clone())
    }

    fn caption_resource_named(&self, id: Option<&str>) -> Option<&ProjectResource> {
        let id = id?;
        self.resources
            .as_ref()?
            .iter()
            .find(|resource| resource.id == id && resource.kind == ProjectResourceKind::Caption)
    }

    /// Caption text the way the app resolves it: the layer's caption resource
    /// first, the layer's own field second. Captions authored in the app keep
    /// their text on the RESOURCE; a renderer that reads only the layer shows
    /// nothing for them — which is how the preview once came to composite a
    /// second, host-drawn copy on top of its own.
    pub fn caption_text_for(&self, layer: &ProjectLayer) -> Option<String> {
        self.caption_text_showing(layer, layer.resource_id.as_deref())
    }

    /// The text of the caption resource `showing`, falling back to the
    /// layer's own words — what `caption_text_for` does, for a caller that
    /// resolved the swap itself.
    pub fn caption_text_showing(
        &self,
        layer: &ProjectLayer,
        showing: Option<&str>,
    ) -> Option<String> {
        // Styled runs (issue #42) are the caption's text when it has them.
        if let Some(text) = self
            .caption_style_showing(layer, showing)
            .and_then(|style| style.runs_text())
        {
            return Some(text);
        }
        self.caption_resource_named(showing)
            .and_then(|resource| resource.caption_text.clone())
            .or_else(|| layer.caption_text.clone())
    }

    /// Caption style, same precedence as [`caption_text_for`](Self::caption_text_for).
    pub fn caption_style_for(&self, layer: &ProjectLayer) -> Option<SubtitleStyle> {
        self.caption_style_showing(layer, layer.resource_id.as_deref())
    }

    pub fn caption_style_showing(
        &self,
        layer: &ProjectLayer,
        showing: Option<&str>,
    ) -> Option<SubtitleStyle> {
        self.caption_resource_named(showing)
            .and_then(|resource| resource.caption_style.clone())
            .or_else(|| layer.caption_style.clone())
    }
}

/// `json` with its musical values lifted aside, when it holds any: `None`
/// for text that is not JSON or holds none, an error naming the path of a
/// malformed one.
fn lifted_value(json: &str) -> Option<Result<serde_json::Value, String>> {
    let mut value: serde_json::Value = serde_json::from_str(json).ok()?;
    match crate::musical::lift(&mut value) {
        Ok(true) => Some(Ok(value)),
        Ok(false) => None,
        Err(message) => Some(Err(message)),
    }
}

/// One step into the document: a key (a struct field, or a map's key such
/// as a material slot's name) or an array index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PathStep {
    Key(String),
    Index(usize),
}

/// A key a file carries that the model does not read: `path` leads to the
/// object holding it, `key` is its name there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadKey {
    pub path: Vec<PathStep>,
    pub key: String,
}

impl UnreadKey {
    /// The holding object written the way a person reads a path —
    /// `layers[2].keyframes[0]`; empty at the top level.
    pub fn location(&self) -> String {
        let mut out = String::new();
        for step in &self.path {
            match step {
                PathStep::Index(index) => out.push_str(&format!("[{index}]")),
                PathStep::Key(name) => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(name);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod unread_key_tests {
    use super::*;

    /// Every place a key can hide says where it is: a keyframe typo (a
    /// type with no bag — serde drops it), a layer-level field (the
    /// layer's bag keeps it), a caption style's settings-only name, a
    /// material slot whose NAME has a dot in it (the path is structured,
    /// never a dotted string split back apart), a nested composition's
    /// layer, and the top level.
    #[test]
    fn every_unread_key_says_where_it_is() {
        let json = r#"{"id":"P","name":"t","createdAt":0,"state":"recorded","trimStart":0,"trimEnd":8,"videoDuration":8,"subtitles":[],
            "$schema":"x",
            "compositionSettings":{"canvasWidth":160,"canvasHeight":100,"backgroundColorHex":"000000"},
            "resources":[{"id":"M","kind":"model","filename":"m.glb","displayName":"m","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],
                          "materials":{"Screen.001":{"metalic":0.5}}},
                         {"id":"C","kind":"caption","filename":"","displayName":"c","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],
                          "captionText":"hi","captionStyle":{"subtitleFontSize":40}},
                         {"id":"CA","kind":"composition","filename":"","displayName":"A","addedAt":0,"duration":8,"imageCuts":[],"disabledAudioTrackIndices":[],
                          "composition":{"canvasWidth":80,"canvasHeight":50,"layers":[
                              {"id":"N","name":"inner","sortIndex":0,"kind":"image","isEnabled":true,"startTime":0,"duration":8,"glow":1}]}}],
            "layers":[{"id":"L","name":"card","sortIndex":0,"kind":"image","isEnabled":true,"startTime":0,"duration":8,"opacity":0.5,
                       "keyframes":[{"id":"K0","time":0,"transitionDuration":0,"opacty":0.2}]}]}"#;
        let keys = ProjectMetadata::unread_keys(json).expect("decodes");
        let found: Vec<(String, String)> =
            keys.iter().map(|k| (k.location(), k.key.clone())).collect();
        for (at, key) in [
            ("", "$schema"),
            ("layers[0]", "opacity"),
            ("layers[0].keyframes[0]", "opacty"),
            ("resources[1].captionStyle", "subtitleFontSize"),
            ("resources[2].composition.layers[0]", "glow"),
        ] {
            assert!(
                found.contains(&(at.to_string(), key.to_string())),
                "{key} at {at:?} missing from {found:?}"
            );
        }
        // Material bindings are read loosely (a slot is a small open
        // object), so the typo there is not the walk's to see; but the
        // slot name with a dot must never be split into two steps.
        assert!(
            !keys
                .iter()
                .any(|k| k.path.contains(&PathStep::Key("Screen".into()))),
            "a slot name was split at its dot: {found:?}"
        );
        // Read keys are not reported.
        assert!(!found
            .iter()
            .any(|(_, key)| key == "captionText" || key == "transitionDuration"));
    }
}

#[cfg(test)]
mod forward_compat_tests {
    use super::*;

    /// A framing word (3D plan §6½, R2): the subject's sphere fills the
    /// word's share of the frame's short side — at 30° vertical on a wide
    /// frame, a close-up stands about 4.05 subject radii away and a wide
    /// shot about 8.4 — and the word stamps the lossless reader, 48.
    #[test]
    fn a_framing_word_solves_a_distance_and_stamps_48() {
        let half = (15f64).to_radians().tan();
        let close = CameraFraming::CloseUp.subject_distance(half);
        let wide = CameraFraming::Wide.subject_distance(half);
        assert!((close - 4.05).abs() < 0.01, "{close}");
        assert!((wide - 8.35).abs() < 0.1, "{wide}");
        // The sphere at that distance fills exactly the share.
        let filled = ((1.0 / close).asin().tan()) / half;
        assert!((filled - 0.95).abs() < 1e-9, "{filled}");
        let meta = ProjectMetadata::from_json(
            r#"{"id":"P","name":"P","createdAt":0,"state":"recorded","trimStart":0,
               "trimEnd":2,"videoDuration":2,"subtitles":[],"compositionSettings":{},
               "layers":[{"id":"S","name":"S","sortIndex":0,"kind":"stage","isEnabled":true,
                 "startTime":0,"duration":2,"members":[],
                 "keyframes":[{"id":"k","time":0,"transitionDuration":0,
                   "camera":{"framing":"closeUp","target":"center"}}]}]}"#,
        )
        .expect("decodes");
        assert_eq!(meta.minimum_reader_version(), crate::LOSSLESS_READER);
        let back = meta.to_json().unwrap();
        assert!(back.contains("\"framing\":\"closeUp\""), "{back}");
    }

    /// The consumer's transport (rung 47) round-trips as written — a seek
    /// and a state — and lifts the ladder; a video layer swapping to a
    /// composition lifts it too, and an image swap does not.
    #[test]
    fn the_transport_round_trips_and_needs_rung_47() {
        let json = r#"{"id":"P","name":"t","createdAt":0,"state":"recorded","trimStart":0,"trimEnd":8,"videoDuration":8,"subtitles":[],
            "compositionSettings":{"canvasWidth":160,"canvasHeight":100,"backgroundColorHex":"000000"},
            "resources":[{"id":"CA","kind":"composition","filename":"","displayName":"A","addedAt":0,"duration":8,"pixelWidth":80,"pixelHeight":50,
                          "composition":{"canvasWidth":80,"canvasHeight":50,"layers":[]},"imageCuts":[],"disabledAudioTrackIndices":[]},
                         {"id":"I1","kind":"image","filename":"a.png","displayName":"a","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[]},
                         {"id":"I2","kind":"image","filename":"b.png","displayName":"b","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[]}],
            "layers":[{"id":"V","name":"deck","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":8,"resourceID":"CA",
                       "keyframes":[{"id":"K0","time":1,"playback":"pause","transitionDuration":0},
                                    {"id":"K1","time":3,"playback":"play","sourceTime":2.5,"transitionDuration":0}]}]}"#;
        let meta = ProjectMetadata::from_json(json).expect("transport keyframes decode");
        let deck = &meta.layers.as_ref().unwrap()[0];
        assert_eq!(deck.keyframes[0].playback, Some(Playback::Pause));
        assert_eq!(deck.keyframes[1].playback, Some(Playback::Play));
        assert_eq!(deck.keyframes[1].source_time, Some(2.5));
        assert!(deck.keyframes[0].needs_rung_47());
        assert_eq!(meta.minimum_reader_version(), 47);
        let out = meta.to_json().unwrap();
        assert!(out.contains(r#""playback":"pause""#), "{out}");
        assert!(out.contains(r#""sourceTime":2.5"#), "{out}");
        // A takeover — a video layer's swap to a composition — is 47 too.
        let swap = json.replace(r#"{"id":"K0","time":1,"playback":"pause","transitionDuration":0},
                                    {"id":"K1","time":3,"playback":"play","sourceTime":2.5,"transitionDuration":0}"#,
                                r#"{"id":"K1","time":3,"resourceID":"CA","transitionDuration":0}"#);
        assert_ne!(swap, json);
        assert_eq!(
            ProjectMetadata::from_json(&swap)
                .unwrap()
                .minimum_reader_version(),
            47
        );
        // An image swapping to an image is what it was.
        let image = swap
            .replace(
                r#""kind":"video","isEnabled":true,"startTime":0,"duration":8,"resourceID":"CA""#,
                r#""kind":"image","isEnabled":true,"startTime":0,"duration":8,"resourceID":"I1""#,
            )
            .replace(
                r#""resourceID":"CA","transitionDuration":0}"#,
                r#""resourceID":"I2","transitionDuration":0}"#,
            );
        assert_ne!(image, swap);
        assert!(
            ProjectMetadata::from_json(&image)
                .unwrap()
                .minimum_reader_version()
                < 47
        );
    }

    #[test]
    fn unknown_keys_survive_the_round_trip_at_every_level() {
        // Tolerant-read PLUS lossy-write is how a project loses features to
        // an older writer. The Rust model is now lossless: what it does not
        // model, it carries.
        let json = r#"{
            "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
            "subtitles": [], "trimStart": 0, "trimEnd": 0,
            "videoDuration": 0, "compositionSettings": {},
            "someFutureTopLevel": {"nested": true},
            "layers": [{
                "id": "L", "name": "L", "sortIndex": 0, "kind": "video",
                "isEnabled": true, "startTime": 0, "keyframes": [],
                "someFutureLayerField": 42
            }],
            "resources": [{
                "id": "R", "kind": "video", "filename": "v.mp4",
                "displayName": "V", "addedAt": 0,
                "someFutureResourceField": "kept",
                "mediaCuts": [{
                    "id": "C", "name": "Cut",
                    "someFutureCutField": [1, 2, 3]
                }]
            }]
        }"#;
        let meta = ProjectMetadata::from_json(json).expect("decodes");
        let out = meta.to_json().expect("encodes");
        let value: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(value["someFutureTopLevel"]["nested"], true);
        assert_eq!(value["layers"][0]["someFutureLayerField"], 42);
        assert_eq!(value["resources"][0]["someFutureResourceField"], "kept");
        assert_eq!(
            value["resources"][0]["mediaCuts"][0]["someFutureCutField"],
            serde_json::json!([1, 2, 3])
        );
    }

    /// Keyframes and composition settings carry what they do not model,
    /// and an enum value this build does not know is written back as it
    /// came — where it used to be rewritten as the fallback (review
    /// 2026-09-27, P2-44). What the build DOES with an unknown value is
    /// the fallback's behaviour.
    #[test]
    fn keyframes_settings_and_enum_values_round_trip_unread() {
        let json = r#"{
            "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
            "subtitles": [], "trimStart": 0, "trimEnd": 0, "videoDuration": 0,
            "compositionSettings": { "canvasWidth": 640, "someFutureSetting": {"k": 1} },
            "markers": [{ "id": "M", "time": 1, "kind": "bookmark" }],
            "layers": [{
                "id": "L", "name": "L", "sortIndex": 0, "kind": "image",
                "isEnabled": true, "startTime": 0, "duration": 4,
                "blendMode": "hue",
                "transitionIn": { "kind": "spiral", "duration": 0.5, "from": "north" },
                "keyframes": [{ "id": "K", "time": 0, "easing": "bounce",
                                "placement": { "anchor": "nowhere", "mode": "stretch" },
                                "someFutureKeyframeField": [3, 2, 1] }]
            }],
            "resources": [{
                "id": "R", "kind": "audio", "filename": "a.wav", "displayName": "A",
                "addedAt": 0, "audioEffects": [{ "kind": "reverb", "roomSize": 0.4 }]
            }]
        }"#;
        let meta = ProjectMetadata::from_json(json).expect("decodes");
        let value: serde_json::Value = serde_json::from_str(&meta.to_json().unwrap()).unwrap();
        assert_eq!(value["compositionSettings"]["someFutureSetting"]["k"], 1);
        assert_eq!(value["compositionSettings"]["canvasWidth"], 640.0);
        let keyframe = &value["layers"][0]["keyframes"][0];
        assert_eq!(
            keyframe["someFutureKeyframeField"],
            serde_json::json!([3, 2, 1])
        );
        assert_eq!(keyframe["easing"], "bounce");
        assert_eq!(keyframe["placement"]["anchor"], "nowhere");
        assert_eq!(keyframe["placement"]["mode"], "stretch");
        assert_eq!(value["layers"][0]["blendMode"], "hue");
        assert_eq!(value["layers"][0]["transitionIn"]["kind"], "spiral");
        assert_eq!(value["layers"][0]["transitionIn"]["from"], "north");
        assert_eq!(value["markers"][0]["kind"], "bookmark");
        assert_eq!(value["resources"][0]["audioEffects"][0]["kind"], "reverb");

        // What this build does with them: the fallback's behaviour.
        let layer = &meta.layers.as_ref().unwrap()[0];
        let easing = layer.keyframes[0].easing.unwrap();
        assert!(matches!(easing, Easing::Unknown(_)));
        assert_eq!(easing.known(), Easing::Linear);
        assert_eq!(easing.apply(0.3), 0.3, "an unknown easing runs linear");
        let kind = layer.transition_in.as_ref().unwrap().kind;
        assert_eq!(kind.known(), TransitionKind::Fade);
        assert_eq!(kind.as_str(), "spiral");
        // Interned: one value per string, however often it is read.
        let again = ProjectMetadata::from_json(json).unwrap();
        assert_eq!(
            again.layers.unwrap()[0].keyframes[0].easing.unwrap(),
            easing
        );

        // And the report still names the keys nothing reads.
        let unread: Vec<String> = ProjectMetadata::unread_keys(json)
            .unwrap()
            .iter()
            .map(|k| format!("{}.{}", k.location(), k.key))
            .collect();
        assert!(
            unread.iter().any(|k| k.contains("someFutureSetting")),
            "{unread:?}"
        );
        assert!(
            unread.iter().any(|k| k.contains("someFutureKeyframeField")),
            "{unread:?}"
        );
    }

    #[test]
    fn version_fields_round_trip_and_stay_absent_when_unset() {
        let plain = r#"{
            "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
            "subtitles": [], "trimStart": 0, "trimEnd": 0,
            "videoDuration": 0, "compositionSettings": {}
        }"#;
        let meta = ProjectMetadata::from_json(plain).unwrap();
        assert_eq!(meta.format_version, None);
        assert_eq!(meta.min_reader_version, None);
        let out = meta.to_json().unwrap();
        assert!(!out.contains("formatVersion"), "absent stays absent");

        let versioned = r#"{
            "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
            "subtitles": [], "trimStart": 0, "trimEnd": 0,
            "videoDuration": 0, "compositionSettings": {},
            "formatVersion": 3, "minReaderVersion": 2
        }"#;
        let meta = ProjectMetadata::from_json(versioned).unwrap();
        assert_eq!(meta.format_version, Some(3));
        assert_eq!(meta.min_reader_version, Some(2));
        let out = meta.to_json().unwrap();
        assert!(out.contains("\"formatVersion\":3"));
        assert!(out.contains("\"minReaderVersion\":2"));
    }
}

#[cfg(test)]
mod gradient_stop_tests {
    use super::*;

    fn settings_with(stops: &str) -> CompositionSettings {
        let json = format!(
            r#"{{
                "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
                "subtitles": [], "trimStart": 0, "trimEnd": 0,
                "videoDuration": 0,
                "compositionSettings": {{
                    "canvasWidth": 1920, "canvasHeight": 1080,
                    "backgroundGradient": {{ "kind": "linear", "stops": {stops} }}
                }}
            }}"#
        );
        ProjectMetadata::from_json(&json)
            .expect("a hand-authored gradient must not sink the project")
            .composition_settings
    }

    /// A stop that omits `colorHex` loads in the app (Swift defaults it to
    /// black) — so it has to load here too, or a file the editor opens
    /// happily makes the RENDERER refuse the whole project.
    #[test]
    fn a_stop_without_a_colour_is_black_like_the_swift_twin() {
        let settings = settings_with(r#"[{"at":0},{"colorHex":"0000FF","at":1}]"#);
        let gradient = settings.background_gradient.expect("gradient decodes");
        assert_eq!(gradient.stops[0].color_hex, "000000");
        assert_eq!(gradient.stops[1].color_hex, "0000FF");
    }

    /// `at` is the same shape of hazard, one field along.
    #[test]
    fn a_stop_without_a_position_sits_at_zero() {
        let settings = settings_with(r#"[{"colorHex":"FF0000"},{"colorHex":"0000FF","at":1}]"#);
        let gradient = settings.background_gradient.expect("gradient decodes");
        assert_eq!(gradient.stops[0].at, 0.0);
        assert_eq!(gradient.stops[0].color_hex, "FF0000");
    }

    /// Tolerant on the way IN, complete on the way out: a defaulted stop
    /// re-encodes with both keys, so the next reader sees what was rendered
    /// rather than the same hole.
    #[test]
    fn a_defaulted_stop_writes_itself_out_in_full() {
        let stop: GradientStop = serde_json::from_str("{}").expect("bare stop decodes");
        let json = serde_json::to_string(&stop).expect("encodes");
        assert!(json.contains("\"colorHex\":\"000000\""), "{json}");
        assert!(json.contains("\"at\":0"), "{json}");
    }
}

#[cfg(test)]
mod caption_source_tests {
    use super::*;

    fn project(json: &str) -> ProjectMetadata {
        ProjectMetadata::from_json(json).expect("test project parses")
    }

    #[test]
    fn resource_text_wins_over_the_layer_field() {
        // A caption authored in the app keeps its words on the resource; the
        // layer may carry a stale copy from before the edit.
        let p = project(
            r#"{
                "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
                "subtitles": [], "trimStart": 0, "trimEnd": 0,
                "videoDuration": 0, "compositionSettings": {},
                "resources": [{
                    "id": "R", "kind": "caption", "filename": "",
                    "displayName": "Cap", "addedAt": 0,
                    "captionText": "from the resource",
                    "captionStyle": {"fontSize": 96}
                }],
                "layers": [{
                    "id": "L", "name": "Cap", "sortIndex": 1, "kind": "caption",
                    "isEnabled": true, "startTime": 0, "keyframes": [],
                    "resourceID": "R", "captionText": "stale layer copy"
                }]
            }"#,
        );
        let layer = &p.layers.as_ref().unwrap()[0];
        assert_eq!(
            p.caption_text_for(layer).as_deref(),
            Some("from the resource")
        );
        assert_eq!(p.caption_style_for(layer).unwrap().font_size, Some(96.0));
    }

    #[test]
    fn layer_fields_stand_alone_when_there_is_no_resource() {
        // CLI-generated projects put text straight on the layer.
        let p = project(
            r#"{
                "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
                "subtitles": [], "trimStart": 0, "trimEnd": 0,
                "videoDuration": 0, "compositionSettings": {},
                "layers": [{
                    "id": "L", "name": "Cap", "sortIndex": 1, "kind": "caption",
                    "isEnabled": true, "startTime": 0, "keyframes": [],
                    "captionText": "layer only"
                }]
            }"#,
        );
        let layer = &p.layers.as_ref().unwrap()[0];
        assert_eq!(p.caption_text_for(layer).as_deref(), Some("layer only"));
        assert_eq!(p.caption_style_for(layer), None);
    }

    #[test]
    fn a_non_caption_resource_does_not_lend_its_fields() {
        // A video resource that happens to share the id must not be mistaken
        // for a caption source.
        let p = project(
            r#"{
                "id": "T", "name": "T", "createdAt": 0, "state": "recorded",
                "subtitles": [], "trimStart": 0, "trimEnd": 0,
                "videoDuration": 0, "compositionSettings": {},
                "resources": [{
                    "id": "R", "kind": "video", "filename": "v.mp4",
                    "displayName": "V", "addedAt": 0,
                    "captionText": "not a caption"
                }],
                "layers": [{
                    "id": "L", "name": "Cap", "sortIndex": 1, "kind": "caption",
                    "isEnabled": true, "startTime": 0, "keyframes": [],
                    "resourceID": "R", "captionText": "the layer's own"
                }]
            }"#,
        );
        let layer = &p.layers.as_ref().unwrap()[0];
        assert_eq!(
            p.caption_text_for(layer).as_deref(),
            Some("the layer's own")
        );
    }
}

#[cfg(test)]
mod fps_tests {
    use super::*;

    #[test]
    fn fps_round_trips_and_stays_absent_when_unset() {
        // Absent means "render at 30", which is not the same as 30 written
        // down — a project that never chose a rate should not start claiming
        // one the moment it is saved.
        let plain: CompositionSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(plain.fps, None);
        assert!(!serde_json::to_string(&plain).unwrap().contains("fps"));

        // Fractional rates survive: 60000/1001 is what a screen recording
        // actually is, and rounding it to 60 would resample every frame.
        let ntsc: CompositionSettings =
            serde_json::from_str(r#"{"fps": 59.94005994005994}"#).unwrap();
        assert_eq!(ntsc.fps, Some(59.94005994005994));
        let text = serde_json::to_string(&ntsc).unwrap();
        assert!(text.contains("59.94"), "{text}");
    }
}

#[cfg(test)]
mod frame_kind_tests {
    use super::*;

    fn kind(raw: &str) -> ResourceFrameKind {
        let f: ResourceFrame = serde_json::from_value(serde_json::json!({ "kind": raw })).unwrap();
        f.kind
    }

    /// Mirrors `ResourceFrame.Kind.init(from:)` on the Swift side. The set of
    /// strings this app has ever written is closed — none/border/device plus
    /// the retired "phone" — so an unknown one is a typo (a hand-written or
    /// MCP-written metadata.json with "Border"), not an older frame. It used to
    /// become a full device slab on both sides.
    #[test]
    fn known_and_legacy_kinds_decode_unknown_ones_do_not_become_slabs() {
        assert_eq!(kind("none"), ResourceFrameKind::None);
        assert_eq!(kind("border"), ResourceFrameKind::Border);
        assert_eq!(kind("device"), ResourceFrameKind::Device);
        assert_eq!(
            kind("phone"),
            ResourceFrameKind::Device,
            "legacy phone frames keep their slab"
        );

        // An unknown kind draws as none does, and is written back as it
        // came (review 2026-09-27, P2-44).
        for raw in ["Border", "None", "Device", "3dbox", "phone2", "", "border "] {
            assert_eq!(
                kind(raw).known(),
                ResourceFrameKind::None,
                "unknown kind {raw:?}"
            );
            assert_eq!(kind(raw).as_str(), raw, "kept as written");
        }
    }

    /// The legacy alias decodes but never serializes — writing "phone" back
    /// out would resurrect a wire string the app retired.
    #[test]
    fn legacy_phone_re_encodes_as_device() {
        let f: ResourceFrame =
            serde_json::from_value(serde_json::json!({ "kind": "phone" })).unwrap();
        let text = serde_json::to_string(&f).unwrap();
        assert!(text.contains("\"device\""), "{text}");
        assert!(!text.contains("phone"), "{text}");
    }
}

#[cfg(test)]
#[cfg(test)]
mod placement_model_tests {
    use super::*;

    #[test]
    fn a_placement_round_trips_and_tolerates_the_future() {
        let json = r#"{"id": "A", "time": 0, "transitionDuration": 0,
            "placement": {"height": 620, "anchor": "topRight", "offset": [-40, 12]}}"#;
        let keyframe: ProjectLayerKeyframe = serde_json::from_str(json).expect("keyframe");
        let rule = keyframe.placement.clone().expect("placement");
        assert_eq!(rule.height, Some(620.0));
        assert_eq!(rule.anchor, Some(Anchor::TopRight));
        assert_eq!(rule.offset, Some([-40.0, 12.0]));
        assert!(rule.sizes());
        let back: ProjectLayerKeyframe =
            serde_json::from_str(&serde_json::to_string(&keyframe).unwrap()).unwrap();
        assert_eq!(back.placement, keyframe.placement);

        // An anchor from a newer build reads as center rather than refusing
        // the file; the box hangs somewhere sensible and the feel is wrong,
        // not the document.
        let future: Placement =
            serde_json::from_str(r#"{"height": 10, "anchor": "goldenSpiral"}"#).unwrap();
        assert_eq!(future.anchor.map(Anchor::known), Some(Anchor::Center));
        assert_eq!(future.anchor.unwrap().as_str(), "goldenSpiral", "and kept");

        // A keyframe without one stays without one on the wire.
        let plain: ProjectLayerKeyframe =
            serde_json::from_str(r#"{"id": "B", "time": 0, "transitionDuration": 0}"#).unwrap();
        let wire = serde_json::to_string(&plain).unwrap();
        assert!(!wire.contains("placement"), "{wire}");
    }

    #[test]
    fn resource_pixel_size_round_trips() {
        let json = r#"{"id": "I", "kind": "image", "filename": "i.png",
            "displayName": "I", "addedAt": 0, "pixelWidth": 1170, "pixelHeight": 2532}"#;
        let resource: ProjectResource = serde_json::from_str(json).expect("resource");
        assert_eq!(resource.pixel_width, Some(1170.0));
        let back: ProjectResource =
            serde_json::from_str(&serde_json::to_string(&resource).unwrap()).unwrap();
        assert_eq!(back.pixel_height, Some(2532.0));
    }

    #[test]
    fn caption_stroke_and_shadow_survive_the_hand_written_wire() {
        // CompositionSettings has hand-written Serialize/Deserialize, so a
        // field added to the struct but not to all four wire sites is
        // accepted, ignored, and dropped on the next save — which is
        // exactly how `backgroundGradient` once vanished.
        let json = r#"{"canvasWidth": 1080, "canvasHeight": 1920,
            "subtitleStrokeColorHex": "0B1020", "subtitleStrokeWidth": 8,
            "subtitleShadowColorHex": "000000", "subtitleShadowOpacity": 0.5,
            "subtitleShadowRadius": 12}"#;
        let settings: CompositionSettings = serde_json::from_str(json).expect("settings");
        assert_eq!(settings.subtitle_stroke_width, 8.0);
        assert_eq!(settings.subtitle_shadow_radius, 12.0);
        let back: CompositionSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(back.subtitle_stroke_color_hex, "0B1020");
        assert_eq!(back.subtitle_stroke_width, 8.0);
        assert_eq!(back.subtitle_shadow_opacity, 0.5);
        assert_eq!(back.subtitle_shadow_radius, 12.0);

        // Per-caption overrides round-trip too, and a caption that names
        // none keeps none on the wire.
        let styled: SubtitleStyle = serde_json::from_str(
            r#"{"strokeColorHex": "@ink", "strokeWidth": 6,
                "shadowOpacity": 0.4, "shadowOffset": [0, 4]}"#,
        )
        .expect("style");
        assert_eq!(styled.stroke_width, Some(6.0));
        assert_eq!(styled.shadow_offset, Some([0.0, 4.0]));
        let plain: SubtitleStyle = serde_json::from_str("{}").unwrap();
        let wire = serde_json::to_string(&plain).unwrap();
        assert!(!wire.contains("stroke"), "{wire}");
    }

    /// The stamp is what the FILE uses, not what the binary can do — one
    /// feature at a time, each claiming its own version and nothing more.
    fn full_reveal_for_tests() -> TextReveal {
        serde_json::from_str(r#"{"by":"word","mode":"wipe"}"#).unwrap()
    }

    /// A picture worn as a surface (rung 38): the binding's mode, repeat
    /// and offset round-trip, the accessors default what is left out,
    /// an unknown mode reads as a screen, and any of the three lifts
    /// the rung.
    /// A keyframe may leave out its ramp. This was the ONLY required field
    /// on a keyframe, and leaving it out was every `promo_validate` failure
    /// in 600 logged tool calls — a hand-written `{"id":…,"time":0}` is
    /// what an agent writes, and it decodes now, at the same 0.5 s its two
    /// legacy siblings have always defaulted to. A stated value still wins,
    /// and the field is written back on every save.
    #[test]
    fn a_keyframe_may_leave_out_its_ramp() {
        let doc = |keyframe: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Ramp","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[],
                    "layers":[{{"id":"L","name":"L","sortIndex":0,"kind":"image","isEnabled":true,
                      "startTime":0,"duration":4,"keyframes":[{keyframe}]}}]}}"#
            ))
        };
        let bare = doc(r#"{"id":"K","time":0,"zoom":1}"#).expect("decodes without the ramp");
        let ramp =
            |m: &ProjectMetadata| m.layers.as_ref().unwrap()[0].keyframes[0].transition_duration;
        assert_eq!(ramp(&bare), 0.5, "the legacy default");
        let stated = doc(r#"{"id":"K","time":0,"zoom":1,"transitionDuration":0}"#).unwrap();
        assert_eq!(ramp(&stated), 0.0, "a stated value wins, zero included");
        // And it comes back on the way out, so the next reader never has to
        // default it again.
        assert!(bare
            .to_json()
            .unwrap()
            .contains(r#""transitionDuration":0.5"#));
    }

    /// Designed type and a rectangle (rung 42): tracking, weight and line
    /// height round-trip on a caption style, a `rect` shape keeps its
    /// corner radius, each of them lifts the rung, and a caption with none
    /// of them does not — an older reader would drop each field and lay
    /// the caption out to different pixels.
    #[test]
    fn designed_type_and_a_rect_are_stamped_forty_two() {
        let doc = |style: &str, shapes: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Type","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[{{"id":"R","kind":"drawing","filename":"d","displayName":"D",
                      "addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],
                      "drawing":{{"shapes":[{shapes}]}}}}],
                    "layers":[{{"id":"L","name":"L","sortIndex":0,"kind":"caption","isEnabled":true,
                      "startTime":0,"duration":4,"captionText":"Hi",
                      "captionStyle":{{{style}}},"keyframes":[]}}]}}"#
            ))
            .expect("decodes")
        };
        let plain = r#""fontSize":40"#;
        let square = r#"{"id":"S","kind":"pen","points":[[0,0],[9,9]],
                         "strokeColorHex":"FFFFFF","strokeWidth":2,
                         "arrowStart":false,"arrowEnd":false}"#;
        assert!(
            doc(plain, square).minimum_reader_version() < 42,
            "neither lifts it"
        );
        for field in [
            r#""tracking":6"#,
            r#""weight":"heavy""#,
            r#""lineHeight":1.05"#,
        ] {
            assert_eq!(
                doc(&format!("{plain},{field}"), square).minimum_reader_version(),
                42,
                "{field} lifts the rung"
            );
        }
        let rect = r#"{"id":"S","kind":"rect","points":[[0,0],[9,9]],
                       "strokeColorHex":"FFFFFF","strokeWidth":2,
                       "arrowStart":false,"arrowEnd":false,"cornerRadius":4}"#;
        assert_eq!(
            doc(plain, rect).minimum_reader_version(),
            42,
            "a rect lifts it"
        );

        let full = doc(
            &format!("{plain},\"tracking\":6,\"weight\":\"heavy\",\"lineHeight\":1.05"),
            rect,
        );
        let style = full.layers.as_ref().unwrap()[0]
            .caption_style
            .clone()
            .unwrap();
        assert_eq!(style.tracking, Some(6.0));
        assert_eq!(style.weight.map(|w| w.value()), Some(800));
        assert_eq!(style.line_height, Some(1.05));
        let shape = &full.resources.as_ref().unwrap()[0]
            .drawing
            .as_ref()
            .unwrap()
            .shapes[0];
        assert_eq!(shape.kind, DrawingShapeKind::Rect);
        assert_eq!(shape.corner_radius, Some(4.0));
        // The whole ladder is monotone: every weight name is a real one and
        // reads heavier than the one before it.
        let names = [
            "ultraLight",
            "thin",
            "light",
            "regular",
            "medium",
            "semibold",
            "bold",
            "heavy",
            "black",
        ];
        let mut last = 0;
        for name in names {
            let w: SubtitleFontWeight = serde_json::from_str(&format!("\"{name}\"")).expect(name);
            assert!(w.value() > last, "{name} is heavier than the one before");
            last = w.value();
        }
        let json = full.to_json().unwrap();
        assert!(
            json.contains(r#""tracking":6"#) && json.contains(r#""cornerRadius":4"#),
            "{json}"
        );
    }

    /// `smooth` easing (rung 41): an older reader does not merely render it
    /// differently, it writes "linear" back on save, so the rung refuses.
    #[test]
    fn smooth_easing_is_stamped_forty_one() {
        let doc = |easing: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Ease","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[],
                    "layers":[{{"id":"L","name":"L","sortIndex":0,"kind":"image","isEnabled":true,
                      "startTime":0,"duration":4,
                      "keyframes":[{{"id":"A","time":0,"zoom":1,"transitionDuration":0}},
                                   {{"id":"B","time":4,"zoom":2,"transitionDuration":4,"easing":"{easing}"}}]}}]}}"#
            ))
            .expect("decodes")
        };
        assert_eq!(doc("smooth").minimum_reader_version(), 41);
        assert!(
            doc("easeInOut").minimum_reader_version() < 41,
            "the older curves do not lift it"
        );
        assert!(doc("smooth")
            .to_json()
            .unwrap()
            .contains(r#""easing":"smooth""#));
    }

    /// The overshoot curves and `overshoot` (issue #19) are ignorable: a
    /// reader from 48 plays them linear and keeps them on save, so they
    /// stamp the lossless reader and no rung of their own; they round-trip.
    #[test]
    fn overshoot_easings_stamp_the_lossless_reader() {
        let doc = |extra: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Ease","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[],
                    "layers":[{{"id":"L","name":"L","sortIndex":0,"kind":"image","isEnabled":true,
                      "startTime":0,"duration":4,
                      "keyframes":[{{"id":"A","time":0,"zoom":0,"transitionDuration":0}},
                                   {{"id":"B","time":1,"zoom":1,"transitionDuration":1{extra}}}]}}]}}"#
            ))
            .expect("decodes")
        };
        for easing in [
            "easeInBack",
            "easeOutBack",
            "easeInOutBack",
            "easeOutElastic",
            "easeOutBounce",
        ] {
            let d = doc(&format!(r#","easing":"{easing}""#));
            assert_eq!(
                d.minimum_reader_version(),
                crate::LOSSLESS_READER,
                "{easing}"
            );
            assert!(d
                .to_json()
                .unwrap()
                .contains(&format!(r#""easing":"{easing}""#)));
        }
        let d = doc(r#","easing":"easeOutBack","overshoot":0.25"#);
        assert_eq!(
            d.layers.as_ref().unwrap()[0].keyframes[1].overshoot,
            Some(0.25)
        );
        assert!(d.to_json().unwrap().contains(r#""overshoot":0.25"#));
        assert_eq!(
            doc(r#","overshoot":0.25"#).minimum_reader_version(),
            crate::LOSSLESS_READER
        );
        assert!(doc(r#","easing":"easeOut""#).minimum_reader_version() < crate::LOSSLESS_READER);
    }

    /// A path in the stage (rung 40): a route on a path resource, a camera
    /// route and a gaze round-trip, the gaze decodes in its three forms,
    /// and any of them lifts the rung.
    #[test]
    fn a_route_and_a_camera_gaze_are_stamped_forty() {
        let doc = |resources: &str, keyframe: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Route","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[{resources}],
                    "layers":[{{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
                      "keyframes":[{keyframe}],"members":[]}}]}}"#
            ))
            .expect("decodes")
        };
        let route = r#"{"id":"R","kind":"path","filename":"","displayName":"Helix","addedAt":0,
            "route":{"points":[[0,0,0],[1,0.5,0],[1,1,1]],"curve":"smooth","closed":false}}"#;
        let plain = doc(route, r#"{"id":"K","time":0,"transitionDuration":0}"#);
        assert_eq!(plain.minimum_reader_version(), 40, "a route lifts the rung");
        let r = plain.resources.as_ref().unwrap()[0].route.clone().unwrap();
        assert_eq!(r.points.len(), 3);
        assert_eq!(r.curve(), "smooth");
        assert!(!r.closed());
        let json = plain.to_json().unwrap();
        assert!(json.contains(r#""route":{"points":[[0.0,0.0,0.0],[1.0,0.5,0.0],[1.0,1.0,1.0]],"curve":"smooth","closed":false}"#), "{json}");

        let flown = doc(
            "",
            r#"{"id":"K","time":2,"camera":{"yaw":40,"motionPath":{"pathResourceID":"R","flipped":true},"target":"ahead"},
                "transitionDuration":2}"#,
        );
        assert_eq!(
            flown.minimum_reader_version(),
            40,
            "a camera route lifts the rung"
        );
        let cam = flown.layers.as_ref().unwrap()[0].keyframes[0]
            .camera
            .clone()
            .unwrap();
        assert_eq!(cam.motion_path.as_ref().unwrap().path_resource_id, "R");
        assert_eq!(cam.target.as_ref().and_then(|t| t.name()), Some("ahead"));
        let json = flown.to_json().unwrap();
        assert!(
            json.contains(r#""motionPath":{"pathResourceID":"R","flipped":true}"#),
            "{json}"
        );
        assert!(json.contains(r#""target":"ahead""#), "{json}");

        let on_member = doc(
            "",
            r#"{"id":"K","time":0,"camera":{"target":{"member":"V"}},"transitionDuration":0}"#,
        );
        assert_eq!(on_member.minimum_reader_version(), 40);
        let cam = on_member.layers.as_ref().unwrap()[0].keyframes[0]
            .camera
            .clone()
            .unwrap();
        assert_eq!(
            cam.target,
            Some(CameraTarget::Member { member: "V".into() })
        );
        let at_point = doc(
            "",
            r#"{"id":"K","time":0,"camera":{"target":{"point":[0,1,0]}},"transitionDuration":0}"#,
        );
        let cam = at_point.layers.as_ref().unwrap()[0].keyframes[0]
            .camera
            .clone()
            .unwrap();
        assert_eq!(
            cam.target,
            Some(CameraTarget::Point {
                point: [0.0, 1.0, 0.0]
            })
        );
        let back = ProjectMetadata::from_json(&at_point.to_json().unwrap()).unwrap();
        assert_eq!(
            back.layers.as_ref().unwrap()[0].keyframes[0].camera,
            Some(cam)
        );

        let still = doc(
            "",
            r#"{"id":"K","time":0,"camera":{"yaw":10},"transitionDuration":0}"#,
        );
        assert!(
            still.minimum_reader_version() < 40,
            "a plain camera does not"
        );
    }

    /// A morph (rung 39): the recipe round-trips with its defaults
    /// filled, a member's `progress` is a keyframe value, and a morph, a
    /// progress or a faced box each lift the rung.
    #[test]
    fn a_morph_and_a_faced_box_are_stamped_thirty_nine() {
        let doc = |resources: &str, layers: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Morph","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[{resources}],"layers":[{layers}]}}"#
            ))
            .expect("decodes")
        };
        let cube = r#"{"id":"C","kind":"model","filename":"","displayName":"Cube","addedAt":0,
            "recipe":{"parts":[{"slot":"Cube","shape":{"box":{"size":[1,1,1],"radius":0.03,"faces":true}}}]}}"#;
        let word = r#"{"id":"W","kind":"model","filename":"","displayName":"Word","addedAt":0,
            "recipe":{"text":{"text":"GO"}}}"#;
        let points = r#"{"id":"M","kind":"particles","filename":"","displayName":"Points","addedAt":0,
            "particles":{"colors":["@accent","FFFFFF"],"seed":3,
                         "morph":{"from":"C","to":"W","count":1500,"spread":1.5}}}"#;
        let faced = doc(cube, "");
        assert_eq!(faced.minimum_reader_version(), 39, "a box with faces");
        let json = faced.to_json().unwrap();
        assert!(json.contains(r#""faces":true"#), "{json}");

        let morph = doc(&format!("{cube},{word},{points}"), "");
        assert_eq!(morph.minimum_reader_version(), 39);
        let recipe = morph.resources.as_ref().unwrap()[2]
            .particles
            .clone()
            .unwrap();
        let m = recipe.morph.as_ref().expect("a morph");
        assert_eq!(m.from, "C");
        assert_eq!(m.count(), 1500);
        assert_eq!(m.spread(), 1.5);
        assert_eq!(m.size(), 0.02, "defaults fill what the recipe leaves out");
        assert_eq!(m.stagger(), 0.35);
        let json = morph.to_json().unwrap();
        assert!(
            json.contains(r#""morph":{"from":"C","to":"W","count":1500,"spread":1.5}"#),
            "{json}"
        );
        let back = ProjectMetadata::from_json(&json).unwrap();
        assert_eq!(back.resources.as_ref().unwrap()[2].particles, Some(recipe));

        let member = r#"{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
            "keyframes":[],"members":[{"id":"P","name":"Points","sortIndex":0,"kind":"drawing","isEnabled":true,
            "startTime":0,"duration":4,"resourceID":"M",
            "keyframes":[{"id":"K0","time":0,"progress":0,"transitionDuration":0},
                         {"id":"K1","time":4,"progress":1,"transitionDuration":4}]}]}"#;
        let keyed = doc("", member);
        assert_eq!(keyed.minimum_reader_version(), 39, "a member's progress");
        let stage = &keyed.layers.as_ref().unwrap()[0];
        let points = &stage.members.as_ref().unwrap()[0];
        assert_eq!(points.keyframes[1].progress, Some(1.0));
        assert!(keyed.to_json().unwrap().contains(r#""progress":1.0"#));
        let huge = ParticleMorph {
            count: Some(50_000),
            ..Default::default()
        };
        assert_eq!(
            huge.count(),
            ParticleMorph::MAX_COUNT,
            "the count is capped"
        );
    }

    #[test]
    fn a_worn_picture_is_stamped_thirty_eight() {
        let doc = |binding: &str| {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"P","name":"Worn","createdAt":0,"state":"recorded","trimStart":0,
                    "trimEnd":2,"videoDuration":2,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":320,"canvasHeight":320}},
                    "resources":[
                      {{"id":"S","kind":"image","filename":"label.png","displayName":"Label","addedAt":0}},
                      {{"id":"M","kind":"model","filename":"vase.glb","displayName":"Vase","addedAt":0,
                        "materials":{{"Body":{binding}}}}}],
                    "layers":[]}}"#
            ))
            .expect("decodes")
        };
        let screen = doc(r#"{"resourceID":"S","roughness":0.3}"#);
        let body = |m: &ProjectMetadata| {
            m.resources.as_ref().unwrap()[1].materials.as_ref().unwrap()["Body"].clone()
        };
        assert_eq!(body(&screen).mode(), SurfaceMode::Screen);
        assert_eq!(screen.minimum_reader_version(), 32);

        let worn = doc(
            r#"{"resourceID":"S","mode":"surface","roughness":0.3,"repeat":[3,1],"offset":[0.25,0]}"#,
        );
        let b = body(&worn);
        assert_eq!(b.mode(), SurfaceMode::Surface);
        assert_eq!(b.repeat(), [3.0, 1.0]);
        assert_eq!(b.offset(), [0.25, 0.0]);
        assert_eq!(worn.minimum_reader_version(), 38);
        let json = worn.to_json().unwrap();
        assert!(json.contains(r#""mode":"surface""#), "{json}");

        // A finish WORD (rung 44) round-trips as written, known or not;
        // only a known one is a `Finish`, and each word's recipe is the
        // settled thing it names.
        let glass = doc(r#"{"colorHex":"88CCFF","finish":"glass"}"#);
        let gb = body(&glass);
        assert_eq!(gb.finish_name(), Some("glass"));
        assert_eq!(gb.finish(), Some(Finish::Glass));
        assert!(gb.needs_rung_44());
        assert_eq!(glass.minimum_reader_version(), 44);
        let glass_json = glass.to_json().unwrap();
        assert!(glass_json.contains(r#""finish":"glass""#), "{glass_json}");
        let typo = body(&doc(r#"{"finish":"chrom"}"#));
        assert_eq!(typo.finish_name(), Some("chrom"));
        assert_eq!(typo.finish(), None);
        assert!(body(&screen).finish_name().is_none());
        for (name, finish) in Finish::NAMES.iter().zip(Finish::ALL) {
            assert_eq!(Finish::parse(name), Some(finish), "{name}");
            assert_eq!(finish.name(), *name);
            let r = finish.recipe();
            for v in [
                r.metallic,
                r.roughness,
                r.clearcoat,
                r.clearcoat_roughness,
                r.anisotropy,
                r.specular,
                r.transmission,
            ] {
                assert!((0.0..=1.0).contains(&v), "{name}: {v}");
            }
            assert!((1.0..=2.5).contains(&r.ior), "{name}: ior {}", r.ior);
        }
        assert_eq!(Finish::Chrome.recipe().metallic, 1.0);
        assert!(Finish::Chrome.recipe().roughness < Finish::Brushed.recipe().roughness);
        assert!(Finish::Brushed.recipe().anisotropy > 0.5);
        assert_eq!(Finish::Matte.recipe().metallic, 0.0);
        assert!(Finish::Lacquer.recipe().clearcoat > 0.9);
        assert!(Finish::Glass.recipe().transmission > 0.9);
        assert!(Finish::Frosted.recipe().roughness > Finish::Glass.recipe().roughness);
        assert!(Finish::Glass.recipe().ior > 1.0 && Finish::Chrome.recipe().ior == 1.0);
        assert!(Finish::Rubber.recipe().specular < Finish::Gloss.recipe().specular);

        // The floor words (rung 45): each parses to itself, none catches
        // nothing, and from satin up the mirror grows clearer.
        for (name, floor) in Floor::NAMES.iter().zip(Floor::ALL) {
            assert_eq!(Floor::parse(name), Some(floor), "{name}");
            assert_eq!(floor.name(), *name);
        }
        assert_eq!(Floor::parse("table"), None);
        assert_eq!(Floor::None.recipe().shadow, 0.0);
        assert_eq!(Floor::Matte.recipe().reflection, 0.0);
        assert!(Floor::Matte.recipe().shadow > 0.0);
        assert!(Floor::Satin.recipe().reflection < Floor::Glossy.recipe().reflection);
        assert!(Floor::Glossy.recipe().reflection < Floor::Mirror.recipe().reflection);
        assert!(Floor::Satin.recipe().blur > Floor::Glossy.recipe().blur);
        assert_eq!(Floor::Mirror.recipe().blur, 0.0);
        assert!(json.contains(r#""repeat":[3.0,1.0]"#), "{json}");
        let back = ProjectMetadata::from_json(&json).unwrap();
        assert_eq!(body(&back), b, "the wear survives the round trip");

        let odd = doc(r#"{"resourceID":"S","mode":"glossy"}"#);
        assert_eq!(
            body(&odd).mode(),
            SurfaceMode::Screen,
            "an unknown mode is a screen"
        );
        assert_eq!(body(&odd).mode_name(), Some("glossy"));
        assert_eq!(
            odd.minimum_reader_version(),
            38,
            "but it is still written, so the rung holds"
        );
        let tiled = doc(r#"{"resourceID":"S","repeat":[2,2]}"#);
        assert_eq!(tiled.minimum_reader_version(), 38);
        assert_eq!(body(&tiled).repeat(), [2.0, 2.0]);
        assert_eq!(body(&screen).repeat(), [1.0, 1.0]);
    }

    /// A floor word (rung 45) rides the stage through lowering — on the
    /// first member the renderers read — and comes back on the stage
    /// layer alone when lifted; the head member never carries it.
    #[test]
    fn a_floor_rides_the_stage_through_lowering() {
        let meta = ProjectMetadata::from_json(
            r#"{"id":"P","name":"Floor","createdAt":0,"state":"recorded",
                "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{"canvasWidth":320,"canvasHeight":320},
                "resources":[{"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
                    "recipe":{"parts":[{"slot":"Cube","shape":{"box":{"size":[0.6,0.6,0.6]}}}]}}],
                "layers":[{"id":"S","name":"bench","sortIndex":0,"kind":"stage","floor":"glossy",
                    "isEnabled":true,"startTime":0,"duration":4,"keyframes":[],
                    "members":[{"id":"C","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,
                        "startTime":0,"duration":4,"resourceID":"CUBE","keyframes":[]}]}]}"#,
        )
        .expect("decodes");
        assert_eq!(meta.minimum_reader_version(), 45);
        let lowered = meta.lowered();
        let flat = lowered.layers.as_deref().unwrap();
        assert_eq!(flat.len(), 2);
        assert_eq!(
            flat[0].floor.as_deref(),
            Some("glossy"),
            "the first member carries the floor"
        );
        assert_eq!(flat[0].stage.as_deref(), Some("S"));
        assert_eq!(flat[1].floor, None, "a member does not");
        let lifted = lowered.lifted();
        let layers = lifted.layers.as_deref().unwrap();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].kind, ProjectLayerKind::Stage);
        assert_eq!(layers[0].floor.as_deref(), Some("glossy"));
        let members = layers[0].members.as_deref().unwrap();
        assert!(
            members.iter().all(|m| m.floor.is_none()),
            "the head never carries the floor"
        );
        let json = lifted.to_json().unwrap();
        assert!(json.contains(r#""floor":"glossy""#), "{json}");
    }

    #[test]
    fn a_project_is_stamped_by_what_it_uses() {
        let meta = |body: &str| -> ProjectMetadata {
            ProjectMetadata::from_json(&format!(
                r#"{{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v",
                     "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
                     "videoDuration":0,"subtitles":[],
                     "compositionSettings":{{"canvasWidth":1920,"canvasHeight":1080}},
                     {body}}}"#
            ))
            .expect("fixture")
        };
        let layer = |keyframe: &str| {
            format!(
                r#""layers":[{{"id":"L","name":"l","sortIndex":0,"kind":"video",
                   "isEnabled":true,"startTime":0,"duration":1,
                   "keyframes":[{{"id":"K","time":0,"transitionDuration":0.5{keyframe}}}]}}]"#
            )
        };

        assert_eq!(
            meta(&layer("")).minimum_reader_version(),
            1,
            "plain project"
        );
        assert_eq!(
            meta(&layer(r#","motionPath":{"pathResourceID":"P"}"#)).minimum_reader_version(),
            2
        );
        assert_eq!(
            meta(
                r#""resources":[{"id":"R","kind":"image","filename":"a.png",
                  "displayName":"a","addedAt":0,"sprite":{"columns":2,"rows":2}}]"#
            )
            .minimum_reader_version(),
            3
        );
        assert_eq!(
            meta(&layer(
                r#","gradient":{"kind":"linear",
                    "stops":[{"colorHex":"FF0000","at":0},{"colorHex":"0000FF","at":1}],
                    "start":[0,0],"end":[1,1]}"#
            ))
            .minimum_reader_version(),
            4
        );
        assert_eq!(
            meta(&layer(r#","resourceID":"R2""#)).minimum_reader_version(),
            5
        );
        assert_eq!(
            meta(&layer(r#","viewport":[0,0,1,1]"#)).minimum_reader_version(),
            6
        );
        assert_eq!(
            meta(&layer(r#","placement":{"height":540,"anchor":"center"}"#))
                .minimum_reader_version(),
            7
        );

        // The ladder is highest-wins: a project using both is stamped by the
        // newer feature, or an older reader would open it and destroy that one.
        assert_eq!(
            meta(&layer(
                r#","viewport":[0,0,1,1],"placement":{"height":540,"anchor":"center"}"#
            ))
            .minimum_reader_version(),
            7
        );

        // Motion blur is a LAYER field, not a keyframe one, and claims 10:
        // dropped by an older reader's save, the shot silently goes sharp.
        assert_eq!(
            meta(
                r#""layers":[{"id":"L","name":"Clip","sortIndex":0,"kind":"video",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "motionBlur":{"shutter":0.5},"keyframes":[]}]"#
            )
            .minimum_reader_version(),
            10
        );

        // A grade claims 11 — dropped, the look silently reverts — and it
        // outranks blur on the same project (highest-wins).
        assert_eq!(
            meta(
                r#""layers":[{"id":"L","name":"Clip","sortIndex":0,"kind":"video",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "motionBlur":{"shutter":0.5},
                     "adjustments":{"saturation":0},"keyframes":[]}]"#
            )
            .minimum_reader_version(),
            11
        );
        assert_eq!(
            meta(&layer(r#","saturation":0.5"#)).minimum_reader_version(),
            11,
            "and a keyframed grade field claims it too"
        );

        // A blend mode claims 12: dropped, a screen-blended glow becomes an
        // opaque black card over the footage.
        assert_eq!(
            meta(
                r#""layers":[{"id":"L","name":"Glow","sortIndex":0,"kind":"image",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "blendMode":"screen","keyframes":[]}]"#
            )
            .minimum_reader_version(),
            12
        );

        // A mask claims 13: dropped, the porthole vanishes and the full
        // rectangle floods back. The invert flag alone claims it too — a
        // reader that saves it off flips a hole into a window.
        assert_eq!(
            meta(
                r#""layers":[{"id":"L","name":"Clip","sortIndex":0,"kind":"video",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "maskResourceID":"M","keyframes":[]}]"#
            )
            .minimum_reader_version(),
            13
        );
        assert_eq!(
            meta(
                r#""layers":[{"id":"L","name":"Clip","sortIndex":0,"kind":"video",
                     "isEnabled":true,"startTime":0,"duration":4,
                     "maskInverted":true,"keyframes":[]}]"#
            )
            .minimum_reader_version(),
            13
        );

        // A mask that MOVES claims 14: dropped, the window parks.
        assert_eq!(
            meta(&layer(r#","maskRotation":45"#)).minimum_reader_version(),
            14
        );
        assert_eq!(
            meta(&layer(r#","maskOffsetX":-320"#)).minimum_reader_version(),
            14
        );
        // 24: image effects, as a keyframe track or a layer constant.
        assert_eq!(meta(&layer(r#","blur":4"#)).minimum_reader_version(), 24);
        assert_eq!(meta(&layer(r#","glow":0.5"#)).minimum_reader_version(), 24);
        assert_eq!(
            meta(&layer(r#","vignette":0.5"#)).minimum_reader_version(),
            24
        );
        let mut with_effects = meta(&layer(""));
        with_effects.layers.as_mut().unwrap()[0].effects = Some(LayerEffects {
            sharpen: Some(0.5),
            ..Default::default()
        });
        assert_eq!(with_effects.minimum_reader_version(), 24);
        let mut empty_block = meta(&layer(""));
        empty_block.layers.as_mut().unwrap()[0].effects = Some(LayerEffects::default());
        assert_eq!(
            empty_block.minimum_reader_version(),
            meta(&layer("")).minimum_reader_version(),
            "an empty block claims nothing"
        );
        // 25: a transition of a newer kind, on a keyframe swap or a layer's edge.
        assert_eq!(
            meta(&layer(r#","transition":{"kind":"glitch","duration":0.5}"#))
                .minimum_reader_version(),
            25
        );
        assert_eq!(
            meta(&layer(r#","transition":{"kind":"wipe","duration":0.5}"#))
                .minimum_reader_version(),
            9,
            "the five original kinds stay at 9"
        );
        let mut edged = meta(&layer(""));
        edged.layers.as_mut().unwrap()[0].transition_in = Some(LayerTransition {
            kind: TransitionKind::BlurDissolve,
            from: None,
            duration: 0.4,
            easing: None,
        });
        assert_eq!(edged.minimum_reader_version(), 25);
        // 26: a follow rule, or a pointer track.
        let mut following = meta(&layer(""));
        following.layers.as_mut().unwrap()[0].follow = Some(Follow::default());
        assert_eq!(following.minimum_reader_version(), 26);
        let mut tracked = meta(&layer(""));
        tracked.resources.get_or_insert_with(Vec::new).push(
            serde_json::from_value(serde_json::json!({
                "id": "REC", "kind": "video", "filename": "rec.mp4", "displayName": "rec", "addedAt": 0,
                "pointer": {"samples": [[0.0, 0.5, 0.5]], "clicks": []}
            }))
            .unwrap(),
        );
        assert_eq!(tracked.minimum_reader_version(), 26);
        // 27: extruded type on a caption style.
        let mut extruded = meta(&layer(""));
        extruded.layers.as_mut().unwrap()[0].caption_style = Some(SubtitleStyle {
            depth: Some(TextDepth::default()),
            ..Default::default()
        });
        assert_eq!(extruded.minimum_reader_version(), 27);

        // 28: a kinetic reveal mode, on a style or as the composition default.
        let mut kinetic = meta(&layer(""));
        kinetic.layers.as_mut().unwrap()[0].caption_style = Some(SubtitleStyle {
            reveal: Some(TextReveal {
                mode: RevealMode::Tumble,
                ..full_reveal_for_tests()
            }),
            ..Default::default()
        });
        assert_eq!(kinetic.minimum_reader_version(), 28);
        let mut defaulted = meta(&layer(""));
        defaulted.composition_settings.subtitle_reveal = Some(TextReveal {
            mode: RevealMode::Flip,
            ..full_reveal_for_tests()
        });
        assert_eq!(defaulted.minimum_reader_version(), 28);

        // 29: a model kind, on a resource or a layer.
        let mut modelled = meta(&layer(""));
        modelled.layers.as_mut().unwrap()[0].kind = ProjectLayerKind::Model;
        assert_eq!(modelled.minimum_reader_version(), 29);

        // 30: a stage on a layer.
        let mut staged = meta(&layer(""));
        staged.layers.as_mut().unwrap()[0].stage = Some("hero".into());
        assert_eq!(staged.minimum_reader_version(), 30);

        // 31: a stage member placed across the stage.
        staged.layers.as_mut().unwrap()[0].keyframes[0].stage_offset = Some([1.0, 0.0]);
        assert_eq!(staged.minimum_reader_version(), 31);

        // 32: a slot binding in the object form with a colour or a
        // finish; a picture binding alone stays at 29.
        let model = |materials: &str| {
            meta(&format!(
                r#""resources":[{{"id":"M","kind":"model","filename":"body.glb",
                     "displayName":"Body","addedAt":0,"materials":{materials}}}],
                     "layers":[]"#
            ))
        };
        assert_eq!(
            model(r#"{"Body":"@accent","Screen":{"resourceID":"S"}}"#).minimum_reader_version(),
            29
        );
        assert_eq!(
            model(r#"{"Body":{"metallic":1}}"#).minimum_reader_version(),
            32
        );
        assert_eq!(
            model(r#"{"Body":{"colorHex":"@accent","roughness":0.2}}"#).minimum_reader_version(),
            32
        );
        // 44: a finish WORD on a slot, whatever else the binding says.
        assert_eq!(
            model(r#"{"Body":{"finish":"chrome"}}"#).minimum_reader_version(),
            44
        );
        assert_eq!(
            model(r#"{"Screen":{"resourceID":"S","finish":"glass"}}"#).minimum_reader_version(),
            44
        );
        // 46: a picture of the world as the environment.
        let mut pictured = meta(
            r#""resources":[{"id":"PANO","kind":"image","filename":"room.jpg","displayName":"Room","addedAt":0,
                "pixelWidth":2048,"pixelHeight":1024}],"layers":[]"#,
        );
        pictured.composition_settings.environment = Some(SceneEnvironment {
            preset: String::new(),
            resource_id: Some("PANO".into()),
            intensity: Some(1.2),
            rotation: None,
        });
        assert_eq!(pictured.minimum_reader_version(), 46);
        let env = pictured.composition_settings.environment.as_ref().unwrap();
        assert_eq!(env.resource_id.as_deref(), Some("PANO"));
        assert!(env.preset.is_empty());
        assert!(env.is_known(), "a picture alone is an environment");
        let json = pictured.to_json().unwrap();
        assert!(
            json.contains(r#""environment":{"resourceID":"PANO","intensity":1.2}"#),
            "{json}"
        );

        // 45: a floor WORD on a stage layer.
        let floored = meta(
            r#""layers":[{"id":"S","name":"bench","sortIndex":0,"kind":"stage","floor":"glossy",
                 "isEnabled":true,"startTime":0,"duration":4,"members":[],"keyframes":[]}]"#,
        );
        assert_eq!(floored.minimum_reader_version(), 45);

        // 33: a stage as one layer, a kind.
        let staged = meta(
            r#""layers":[{"id":"S","name":"bench","sortIndex":0,"kind":"stage",
                 "isEnabled":true,"startTime":0,"duration":4,"members":[],"keyframes":[]}]"#,
        );
        assert_eq!(staged.minimum_reader_version(), 33);

        // 34: a generated body — a recipe in place of a file.
        let generated = meta(
            r#""resources":[{"id":"T","kind":"model","filename":"","displayName":"Title",
                 "addedAt":0,"recipe":{"text":{"text":"Hello","bold":true,"depth":0.3}}}],
                 "layers":[]"#,
        );
        assert_eq!(generated.minimum_reader_version(), 34);

        // 35: a scene environment in the settings.
        let mut lit = meta(r#""resources":[],"layers":[]"#);
        lit.composition_settings.environment = Some(SceneEnvironment {
            preset: "studio".into(),
            resource_id: None,
            intensity: Some(1.2),
            rotation: None,
        });
        assert_eq!(lit.minimum_reader_version(), 35);
        let json = lit.to_json().expect("encode");
        assert!(
            json.contains(r#""environment":{"preset":"studio","intensity":1.2}"#),
            "{json}"
        );

        // 36: a particle system, a resource kind.
        let sparks = meta(
            r#""resources":[{"id":"P","kind":"particles","filename":"","displayName":"Sparks",
                 "addedAt":0,"particles":{"rate":80,"burst":40,"colors":["@accent","FFFFFF"],
                 "shape":"square"}}],"layers":[]"#,
        );
        assert_eq!(sparks.minimum_reader_version(), 36);
        let recipe = sparks.resources.as_ref().unwrap()[0]
            .particles
            .clone()
            .unwrap();
        assert_eq!(recipe.rate(), 80.0);
        assert_eq!(recipe.burst(), 40);
        assert_eq!(recipe.shape(), "square");
        assert_eq!(
            recipe.life(),
            [1.0, 2.0],
            "defaults fill what the recipe leaves out"
        );
        assert!(sparks.to_json().unwrap().contains(
            r#""particles":{"rate":80.0,"burst":40,"colors":["@accent","FFFFFF"],"shape":"square"}"#
        ));

        // 37: a parts body, a recipe variant.
        let stand = meta(
            r#""resources":[{"id":"S","kind":"model","filename":"","displayName":"Stand","addedAt":0,
                 "recipe":{"parts":[
                   {"slot":"Base","shape":{"cylinder":{"radius":0.6,"height":0.1}},"position":[0,-0.5,0]},
                   {"shape":{"sphere":{"radius":0.3,"segments":24}},"position":[0,0.4,0],"rotation":[0,45,0],"scale":1.5},
                   {"slot":"Plate","shape":{"extrude":{"path":[[-0.5,-0.3],[0.5,-0.3],[0.5,0.3],[-0.5,0.3]],"depth":0.05}}}]}}],
                 "layers":[]"#,
        );
        assert_eq!(stand.minimum_reader_version(), 37);
        let Some(BodyRecipe::Parts(parts)) = stand.resources.as_ref().unwrap()[0].recipe.clone()
        else {
            panic!("a parts recipe");
        };
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0].slot(), "Base");
        assert_eq!(parts[1].slot(), "Body", "a part without a slot is the Body");
        assert!(matches!(
            parts[1].shape,
            PartShape::Sphere(SphereShape {
                segments: Some(24),
                ..
            })
        ));
        let json = stand.to_json().unwrap();
        assert!(
            json.contains(r#""shape":{"cylinder":{"radius":0.6,"height":0.1}}"#),
            "{json}"
        );
        assert!(
            json.contains(r#""rotation":[0.0,45.0,0.0],"scale":1.5"#),
            "{json}"
        );
        let back = ProjectMetadata::from_json(&json).expect("decode");
        assert_eq!(
            back.resources.as_ref().unwrap()[0].recipe,
            stand.resources.as_ref().unwrap()[0].recipe,
            "a parts recipe survives the round trip"
        );
        let body = generated.resources.as_ref().unwrap()[0]
            .recipe
            .clone()
            .unwrap();
        let BodyRecipe::Text(text) = body else {
            panic!("a text recipe");
        };
        assert_eq!(text.text, "Hello");
        assert_eq!(text.bold, Some(true));
        assert_eq!(text.depth(), 0.3);
        assert_eq!(text.size(), 1.0);
        let json = generated.to_json().expect("encode");
        assert!(
            json.contains(r#""recipe":{"text":{"text":"Hello","bold":true,"depth":0.3}}"#),
            "{json}"
        );

        // A device recipe: the body `promo device` writes, without the file.
        let device = meta(
            r#""resources":[{"id":"D","kind":"model","filename":"","displayName":"Phone",
                 "addedAt":0,"recipe":{"device":{"kind":"phone"}}}],"layers":[]"#,
        );
        assert_eq!(device.minimum_reader_version(), 34);
        let Some(BodyRecipe::Device(body)) = device.resources.as_ref().unwrap()[0].recipe.clone()
        else {
            panic!("a device recipe");
        };
        assert!(body.is_known());
        assert!(device
            .to_json()
            .unwrap()
            .contains(r#""recipe":{"device":{"kind":"phone"}}"#));
    }

    /// A stage layer lowers to the flat form the renderers walk: the
    /// stage layer becomes a resource-less model-kind first member naming
    /// the stage by its id, its members follow it naming the same stage,
    /// z-order is kept with fresh sort indices — and the document itself
    /// keeps the nested form on the wire. A flat document lowers to itself.
    #[test]
    fn a_stage_layer_lowers_to_the_flat_form() {
        let doc = ProjectMetadata::from_json(
            r#"{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v",
                 "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
                 "videoDuration":0,"subtitles":[],
                 "compositionSettings":{"canvasWidth":1920,"canvasHeight":1080},
                 "resources":[{"id":"M","kind":"model","filename":"body.glb",
                   "displayName":"Body","addedAt":0}],
                 "layers":[
                   {"id":"T","name":"Title","sortIndex":7,"kind":"caption","isEnabled":true,
                    "startTime":0,"duration":4,"captionText":"Hi","keyframes":[]},
                   {"id":"B","name":"Backdrop","sortIndex":0,"kind":"background","isEnabled":true,
                    "startTime":0,"keyframes":[]},
                   {"id":"S","name":"bench","sortIndex":3,"kind":"stage","isEnabled":true,
                    "startTime":0,"duration":4,"fadeIn":0.5,
                    "keyframes":[{"id":"K","time":0,"transitionDuration":0,
                       "camera":{"yaw":-14,"pitch":12},"light":{"yaw":-70},
                       "placement":{"height":520,"anchor":"center"}}],
                    "members":[
                      {"id":"R","name":"Right","sortIndex":9,"kind":"model","isEnabled":true,
                       "startTime":0,"duration":4,"resourceID":"M",
                       "keyframes":[{"id":"K2","time":0,"transitionDuration":0,"stageOffset":[1.5,0],
                          "camera":{"yaw":20}}]},
                      {"id":"L","name":"Left","sortIndex":2,"kind":"model","isEnabled":true,
                       "startTime":0,"duration":4,"resourceID":"M",
                       "keyframes":[{"id":"K1","time":0,"transitionDuration":0,"stageOffset":[-1.5,0]}]}]}]}"#,
        )
        .expect("fixture");
        let flat = doc.lowered();
        let layers = flat.layers.as_deref().unwrap();
        let ids: Vec<&str> = layers.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(
            ids,
            ["B", "S", "L", "R", "T"],
            "z-order kept, members right behind their stage"
        );
        let sort: Vec<i64> = layers.iter().map(|l| l.sort_index).collect();
        assert_eq!(sort, [0, 1, 2, 3, 4]);
        let owner = &layers[1];
        assert_eq!(owner.kind, ProjectLayerKind::Model);
        assert_eq!(owner.resource_id, None);
        assert_eq!(owner.stage.as_deref(), Some("S"));
        assert!(owner.members.is_none());
        assert_eq!(owner.fade_in, Some(0.5));
        assert_eq!(
            owner.keyframes[0].camera.as_ref().and_then(|c| c.yaw),
            Some(-14.0)
        );
        assert_eq!(owner.keyframes[0].light.and_then(|l| l.yaw), Some(-70.0));
        for member in &layers[2..4] {
            assert_eq!(member.stage.as_deref(), Some("S"));
            assert!(member.members.is_none());
        }
        assert_eq!(
            layers[3].keyframes[0].camera.as_ref().and_then(|c| c.yaw),
            Some(20.0),
            "a member keeps its own turn"
        );
        // The wire keeps the nested form; the flat form lowers to itself.
        let json = doc.to_json().expect("encode");
        assert!(
            json.contains(r#""kind":"stage""#) && json.contains(r#""members":["#),
            "{json}"
        );
        assert_eq!(flat.lowered(), flat);
        assert_eq!(doc.minimum_reader_version(), 33);
        assert_eq!(
            flat.minimum_reader_version(),
            31,
            "the flat form is what rung 30/31 readers draw"
        );
    }

    /// A flat stage lifts into one stage layer: the first member's id,
    /// timing, fades and picture-side keyframe fields become the stage
    /// layer's, that member follows inside under a derived id with only its
    /// body and world fields, the other members follow unchanged, and a
    /// document already in the one-layer form lifts to itself. Lowering the
    /// lift gives the flat walk back, one layer longer for the owner.
    /// A member's `motionPath` is its ROUTE (rung 40). Lifting a flat
    /// stage must not scrub it off the first member, or opening a project
    /// deletes the flight and the next save makes that permanent.
    #[test]
    fn lifting_keeps_a_members_route_and_progress() {
        let meta = ProjectMetadata::from_json(
            r#"{"id":"P","name":"Flat","createdAt":0,"state":"recorded","trimStart":0,"trimEnd":4,
                "videoDuration":4,"subtitles":[],"compositionSettings":{"canvasWidth":320,"canvasHeight":320},
                "resources":[{"id":"R","kind":"path","filename":"","displayName":"Arc","addedAt":0,
                              "route":{"points":[[0,0,0],[1,1,0],[2,0,0]]}}],
                "layers":[
                  {"id":"A","name":"Vase","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,
                   "duration":4,"resourceID":"M","stage":"bench",
                   "keyframes":[{"id":"K0","time":0,"stageOffset":[0,0],"transitionDuration":0},
                                {"id":"K1","time":4,"stageOffset":[1,0],
                                 "motionPath":{"pathResourceID":"R"},"transitionDuration":4}]},
                  {"id":"B","name":"Points","sortIndex":1,"kind":"drawing","isEnabled":true,"startTime":0,
                   "duration":4,"resourceID":"M2","stage":"bench",
                   "keyframes":[{"id":"P0","time":0,"progress":0,"transitionDuration":0}]}]}"#,
        )
        .expect("decodes");
        let lifted = meta.lifted();
        let stage = &lifted.layers.as_ref().unwrap()[0];
        let members = stage.members.as_ref().expect("members");
        let first = &members[0];
        assert!(
            first.keyframes.iter().any(|k| k.motion_path.is_some()),
            "the first member keeps its route: {:?}",
            first.keyframes
        );
        assert!(
            members[1].keyframes.iter().any(|k| k.progress.is_some()),
            "a morph member keeps its progress"
        );
    }

    #[test]
    fn a_flat_stage_lifts_to_one_layer() {
        let doc = ProjectMetadata::from_json(
            r#"{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v",
                 "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
                 "videoDuration":0,"subtitles":[],
                 "compositionSettings":{"canvasWidth":1920,"canvasHeight":1080},
                 "resources":[{"id":"M","kind":"model","filename":"body.glb",
                   "displayName":"Body","addedAt":0}],
                 "layers":[
                   {"id":"B","name":"Backdrop","sortIndex":0,"kind":"background","isEnabled":true,
                    "startTime":0,"keyframes":[]},
                   {"id":"L","name":"Left","sortIndex":1,"kind":"model","isEnabled":true,"stage":"bench",
                    "startTime":0,"duration":4,"resourceID":"M","fadeIn":0.5,
                    "keyframes":[{"id":"K1","time":0,"transitionDuration":0,
                       "camera":{"yaw":-14,"pitch":12},"light":{"yaw":-70},
                       "placement":{"height":520,"anchor":"center"},"stageOffset":[-1.5,0]}]},
                   {"id":"R","name":"Right","sortIndex":2,"kind":"model","isEnabled":true,"stage":"bench",
                    "startTime":0,"duration":4,"resourceID":"M",
                    "keyframes":[{"id":"K2","time":0,"transitionDuration":0,"stageOffset":[1.5,0],
                       "camera":{"yaw":20}}]},
                   {"id":"T","name":"Title","sortIndex":3,"kind":"caption","isEnabled":true,
                    "startTime":0,"duration":4,"captionText":"Hi","keyframes":[]}]}"#,
        )
        .expect("fixture");
        let lifted = doc.lifted();
        let layers = lifted.layers.as_deref().unwrap();
        let ids: Vec<&str> = layers.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(
            ids,
            ["B", "L", "T"],
            "the stage stands where its first member stood, under its id"
        );
        let stage = &layers[1];
        assert_eq!(stage.kind, ProjectLayerKind::Stage);
        assert_eq!(stage.name, "bench");
        assert_eq!(stage.stage, None);
        assert_eq!(stage.resource_id, None);
        assert_eq!(stage.fade_in, Some(0.5));
        assert_eq!(stage.keyframes.len(), 1);
        assert_eq!(stage.keyframes[0].id, "K1");
        assert_eq!(
            stage.keyframes[0].camera.as_ref().and_then(|c| c.yaw),
            Some(-14.0)
        );
        assert!(stage.keyframes[0].placement.is_some());
        assert_eq!(
            stage.keyframes[0].stage_offset, None,
            "the world fields left the stage layer"
        );
        let members = stage.members.as_deref().unwrap();
        assert_eq!(members.len(), 2);
        let head = &members[0];
        assert_ne!(head.id, "L");
        assert_eq!(head.id.len(), 36, "a UUID-shaped derived id: {}", head.id);
        assert_eq!(head.kind, ProjectLayerKind::Model);
        assert_eq!(head.resource_id.as_deref(), Some("M"));
        assert_eq!(head.fade_in, None);
        assert_eq!(head.stage, None);
        assert_eq!(head.keyframes.len(), 1);
        assert_eq!(head.keyframes[0].stage_offset, Some([-1.5, 0.0]));
        assert_eq!(
            head.keyframes[0].camera, None,
            "the first member had no turn of its own"
        );
        assert!(head.keyframes[0].placement.is_none());
        assert_eq!(members[1].id, "R");
        assert_eq!(
            members[1].keyframes[0].camera.as_ref().and_then(|c| c.yaw),
            Some(20.0)
        );
        assert_eq!(lifted.minimum_reader_version(), 33);
        assert_eq!(
            lifted.lifted(),
            lifted,
            "the one-layer form lifts to itself"
        );
        assert_eq!(doc.lifted(), lifted, "lifting is stable");
        let walk = lifted.lowered();
        assert_eq!(
            walk.layers.as_deref().unwrap().len(),
            5,
            "owner + two members + two plain layers"
        );
    }

    /// Lower, then lift: the one-layer form comes back with its members and
    /// no phantom for the camera row — the round trip the app's stage
    /// projection edits through.
    #[test]
    fn lowering_then_lifting_a_stage_layer_is_a_round_trip() {
        let doc = ProjectMetadata::from_json(
            r#"{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v",
                 "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
                 "videoDuration":0,"subtitles":[],
                 "compositionSettings":{"canvasWidth":1920,"canvasHeight":1080},
                 "resources":[{"id":"M","kind":"model","filename":"body.glb",
                   "displayName":"Body","addedAt":0}],
                 "layers":[
                   {"id":"S","name":"bench","sortIndex":1,"kind":"stage","isEnabled":true,
                    "startTime":0,"duration":4,
                    "keyframes":[{"id":"K","time":0,"transitionDuration":0,
                       "camera":{"yaw":-14,"pitch":12},"placement":{"height":520,"anchor":"center"}}],
                    "members":[
                      {"id":"L","name":"Left","sortIndex":0,"kind":"model","isEnabled":true,
                       "startTime":0,"duration":4,"resourceID":"M",
                       "keyframes":[{"id":"K1","time":0,"transitionDuration":0,"stageOffset":[-1.5,0]}]},
                      {"id":"R","name":"Right","sortIndex":1,"kind":"model","isEnabled":true,
                       "startTime":0,"duration":4,"resourceID":"M",
                       "keyframes":[{"id":"K2","time":0,"transitionDuration":0,"stageOffset":[1.5,0],
                          "camera":{"yaw":20}}]}]},
                   {"id":"T","name":"Title","sortIndex":2,"kind":"caption","isEnabled":true,
                    "startTime":0,"duration":4,"captionText":"Hi","keyframes":[]}]}"#,
        )
        .expect("fixture");
        let back = doc.lowered().lifted();
        let layers = back.layers.as_deref().unwrap();
        assert_eq!(layers.len(), 2, "the stage and the title");
        let stage = &layers[0];
        assert_eq!(stage.id, "S");
        assert_eq!(stage.kind, ProjectLayerKind::Stage);
        assert_eq!(
            stage.keyframes[0].camera.as_ref().and_then(|c| c.yaw),
            Some(-14.0)
        );
        assert!(stage.keyframes[0].placement.is_some());
        let members = stage.members.as_deref().unwrap();
        let ids: Vec<&str> = members.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["L", "R"], "no phantom for the camera row");
        assert_eq!(members[0].keyframes[0].stage_offset, Some([-1.5, 0.0]));
        assert_eq!(
            members[1].keyframes[0].camera.as_ref().and_then(|c| c.yaw),
            Some(20.0)
        );
        assert_eq!(layers[1].id, "T");
    }

    /// A binding's three wire forms decode to what they say and encode
    /// back without loss: the bare colour string stays a string, the
    /// picture object keeps `resourceID`, and a finish keeps every key it
    /// was given and no other.
    #[test]
    fn a_slot_binding_keeps_its_wire_form() {
        let doc = ProjectMetadata::from_json(
            r#"{"id":"AAAAAAAA-0000-0000-0000-00000000AAAA","name":"v",
                 "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
                 "videoDuration":0,"subtitles":[],
                 "compositionSettings":{"canvasWidth":1920,"canvasHeight":1080},
                 "resources":[{"id":"M","kind":"model","filename":"body.glb",
                   "displayName":"Body","addedAt":0,"materials":{
                     "Body":"@accent",
                     "Screen":{"resourceID":"S"},
                     "Trim":{"colorHex":"C0C0C0","metallic":1,"roughness":0.15},
                     "Base":{"roughness":0.9}}}],
                 "layers":[]}"#,
        )
        .expect("fixture");
        let materials = doc.resources.as_ref().unwrap()[0]
            .materials
            .clone()
            .unwrap();
        let body = &materials["Body"];
        assert_eq!(body.color_hex(), Some("@accent"));
        assert_eq!(body.resource_id(), None);
        assert!(!body.needs_rung_32());
        let screen = &materials["Screen"];
        assert_eq!(screen.resource_id(), Some("S"));
        assert_eq!(screen.color_hex(), None);
        assert!(!screen.needs_rung_32());
        let trim = &materials["Trim"];
        assert_eq!(trim.color_hex(), Some("C0C0C0"));
        assert_eq!(trim.metallic(), Some(1.0));
        assert_eq!(trim.roughness(), Some(0.15));
        let base = &materials["Base"];
        assert_eq!(base.color_hex(), None);
        assert_eq!(base.metallic(), None);
        assert_eq!(base.roughness(), Some(0.9));
        assert!(base.needs_rung_32());

        let json = doc.to_json().expect("encode");
        assert!(json.contains(r#""Body":"@accent""#), "{json}");
        assert!(json.contains(r#""Screen":{"resourceID":"S"}"#), "{json}");
        assert!(
            json.contains(r#""Trim":{"colorHex":"C0C0C0","metallic":1.0,"roughness":0.15}"#),
            "{json}"
        );
        assert!(json.contains(r#""Base":{"roughness":0.9}"#), "{json}");
        assert_eq!(doc.minimum_reader_version(), 32);
    }

    /// A new project must not be born carrying the pre-layer timeline, and
    /// the readers must treat its absence as "no legacy timeline" rather
    /// than as a project with no background and no transform.
    #[test]
    fn a_new_project_carries_no_legacy_timeline() {
        let settings = CompositionSettings::default();
        assert!(settings.video_keyframes.is_empty());
        assert!(settings.background_keyframes.is_empty());
    }

    /// Four hand-written sites decide whether a CompositionSettings field
    /// survives a save: the struct, the default, the wire it decodes from and
    /// the wire it encodes to. A field missing from the last one is dropped
    /// silently — the session that set it looks right and the reopen does not.
    #[test]
    fn the_new_caption_defaults_survive_a_round_trip() {
        let json = r#"{
            "canvasWidth": 1920, "canvasHeight": 1080,
            "subtitleAlignment": "trailing",
            "subtitleShadowOffset": [6, -4]
        }"#;
        let settings: CompositionSettings = serde_json::from_str(json).expect("decode");
        assert_eq!(settings.subtitle_alignment, SubtitleTextAlignment::Trailing);
        assert_eq!(settings.subtitle_shadow_offset, Some([6.0, -4.0]));

        let back: CompositionSettings =
            serde_json::from_str(&serde_json::to_string(&settings).expect("encode"))
                .expect("re-decode");
        assert_eq!(back.subtitle_alignment, SubtitleTextAlignment::Trailing);
        assert_eq!(back.subtitle_shadow_offset, Some([6.0, -4.0]));
    }

    /// An offset that was never set must stay unset, or every project made
    /// before the field existed gains a hard [0,0] drop and loses its shadow
    /// behind the glyphs.
    #[test]
    fn an_unset_shadow_offset_is_not_invented_on_save() {
        let settings = CompositionSettings::default();
        let encoded = serde_json::to_string(&settings).expect("encode");
        assert!(
            !encoded.contains("subtitleShadowOffset"),
            "an absent offset must not be written: {encoded}"
        );
    }

    /// The per-caption half of the same gap.
    #[test]
    fn a_caption_can_override_the_plate() {
        let style: SubtitleStyle =
            serde_json::from_str(r#"{"padding": 30, "cornerRadius": 4}"#).expect("style");
        assert_eq!(style.padding, Some(30.0));
        assert_eq!(style.corner_radius, Some(4.0));
        let back: SubtitleStyle =
            serde_json::from_str(&serde_json::to_string(&style).expect("encode"))
                .expect("re-decode");
        assert_eq!(back.padding, Some(30.0));
        assert_eq!(back.corner_radius, Some(4.0));
    }
}

#[cfg(test)]
mod caption_typography_tests {
    use super::*;

    /// Rung 18: caption typography in its own words. A keyframe `fontSize`
    /// or a caption `placement` — dropped by an older reader's save, the
    /// caption snaps back to zoom-as-points and margin position, so the
    /// file must refuse to open there instead.
    #[test]
    fn caption_font_size_and_placement_are_rung_18_and_round_trip() {
        let json = serde_json::json!({
            "id": "P", "name": "p", "createdAt": 0.0, "state": "recorded",
            "subtitles": [], "trimStart": 0.0, "trimEnd": 0.0,
            "videoDuration": 0.0,
            "compositionSettings": {},
            "layers": [{
                "id": "C", "name": "Headline", "sortIndex": 0,
                "kind": "caption", "isEnabled": true, "startTime": 0.0,
                "captionText": "Anchored",
                "captionStyle": {"placement": {"anchor": "bottom", "offset": [0.0, -40.0]}},
                "keyframes": [
                    {"id": "K", "time": 0.0, "fontSize": 72.0, "transitionDuration": 0.0}
                ]
            }]
        });
        let project = ProjectMetadata::from_json(&json.to_string()).expect("decodes");
        assert_eq!(project.minimum_reader_version(), 18);

        let layer = &project.layers.as_ref().unwrap()[0];
        assert_eq!(layer.keyframes[0].font_size, Some(72.0));
        let rule = layer
            .caption_style
            .as_ref()
            .and_then(|s| s.placement.as_ref())
            .expect("placement survives");
        assert_eq!(rule.anchor, Some(Anchor::Bottom));

        let out = project.to_json().expect("encodes");
        assert!(out.contains("fontSize"), "its own field on the wire");
        assert!(out.contains("placement"), "and the rule beside the margins");

        // Either field ALONE earns the rung.
        let only_size = serde_json::json!({
            "id": "P", "name": "p", "createdAt": 0.0, "state": "recorded",
            "subtitles": [], "trimStart": 0.0, "trimEnd": 0.0,
            "videoDuration": 0.0, "compositionSettings": {},
            "layers": [{
                "id": "C", "name": "H", "sortIndex": 0, "kind": "caption",
                "isEnabled": true, "startTime": 0.0,
                "keyframes": [{"id": "K", "time": 0.0, "fontSize": 60.0,
                               "transitionDuration": 0.0}]
            }]
        });
        let project = ProjectMetadata::from_json(&only_size.to_string()).expect("decodes");
        assert_eq!(project.minimum_reader_version(), 18);
    }
}

#[cfg(test)]
mod palette_tests {
    use super::*;

    /// The palette RESOURCE: rung 17, and the definition + selection field
    /// round-trip. `settings.palette` stays the materialized copy every
    /// resolver reads — that is the whole design.
    #[test]
    fn a_palette_resource_is_rung_17_and_round_trips() {
        let json = serde_json::json!({
            "id": "P", "name": "p", "createdAt": 0.0, "state": "recorded",
            "subtitles": [], "trimStart": 0.0, "trimEnd": 0.0,
            "videoDuration": 0.0,
            "compositionSettings": {"paletteResourceID": "CCCCCCCC-0000-4000-8000-000000000041"},
            "resources": [{
                "id": "CCCCCCCC-0000-4000-8000-000000000041",
                "kind": "palette", "filename": "", "displayName": "Studio",
                "addedAt": 0.0, "imageCuts": [],
                "disabledAudioTrackIndices": [],
                "palette": [
                    {"name": "canvas", "colorHex": "101014"},
                    {"name": "accent", "colorHex": "5B8CFF"}
                ]
            }],
            "layers": []
        });
        let project: ProjectMetadata =
            serde_json::from_value(json).expect("a palette resource decodes");
        assert_eq!(project.minimum_reader_version(), 17);
        let resource = &project.resources.as_deref().unwrap()[0];
        assert_eq!(resource.kind, ProjectResourceKind::Palette);
        assert_eq!(resource.palette.as_deref().unwrap().len(), 2);
        assert_eq!(
            project.composition_settings.palette_resource_id.as_deref(),
            Some("CCCCCCCC-0000-4000-8000-000000000041")
        );

        // And the fields survive a rewrite.
        let out = serde_json::to_value(&project).expect("serializes");
        assert_eq!(
            out["compositionSettings"]["paletteResourceID"],
            "CCCCCCCC-0000-4000-8000-000000000041"
        );
        assert_eq!(out["resources"][0]["palette"][1]["colorHex"], "5B8CFF");
    }

    #[test]
    fn a_palette_round_trips_and_resolves() {
        let json = r#"{"canvasWidth": 64, "canvasHeight": 64,
            "backgroundColorHex": "@ink",
            "palette": [{"name": "accent", "colorHex": "5B8CFF"},
                        {"name": "ink", "colorHex": "0B1020"}]}"#;
        let settings: CompositionSettings = serde_json::from_str(json).expect("settings");
        assert_eq!(settings.resolve_color("@accent"), "5B8CFF");
        // Case-insensitive: naming it `accent` and typing `@Accent` is the
        // same colour to a person, so it had better be to the renderer.
        assert_eq!(settings.resolve_color("@ACCENT"), "5B8CFF");
        // A literal is untouched, with or without the hash.
        assert_eq!(settings.resolve_color("FF0000"), "FF0000");
        assert_eq!(settings.resolve_color("#FF0000"), "#FF0000");
        // An unknown name passes through rather than becoming a colour
        // nobody chose; validation is what should name it.
        assert_eq!(settings.resolve_color("@nope"), "@nope");
        // And it survives the manual Wire round trip, which is the trap:
        // CompositionSettings has hand-written Serialize/Deserialize, so a
        // field added in only three of the four places would vanish on save.
        let back: CompositionSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(back.palette, settings.palette);
        assert_eq!(back.background_color_hex, "@ink");
    }

    #[test]
    fn a_project_without_a_palette_grows_no_key() {
        let settings: CompositionSettings =
            serde_json::from_str(r#"{"canvasWidth": 64, "canvasHeight": 64}"#).unwrap();
        assert!(settings.palette.is_none());
        assert!(!serde_json::to_string(&settings)
            .unwrap()
            .contains("palette"));
    }
}

#[cfg(test)]
mod sprite_tests {
    use super::*;

    fn sheet(columns: u32, rows: u32, frames: Option<u32>, fps: Option<f64>) -> SpriteSheet {
        SpriteSheet {
            columns,
            rows,
            frame_count: frames,
            fps,
            frame_durations: None,
        }
    }

    #[test]
    fn frames_run_left_to_right_then_down() {
        let s = sheet(3, 2, None, None);
        assert_eq!(s.frames(), 6);
        // Frame 0 is the top-left cell, one third wide and one half tall.
        assert_eq!(s.uv_rect(0), [0.0, 0.0, 1.0 / 3.0, 0.5]);
        // Frame 3 has wrapped onto the second row.
        assert_eq!(s.uv_rect(3), [0.0, 0.5, 1.0 / 3.0, 0.5]);
        assert_eq!(s.uv_rect(5), [2.0 / 3.0, 0.5, 1.0 / 3.0, 0.5]);
    }

    /// A sheet's last row is often short — 10 frames in a 4×3 grid. The count
    /// is what cycles, so the animation must not step into the two empty
    /// cells at the end and flash blank.
    #[test]
    fn a_short_last_row_cycles_on_the_count_not_the_grid() {
        let s = sheet(4, 3, Some(10), Some(10.0));
        assert_eq!(s.frames(), 10);
        assert_eq!(s.frame_at(0.9), 9, "last real frame");
        assert_eq!(s.frame_at(1.0), 0, "wraps past the empty cells");
        // A count bigger than the grid is a malformed sheet, not a licence to
        // sample outside the texture.
        assert_eq!(sheet(2, 2, Some(99), None).frames(), 4);
    }

    #[test]
    fn a_degenerate_sheet_still_renders_something() {
        let s = sheet(0, 0, Some(0), Some(0.0));
        assert_eq!(s.frames(), 1);
        assert_eq!(s.frame_at(5.0), 0);
        assert_eq!(s.uv_rect(0), [0.0, 0.0, 1.0, 1.0], "the whole image");
        assert!(s.cycle_duration() > 0.0, "no division by zero");
    }

    /// The reason the modulo is taken on the frame INDEX rather than on the
    /// time: an hour into a 12fps loop the index is 43200, exact in f64,
    /// while `elapsed % cycle` accumulates error in the remainder.
    #[test]
    fn a_long_running_loop_does_not_drift() {
        let s = sheet(4, 1, None, Some(12.0));
        assert_eq!(s.frame_at(3600.0), 0);
        assert_eq!(s.frame_at(3600.0 + 1.0 / 12.0), 1);
        assert_eq!(s.frame_at(3600.0 + 3.0 / 12.0), 3);
    }

    /// A GIF that holds one frame for a beat says so per frame. Averaging it
    /// into a single fps is what loses the hold, so the array wins when it is
    /// usable — and is ignored, not half-applied, when it is not.
    #[test]
    fn per_frame_durations_beat_a_uniform_rate_but_only_when_sound() {
        let mut s = sheet(3, 1, None, Some(10.0));
        s.frame_durations = Some(vec![1.0, 0.1, 0.1]);
        assert_eq!(s.frame_at(0.0), 0);
        assert_eq!(s.frame_at(0.99), 0, "still holding the first frame");
        assert_eq!(s.frame_at(1.05), 1);
        assert_eq!(s.frame_at(1.15), 2);
        assert_eq!(s.frame_at(1.25), 0, "wraps after 1.2s");
        assert!((s.cycle_duration() - 1.2).abs() < 1e-9);

        // Wrong length, or a zero, and the array is discarded whole.
        s.frame_durations = Some(vec![1.0, 0.1]);
        assert_eq!(s.frame_at(0.99), 9 % 3, "back to 10fps");
        s.frame_durations = Some(vec![1.0, 0.0, 0.1]);
        assert_eq!(s.frame_at(0.99), 9 % 3, "a zero-length frame is not a hold");
    }

    #[test]
    fn a_sprite_survives_a_round_trip_and_absent_stays_absent() {
        let json = r#"{"id":"R","kind":"image","filename":"walk.png",
            "displayName":"Walk","addedAt":0,"imageCuts":[],
            "disabledAudioTrackIndices":[],
            "sampling":"nearest",
            "sprite":{"columns":4,"rows":2,"frameCount":7,"fps":15}}"#;
        let resource: ProjectResource = serde_json::from_str(json).unwrap();
        let sprite = resource.sprite.clone().expect("sprite");
        assert_eq!(sprite.frames(), 7);
        assert_eq!(resource.sampling, Some(ResourceSampling::Nearest));
        let text = serde_json::to_string(&resource).unwrap();
        assert!(text.contains(r#""columns":4"#), "{text}");
        assert!(text.contains(r#""sampling":"nearest""#), "{text}");

        // An ordinary image writes neither key, so existing projects do not
        // grow fields the moment they are saved.
        let plain: ProjectResource = serde_json::from_str(
            r#"{"id":"R","kind":"image","filename":"a.png","displayName":"A",
                "addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[]}"#,
        )
        .unwrap();
        let text = serde_json::to_string(&plain).unwrap();
        assert!(!text.contains("sprite"), "{text}");
        assert!(!text.contains("sampling"), "{text}");
    }
}

// The machine schema delegates to the WIRE structs where the public type
// encodes through one: the wire struct carries the serde attributes, so its
// generated schema is the shape a file actually holds. SubtitleEntry is the
// legacy exception — always [] in an authored file — and answers a plain
// object rather than dignifying its migration shim with a shape.
impl schemars::JsonSchema for CompositionSettings {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "CompositionSettings".into()
    }
    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        CompositionSettingsWire::json_schema(generator)
    }
}

impl schemars::JsonSchema for SubtitleEntry {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SubtitleEntry".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({ "type": "object" })
    }
}
