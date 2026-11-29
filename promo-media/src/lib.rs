//! promo-media: codec I/O — the contract, the registry, and the backends.
//!
//! Every front end needs to read and write video, so this is the one place
//! that knows how. A backend implements [`DecoderBackend`] / [`EncoderBackend`]
//! and registers; callers ask the [`Registry`] and never name a codec library.
//!
//! Decoders hand frames over as [`GpuSurface`](promo_gpu::GpuSurface), which
//! `Compositor::import` already dispatches on — so a backend can return CPU
//! pixels today and a zero-copy platform surface later without touching a
//! single caller.

pub mod activity;
pub mod beats;
pub mod conformance;
pub mod dsp;
pub mod dynamics;
pub mod ffmpeg;
pub mod loudness;
pub mod lut;
pub mod proxy;
pub mod still;
pub mod words;

use promo_gpu::GpuSurface;
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("asset unsupported by this backend: {0}")]
    Unsupported(String),
    #[error("backend failure: {0}")]
    Backend(String),
    #[error("no backend can open {0}")]
    NoBackend(String),
    #[error("{0} is not available: {1}")]
    ToolMissing(&'static str, String),
}

/// What a codec backend can do — the engine negotiates per asset.
#[derive(Debug, Clone, Default)]
pub struct BackendCapabilities {
    pub name: &'static str,
    pub hardware_accelerated: bool,
    pub max_width: u32,
    pub max_height: u32,
}

/// Stream info returned by `open`.
#[derive(Debug, Clone, Default)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    /// The source carries alpha (ProRes 4444, WebM with alpha, PNG
    /// sequences…): frames come out premultiplied and are composited as
    /// such.
    pub has_alpha: bool,
    pub duration_s: f64,
    pub nominal_fps: f64,
    /// Display rotation in degrees. **Every backend must honour this** — a
    /// portrait phone capture is stored landscape with a rotation tag, and a
    /// backend that ignores it renders every such clip on its side.
    pub rotation_degrees: i32,
    /// The frames are BT.709 as the apps' decoder sees them: see
    /// [`treated_as_bt709`]. The compositor converts such frames to sRGB
    /// while sampling, as the apps do, so a headless render's midtones match
    /// the app's instead of sitting about 11/255 apart.
    pub bt709: bool,
}

/// Whether the apps' decoder hands these frames over as BT.709 — the
/// colour space that routes them through the in-shader conversion. Tagged
/// `bt709`, yes. UNTAGGED, AVFoundation guesses from the size: measured on
/// macOS 26 with untagged H.264, a long side of 720 or more gets the
/// CoreMedia 709 space (480x854, 720x360, 1920x1080) and anything smaller
/// gets an unnamed SD guess that Core Image converts some other way
/// (640x360, 704x480). Other tags (601, HDR, sRGB) are not BT.709.
pub fn treated_as_bt709(transfer: Option<&str>, width: u32, height: u32) -> bool {
    match transfer.map(str::trim) {
        Some("bt709") => true,
        None | Some("") | Some("unknown") | Some("unspecified") => width.max(height) >= 720,
        Some(_) => false,
    }
}

/// A decode session over one asset.
///
/// Rendering walks time forward, so implementations may assume mostly
/// monotonic requests and treat a backwards jump as the expensive case.
pub trait VideoDecoder: Send {
    fn info(&self) -> &VideoInfo;

    /// The frame to display at `pts_s`, or `None` past the end.
    fn frame_at(&mut self, pts_s: f64) -> Result<Option<GpuSurface>, MediaError>;
}

pub trait DecoderBackend: Send + Sync {
    fn capabilities(&self) -> BackendCapabilities;
    /// Can this backend open the asset at all? Cheap check — the real answer
    /// comes from `open`.
    fn probe(&self, path: &Path) -> bool;
    fn open(&self, path: &Path) -> Result<Box<dyn VideoDecoder>, MediaError>;
}

/// What a file holds, as it will be DISPLAYED: width and height after the
/// container's rotation (a portrait phone capture is stored landscape with
/// a quarter-turn tag), duration, frame rate, alpha. Stills answer too —
/// one frame, no duration. The CLI's authoring commands size resources
/// with this, so a placement resolves against the picture people see.
pub fn probe_stream(path: &Path) -> Result<VideoInfo, MediaError> {
    ffmpeg::probe_stream(path)
}

/// Where a screen recording's picture changed (see [`activity`]), decoded
/// with ffmpeg: the headless host's twin of the apps feeding the same
/// meter from AVAssetReader.
pub fn measure_activity(
    path: &Path,
    options: activity::MeterOptions,
) -> Result<promo_model::ActivityTrack, MediaError> {
    ffmpeg::measure_activity(path, options)
}

/// Interleaved f32 PCM, and what it is.
#[derive(Debug, Clone)]
pub struct AudioBuffer {
    pub samples: Vec<f32>,
    pub channels: u16,
    pub sample_rate: u32,
}

impl AudioBuffer {
    pub fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    pub fn duration_s(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames() as f64 / self.sample_rate as f64
        }
    }
}

/// Reads an asset's audio as PCM. Whole-buffer rather than streaming: a
/// composition's audio is minutes of f32 at most, and the mixer wants random
/// access across overlapping layers anyway.
/// Which of an asset's audio tracks to sum. The apps insert every kept
/// track of a multi-track recording into the mix at unity (AVFoundation's
/// mixer adds them), so summing is the parity-correct reading, not a
/// per-track average.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackSelection {
    /// Every audio track, summed.
    All,
    /// Only the first audio track (sound layers, narration).
    First,
    /// Every track except these zero-based indices.
    Except(Vec<i64>),
}

impl TrackSelection {
    /// Which zero-based tracks out of `count` this selection keeps, in order.
    pub fn kept(&self, count: usize) -> Vec<usize> {
        match self {
            TrackSelection::All => (0..count).collect(),
            TrackSelection::First => (0..count.min(1)).collect(),
            TrackSelection::Except(disabled) => (0..count)
                .filter(|i| !disabled.contains(&(*i as i64)))
                .collect(),
        }
    }
}

/// A path as ffmpeg and ffprobe read it: absolute, or `./` in front. A
/// bare relative name starting with `-` is read as an option, and one like
/// `concat:list` or `http:host` as a protocol — an agent names these paths
/// (review 2026-09-27, P2-38).
pub fn tool_path(path: &Path) -> std::ffi::OsString {
    if path.is_absolute() || path.starts_with(".") {
        path.as_os_str().to_owned()
    } else {
        Path::new(".").join(path).into_os_string()
    }
}

pub trait AudioReader: Send + Sync {
    /// `None` when the asset carries no audio track — which is not an error,
    /// it is most screen recordings.
    fn read(
        &self,
        path: &Path,
        sample_rate: u32,
        channels: u16,
    ) -> Result<Option<AudioBuffer>, MediaError> {
        self.read_at_speed(path, sample_rate, channels, 1.0)
    }

    /// `read_at_speed` over a subset of the asset's audio tracks, summed.
    /// `None` when nothing is kept — a recording whose every track the
    /// person switched off is silent, not an error. Backends that cannot
    /// pick tracks refuse anything but `All` rather than quietly summing
    /// everything.
    fn read_tracks(
        &self,
        path: &Path,
        sample_rate: u32,
        channels: u16,
        speed: f64,
        tracks: &TrackSelection,
    ) -> Result<Option<AudioBuffer>, MediaError> {
        match tracks {
            TrackSelection::All => self.read_at_speed(path, sample_rate, channels, speed),
            other => Err(MediaError::Backend(format!(
                "this audio reader cannot select tracks ({other:?})"
            ))),
        }
    }

    /// Reads the asset time-stretched by `speed`, PITCH PRESERVED — 1.5 is
    /// half again as fast and the voice is unchanged. Naive resampling would
    /// be one line shorter and turn narration into a chipmunk.
    fn read_at_speed(
        &self,
        path: &Path,
        sample_rate: u32,
        channels: u16,
        speed: f64,
    ) -> Result<Option<AudioBuffer>, MediaError>;

    /// `read_tracks`, with an extra filter chain (see [`effects_chain`])
    /// applied after the tempo chain. A reader that cannot filter refuses
    /// a chain rather than quietly playing the resource dry.
    fn read_tracks_with(
        &self,
        path: &Path,
        sample_rate: u32,
        channels: u16,
        speed: f64,
        tracks: &TrackSelection,
        extra_filter: Option<&str>,
    ) -> Result<Option<AudioBuffer>, MediaError> {
        match extra_filter {
            None => self.read_tracks(path, sample_rate, channels, speed, tracks),
            Some(chain) => Err(MediaError::Backend(format!(
                "this audio reader cannot apply effects ({chain})"
            ))),
        }
    }
}

/// The ffmpeg filter chain for a resource's audio effects, in order —
/// `None` when nothing applies. Numbers are formatted plainly so the chain
/// is the same string on every host. `normalize` is not in it: its gain is
/// planned from the chain's output (see [`loudness`]).
pub fn effects_chain(effects: &[promo_model::AudioEffect]) -> Option<String> {
    use promo_model::AudioEffectKind;
    let mut stages: Vec<String> = Vec::new();
    for effect in effects {
        match effect.kind {
            // Normalize is not a filter: one static gain at the end of the
            // chain, measured by `loudness` on what the chain produced —
            // the same gain the apps apply (review 2026-09-27, P2-30).
            // The core's own stages run after the chain, on its output
            // (`dynamics::PostChain`), the same samples in every host.
            AudioEffectKind::None
            | AudioEffectKind::Normalize
            | AudioEffectKind::DeEsser
            | AudioEffectKind::Limiter
            | AudioEffectKind::Unknown(_) => {}
            AudioEffectKind::Compressor => {
                let threshold = effect.threshold_db.unwrap_or(-18.0).clamp(-60.0, 0.0);
                let ratio = effect.ratio.unwrap_or(3.0).clamp(1.0, 20.0);
                let attack = effect.attack_ms.unwrap_or(20.0).clamp(0.01, 2000.0);
                let release = effect.release_ms.unwrap_or(250.0).clamp(0.01, 9000.0);
                let makeup = effect.makeup_db.unwrap_or(0.0).clamp(0.0, 24.0);
                let mut stage = format!(
                    "acompressor=threshold={threshold}dB:ratio={ratio}:attack={attack}:release={release}"
                );
                if makeup > 0.0 {
                    // ffmpeg's makeup is a linear factor, 1…64.
                    stage += &format!(":makeup={}", 10f64.powf(makeup / 20.0));
                }
                stages.push(stage);
            }
            AudioEffectKind::Eq => {
                let Some(frequency) = effect.frequency_hz else {
                    continue;
                };
                let frequency = frequency.clamp(20.0, 20_000.0);
                let width = effect.width_octaves.unwrap_or(1.0).clamp(0.05, 10.0);
                let gain = effect.gain_db.unwrap_or(0.0).clamp(-30.0, 30.0);
                stages.push(format!("equalizer=f={frequency}:t=o:w={width}:g={gain}"));
            }
        }
    }
    if stages.is_empty() {
        None
    } else {
        Some(stages.join(","))
    }
}

/// `atempo` handles 0.5–2.0 in one pass, so anything outside that is chained:
/// 3.0 becomes 2.0 then 1.5. Returns None for a rate near enough to 1 that
/// the filter would only cost a resample.
pub fn atempo_chain(speed: f64) -> Option<String> {
    if !(speed.is_finite()) || (speed - 1.0).abs() < 1e-6 || speed <= 0.0 {
        return None;
    }
    let mut remaining = speed.clamp(0.1, 10.0);
    let mut stages = Vec::new();
    while remaining > 2.0 {
        stages.push(2.0);
        remaining /= 2.0;
    }
    while remaining < 0.5 {
        stages.push(0.5);
        remaining /= 0.5;
    }
    stages.push(remaining);
    Some(
        stages
            .iter()
            .map(|s| format!("atempo={s:.6}"))
            .collect::<Vec<_>>()
            .join(","),
    )
}

/// What to write.
/// The export's video codec. H.264 in an mp4 is the default; ProRes
/// (`prores_ks`) 422 HQ and 4444 want a `.mov`, and 4444 is the one that
/// carries alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoCodec {
    #[default]
    H264,
    ProRes422,
    ProRes4444,
}

impl VideoCodec {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "h264" => Ok(VideoCodec::H264),
            "prores422" => Ok(VideoCodec::ProRes422),
            "prores4444" => Ok(VideoCodec::ProRes4444),
            other => Err(format!(
                "--codec: expected h264, prores422 or prores4444, got `{other}`"
            )),
        }
    }
}

/// Does an ffprobe `pix_fmt` name carry alpha?
pub fn pix_fmt_has_alpha(pix_fmt: &str) -> bool {
    let f = pix_fmt.trim();
    f.starts_with("yuva")
        || f.starts_with("gbrap")
        || f.starts_with("ya")
        || matches!(
            f,
            "rgba" | "bgra" | "argb" | "abgr" | "rgba64le" | "rgba64be" | "bgra64le" | "bgra64be"
        )
        || f.starts_with("rgba")
        || f.starts_with("bgra")
}

#[derive(Debug, Clone)]
pub struct EncodeSpec {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// H.264 (mp4) by default; ProRes 422 HQ / 4444 (mov).
    pub codec: VideoCodec,
    /// Keep the frames' alpha in the file — ProRes 4444 only; the frames
    /// arrive premultiplied and are unpremultiplied on the way out.
    pub alpha: bool,
    /// Chapter starts (seconds, title) the container carries — a player's
    /// chapter menu. Each runs to the next, the last to the end.
    pub chapters: Vec<(f64, String)>,
    /// Where the last chapter ends — the export's length; 0 when unknown
    /// (the container then clamps a far end to the stream).
    pub chapters_end: f64,
    /// Lower is better quality; backends map it to their own scale.
    pub quality: u32,
    /// Optional mixed soundtrack, muxed alongside the video.
    pub audio: Option<AudioBuffer>,
}

/// An encode session. Frames arrive as tightly packed BGRA rows.
pub trait VideoEncoder {
    fn write_frame(&mut self, bgra: &[u8]) -> Result<(), MediaError>;
    /// Flushes and finishes the file. Consumes the encoder because a
    /// half-finished video file is not a useful object to keep holding.
    fn finish(self: Box<Self>) -> Result<(), MediaError>;
}

pub trait EncoderBackend: Send + Sync {
    fn capabilities(&self) -> BackendCapabilities;
    fn open(&self, path: &Path, spec: &EncodeSpec) -> Result<Box<dyn VideoEncoder>, MediaError>;
}

/// The backends available to this build, in preference order.
pub struct Registry {
    decoders: Vec<Box<dyn DecoderBackend>>,
    encoders: Vec<Box<dyn EncoderBackend>>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl Registry {
    pub fn empty() -> Self {
        Self {
            decoders: Vec::new(),
            encoders: Vec::new(),
        }
    }

    /// The audio reader for this build.
    pub fn audio_reader(&self) -> &dyn AudioReader {
        &ffmpeg::FfmpegAudioReader
    }

    /// Everything this build can offer. Today that is the ffmpeg backend;
    /// VideoToolbox is registered by the Apple host, Media Foundation later.
    pub fn with_defaults() -> Self {
        let mut registry = Self::empty();
        registry.register_decoder(Box::new(ffmpeg::FfmpegDecoderBackend));
        registry.register_encoder(Box::new(ffmpeg::FfmpegEncoderBackend));
        registry
    }

    pub fn register_decoder(&mut self, backend: Box<dyn DecoderBackend>) {
        self.decoders.push(backend);
    }

    pub fn register_encoder(&mut self, backend: Box<dyn EncoderBackend>) {
        self.encoders.push(backend);
    }

    pub fn decoder_names(&self) -> Vec<&'static str> {
        self.decoders
            .iter()
            .map(|b| b.capabilities().name)
            .collect()
    }

    /// First backend that will take the asset.
    pub fn open_decoder(&self, path: &Path) -> Result<Box<dyn VideoDecoder>, MediaError> {
        let mut last: Option<MediaError> = None;
        for backend in &self.decoders {
            if !backend.probe(path) {
                continue;
            }
            match backend.open(path) {
                Ok(decoder) => return Ok(decoder),
                // Keep trying: one backend refusing an asset is not the
                // answer, it is one opinion.
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| MediaError::NoBackend(path.display().to_string())))
    }

    pub fn open_encoder(
        &self,
        path: &Path,
        spec: &EncodeSpec,
    ) -> Result<Box<dyn VideoEncoder>, MediaError> {
        let mut last: Option<MediaError> = None;
        for backend in &self.encoders {
            match backend.open(path, spec) {
                Ok(encoder) => return Ok(encoder),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| MediaError::NoBackend(path.display().to_string())))
    }
}

#[cfg(test)]
mod bt709_tests {
    use super::treated_as_bt709;

    /// The apps' decoder, measured: tagged BT.709 is BT.709; untagged is
    /// BT.709 from a long side of 720; other tags are not.
    #[test]
    fn a_clip_is_bt709_the_way_the_apps_decoder_sees_it() {
        assert!(treated_as_bt709(Some("bt709"), 640, 360));
        assert!(treated_as_bt709(Some("unknown"), 1920, 1080));
        assert!(treated_as_bt709(None, 480, 854));
        assert!(treated_as_bt709(Some("unknown"), 720, 360));
        assert!(!treated_as_bt709(Some("unknown"), 704, 480));
        assert!(!treated_as_bt709(None, 640, 360));
        assert!(!treated_as_bt709(Some("smpte170m"), 1920, 1080));
        assert!(!treated_as_bt709(Some("iec61966-2-1"), 1920, 1080));
        assert!(!treated_as_bt709(Some("arib-std-b67"), 1920, 1080));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_registry_offers_ffmpeg() {
        let registry = Registry::with_defaults();
        assert!(registry.decoder_names().contains(&"ffmpeg"));
    }

    #[test]
    fn an_unopenable_asset_reports_which_path_failed() {
        let registry = Registry::with_defaults();
        let Err(err) = registry.open_decoder(Path::new("/nonexistent/clip.mp4")) else {
            panic!("a missing file must not open");
        };
        assert!(
            err.to_string().contains("clip.mp4"),
            "the message must name the file: {err}"
        );
    }
}

#[cfg(test)]
mod effects_tests {
    use super::*;
    use promo_model::{AudioEffect, AudioEffectKind};

    fn effect(kind: AudioEffectKind) -> AudioEffect {
        AudioEffect::of(kind)
    }

    /// The chain is the effects in order, defaults filled, unknowns
    /// skipped, and nothing at all when nothing applies.
    #[test]
    fn effects_chain_spells_each_stage_in_order() {
        assert_eq!(effects_chain(&[]), None);
        assert_eq!(effects_chain(&[effect(AudioEffectKind::None)]), None);
        let mut eq = effect(AudioEffectKind::Eq);
        eq.frequency_hz = Some(1000.0);
        eq.gain_db = Some(3.0);
        let mut comp = effect(AudioEffectKind::Compressor);
        comp.ratio = Some(4.0);
        assert_eq!(
            effects_chain(&[effect(AudioEffectKind::Normalize), comp, eq]).as_deref(),
            Some(
                "acompressor=threshold=-18dB:ratio=4:attack=20:release=250,\
                 equalizer=f=1000:t=o:w=1:g=3"
            )
        );
        assert_eq!(effects_chain(&[effect(AudioEffectKind::Eq)]), None);
        // Normalize alone is no filter: the mixer applies its gain.
        assert_eq!(effects_chain(&[effect(AudioEffectKind::Normalize)]), None);
    }
}

#[cfg(test)]
mod speed_tests {
    use super::atempo_chain;

    #[test]
    fn ordinary_rates_are_a_single_stage() {
        // 0.5-2.0 is what one atempo instance accepts, and covers every rate
        // a person actually reaches for.
        assert_eq!(atempo_chain(1.2).unwrap(), "atempo=1.200000");
        assert_eq!(atempo_chain(0.8).unwrap(), "atempo=0.800000");
    }

    #[test]
    fn unity_asks_for_no_filter_at_all() {
        assert!(atempo_chain(1.0).is_none(), "1x must not cost a resample");
        assert!(atempo_chain(1.0000001).is_none());
    }

    #[test]
    fn extreme_rates_chain_to_stay_inside_the_filter_limits() {
        // 3x is outside one instance's range, so it becomes 2x then 1.5x —
        // whose product is 3. A single atempo=3 would be rejected by ffmpeg.
        let chain = atempo_chain(3.0).unwrap();
        assert_eq!(chain.matches("atempo").count(), 2, "{chain}");
        let product: f64 = chain
            .split(',')
            .map(|s| s.trim_start_matches("atempo=").parse::<f64>().unwrap())
            .product();
        assert!(
            (product - 3.0).abs() < 1e-6,
            "{chain} multiplies to {product}"
        );

        let slow = atempo_chain(0.25).unwrap();
        let product: f64 = slow
            .split(',')
            .map(|s| s.trim_start_matches("atempo=").parse::<f64>().unwrap())
            .product();
        assert!(
            (product - 0.25).abs() < 1e-6,
            "{slow} multiplies to {product}"
        );
    }

    #[test]
    fn nonsense_rates_are_refused_rather_than_dividing_by_zero() {
        assert!(atempo_chain(0.0).is_none());
        assert!(atempo_chain(-1.0).is_none());
        assert!(atempo_chain(f64::NAN).is_none());
    }
}
