//! Rendering frames from a project folder.
//!
//! The CLI is a *host* for `promo-engine`: it answers the engine's frame
//! provider with plain BGRA pixels loaded from disk, and takes the composited
//! result out of a wgpu texture. That is exactly the portable path R1 opened
//! — on Apple the same engine is fed zero-copy IOSurfaces instead.

use crate::project::Project;
use promo_engine::{HostSurface, PreviewEngine, FLAG_PRE_FRAMED, SURFACE_CPU_PIXELS};
use promo_gpu::{wgpu, GpuContext, GpuSurface};
use promo_media::{Registry, VideoDecoder};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::path::PathBuf;
use std::sync::Mutex;

/// What the host can answer with.
///
/// Images are decoded once up front — the engine caches textures itself, so
/// this only avoids re-decoding a PNG for every frame of a slideshow. Video
/// cannot be held that way: a clip is far too big as frames, and the engine
/// asks for one source time at a time.
struct HostState {
    /// resource id → BGRA pixels + size
    frames: HashMap<String, (Vec<u8>, u32, u32, i32)>,
    /// layer id → the CUT it shows instead of its resource's whole file:
    /// (the base resource id, the cut file's pixels). An image cut's pixels
    /// live in the cut's own staged file, exactly as the Mac app draws them;
    /// the redirect is keyed by LAYER and applies only while the layer shows
    /// its own resource, so a keyframe swap still swaps.
    cuts: HashMap<String, (String, Vec<u8>, u32, u32, i32)>,
    /// [`video_key`] (layer, resource) → the clip, decoder opened only while
    /// it is on screen. Keyed by the resource too: a layer whose keyframes
    /// swap one clip for another plays both, and during the swap's
    /// transition both at once.
    videos: HashMap<String, VideoLayer>,
    /// Opens a nested clip's decoder when the engine first asks for it.
    registry: Registry,
    /// The parent timeline's time of the frame being rendered.
    now: f64,
}

struct VideoLayer {
    path: PathBuf,
    /// The layer's window on the composition timeline.
    start: f64,
    end: f64,
    /// Opened on first use and dropped once the window has passed — a
    /// decoder is a live ffmpeg process, so holding one per layer for the
    /// whole render costs a process per clip whether or not it is visible.
    /// Five is fine; fifty is a scaling cliff.
    decoder: Option<Box<dyn VideoDecoder>>,
    /// True when `path` is a tier-1 proxy of the resource's file.
    proxied: bool,
    /// The decoded frame, held so the provider can hand out a pointer to it.
    /// The engine copies during the call, but the buffer must outlive the
    /// call itself.
    last: Option<(Vec<u8>, u32, u32)>,
    /// Provider flags for every frame of this clip: `FLAG_COLOR_709` when
    /// the SOURCE says BT.709 (a proxy keeps the source's pixels, not
    /// always its tags).
    flags: i32,
    /// A layer inside a composition (or a slot on a nested model): its
    /// window is on the COMPOSITION's clock, which a parent may run at any
    /// offset, loop or swap in late. So it is not windowed by the parent's
    /// time: its decoder opens when the engine asks for a frame and closes
    /// once the engine has stopped asking (issue #12: a clip in a
    /// composition shown from t=30 was never opened, its 0–10 window having
    /// "passed" on the parent's clock).
    nested: bool,
    /// Parent time of the last frame the engine asked this clip for.
    last_used: f64,
}

/// Where a clip is registered: the layer the engine asks with and the
/// resource it names.
fn video_key(layer_id: &str, resource_id: &str) -> String {
    format!("{layer_id}\u{1f}{resource_id}")
}

impl HostState {
    /// Opens what this moment needs and closes what it has finished with.
    ///
    /// Called before each rendered frame, so decoders track the playhead
    /// rather than the whole composition.
    fn retain_only_active(&mut self, time: f64, registry: &Registry) {
        self.now = time;
        for layer in self.videos.values_mut() {
            if layer.nested {
                // Opened on demand by the provider; closed once unasked for
                // a moment (either way along the playhead).
                if layer.decoder.is_some() && (time - layer.last_used).abs() > 0.25 {
                    layer.decoder = None;
                    layer.last = None;
                }
                continue;
            }
            // A small margin keeps a decoder alive across the dissolve into
            // the next clip rather than reopening it a frame later.
            let active = time >= layer.start - 0.25 && time <= layer.end + 0.25;
            match (active, layer.decoder.is_some()) {
                (true, false) => {
                    layer.decoder = registry.open_decoder(&layer.path).ok();
                }
                (false, true) => {
                    layer.decoder = None;
                    layer.last = None;
                }
                _ => {}
            }
        }
    }

    /// Test-only: how many decoders are live right now.
    #[cfg(test)]
    fn open_decoders(&self) -> usize {
        self.videos.values().filter(|v| v.decoder.is_some()).count()
    }
}

extern "C" fn provider(
    user: *mut c_void,
    layer_id: *const c_char,
    resource_id: *const c_char,
    source_time: f64,
    _tier: i32,
    out_surface: *mut HostSurface,
    out_flags: *mut i32,
) -> i32 {
    let state = unsafe { &*(user as *const Mutex<HostState>) };
    let mut state = state.lock().unwrap();
    let id = unsafe { CStr::from_ptr(layer_id) }
        .to_string_lossy()
        .to_string();

    // A still image: the same pixels whatever the time — but WHICH still can
    // change, since a keyframe may swap what the layer shows, so these are
    // keyed by resource rather than by layer.
    let resource = unsafe { CStr::from_ptr(resource_id) }
        .to_string_lossy()
        .to_string();
    // A layer aimed at an image cut shows the cut's staged file, not the
    // source — but only while the engine says it shows its OWN resource:
    // a keyframe swap outranks the cut, whose id means nothing to the
    // swapped-in material.
    if let Some((base, pixels, width, height, flags)) = state.cuts.get(&id) {
        if *base == resource {
            unsafe {
                *out_surface = HostSurface {
                    kind: SURFACE_CPU_PIXELS,
                    data: pixels.as_ptr(),
                    width: *width,
                    height: *height,
                    bytes_per_row: width * 4,
                    ..Default::default()
                };
                *out_flags = *flags;
            }
            return 0;
        }
    }
    if let Some((pixels, width, height, flags)) = state.frames.get(&resource) {
        unsafe {
            *out_surface = HostSurface {
                kind: SURFACE_CPU_PIXELS,
                data: pixels.as_ptr(),
                width: *width,
                height: *height,
                bytes_per_row: width * 4,
                ..Default::default()
            };
            *out_flags = *flags;
        }
        return 0;
    }

    // A video layer: the engine has already mapped composition time through
    // the resource's trim, so `source_time` is where to read the clip.
    let HostState {
        videos,
        registry,
        now,
        ..
    } = &mut *state;
    let Some(video) = videos.get_mut(&video_key(&id, &resource)) else {
        return 1; // Not ours to draw — the engine skips the layer.
    };
    if video.nested {
        video.last_used = *now;
        if video.decoder.is_none() {
            video.decoder = registry.open_decoder(&video.path).ok();
        }
    }
    let Some(decoder) = video.decoder.as_mut() else {
        // Outside its window, or the file would not open.
        return 1;
    };
    match decoder.frame_at(source_time.max(0.0)) {
        Ok(Some(GpuSurface::CpuPixels {
            data,
            width,
            height,
            ..
        })) => {
            video.last = Some((data, width, height));
        }
        // Past the end, or a decode hiccup: keep showing the last good frame
        // rather than punching a hole in the composition.
        Ok(_) | Err(_) if video.last.is_some() => {}
        Ok(_) => return 1,
        Err(e) => {
            eprintln!("promo: {id}: {e}");
            return 1;
        }
    }
    let Some((pixels, width, height)) = video.last.as_ref() else {
        return 1;
    };
    let flags = video.flags;
    unsafe {
        *out_surface = HostSurface {
            kind: SURFACE_CPU_PIXELS,
            data: pixels.as_ptr(),
            width: *width,
            height: *height,
            bytes_per_row: width * 4,
            ..Default::default()
        };
        *out_flags = flags;
    }
    0
}

/// Whether a render reads proxies (B3.1): `Auto` uses a tier-1 proxy when
/// one is already built AND the output's long edge fits the proxy's;
/// `On` builds missing proxies first; `Off` never opens one — a full-size
/// export never does either way, by the size rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyPolicy {
    #[default]
    Auto,
    On,
    Off,
}

impl ProxyPolicy {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "auto" => Ok(ProxyPolicy::Auto),
            "on" => Ok(ProxyPolicy::On),
            "off" => Ok(ProxyPolicy::Off),
            other => Err(format!("--proxy: expected auto, on or off, got `{other}`")),
        }
    }
}

pub struct Renderer {
    ctx: &'static GpuContext,
    registry: Registry,
    engine: PreviewEngine,
    // Boxed so the pointer handed to the engine stays valid.
    _state: Box<Mutex<HostState>>,
    target: wgpu::Texture,
    width: u32,
    height: u32,
    /// Host-rasterized overlay (watermark), uploaded once and composited
    /// over every frame until cleared — the same final quad the Apple
    /// path's overlay is, so a watermarked preview matches a watermarked
    /// export.
    overlay: Option<promo_gpu::compositor::InputTexture>,
}

impl Renderer {
    /// Decodes every renderable image layer up front, then builds the engine.
    ///
    /// Loading eagerly keeps the provider free of I/O and makes a missing or
    /// corrupt file an error at startup rather than a silently blank layer
    /// halfway through a render.
    pub fn new(project: &Project, width: u32, height: u32) -> Result<Self, String> {
        Self::with_proxy(project, width, height, ProxyPolicy::Auto)
    }

    /// `new`, with a say on proxies. When any video layer opens a proxy the
    /// engine is asked for tier 1, so its own tier rule and the proxy agree.
    pub fn with_proxy(
        project: &Project,
        width: u32,
        height: u32,
        proxy: ProxyPolicy,
    ) -> Result<Self, String> {
        let ctx = GpuContext::shared_or_error()?;

        let registry = Registry::with_defaults();
        let (frames, cuts, videos) =
            Self::stage_with(project, &registry, proxy, width.max(height))?;
        let used_proxies = videos.values().any(|v| v.proxied);
        let state = Box::new(Mutex::new(HostState {
            frames,
            cuts,
            videos,
            registry: Registry::with_defaults(),
            now: 0.0,
        }));
        let user = &*state as *const Mutex<HostState> as *mut c_void;
        let mut engine = PreviewEngine::new(project.meta.clone(), provider, user, 512 << 20)
            .map_err(|e| format!("engine: {e:?}"))?;
        if used_proxies {
            engine.set_preferred_tier(1);
        }
        // Offline renderer: the export clock is monotonic and quality is
        // the point — per-time frames skip the cache, and a motion-blur
        // walk gets the export-grade sample cap rather than the preview's.
        engine.set_export_mode(true);
        Self::provide_models(&mut engine, project);
        Self::provide_vectors(&mut engine, project);

        let target = ctx.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("promo-cli-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        Ok(Self {
            ctx,
            registry,
            engine,
            _state: state,
            target,
            width,
            height,
            overlay: None,
        })
    }

    /// Reads what every renderable layer needs off disk: images decoded to
    /// premultiplied BGRA up front (the compositor samples premultiplied;
    /// straight alpha saturates every soft edge), videos opened once so a
    /// broken file fails here rather than mid-render, then closed — the
    /// render reopens what its playhead needs. Every resource a layer can
    /// show is staged: its own, plus anything a keyframe swaps to.
    /// The file a video layer decodes from: the source, or its tier-1
    /// proxy when the policy and the output size say so.
    fn pick_proxy(
        source: &std::path::Path,
        proxy: ProxyPolicy,
        output_long_edge: u32,
    ) -> Result<(PathBuf, bool), String> {
        use promo_media::proxy;
        let fits = output_long_edge <= proxy::TIER1_LONG_EDGE;
        let cache = proxy::cache_dir();
        match proxy {
            ProxyPolicy::Off => Ok((source.to_path_buf(), false)),
            ProxyPolicy::Auto => Ok(match proxy::available(&cache, source, 1) {
                Some(ready) if fits => (ready, true),
                _ => (source.to_path_buf(), false),
            }),
            ProxyPolicy::On => {
                let ready = proxy::ensure(&cache, source, proxy::TIER1_LONG_EDGE)
                    .map_err(|e| e.to_string())?;
                Ok(if fits {
                    (ready, true)
                } else {
                    (source.to_path_buf(), false)
                })
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn stage(
        project: &Project,
        registry: &Registry,
    ) -> Result<
        (
            HashMap<String, (Vec<u8>, u32, u32, i32)>,
            HashMap<String, (String, Vec<u8>, u32, u32, i32)>,
            HashMap<String, VideoLayer>,
        ),
        String,
    > {
        Self::stage_with(project, registry, ProxyPolicy::Off, u32::MAX)
    }

    /// `stage`, choosing a proxy for each video layer by `proxy` and the
    /// output's long edge.
    #[allow(clippy::type_complexity)]
    fn stage_with(
        project: &Project,
        registry: &Registry,
        proxy: ProxyPolicy,
        output_long_edge: u32,
    ) -> Result<
        (
            HashMap<String, (Vec<u8>, u32, u32, i32)>,
            HashMap<String, (String, Vec<u8>, u32, u32, i32)>,
            HashMap<String, VideoLayer>,
        ),
        String,
    > {
        let mut frames = HashMap::new();
        let mut cuts = HashMap::new();
        let mut videos = HashMap::new();
        // The project's own layers (stage members included): every other
        // layer `all_layers` walks lives inside a composition.
        let top: std::collections::HashSet<&str> = project
            .meta
            .layers
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|l| l.id.as_str())
            .collect();
        // Colour look-up tables: every `.cube` resource becomes a strip the
        // engine asks for by resource id (under a synthetic layer) — the
        // same still path an image takes.
        for resource in project
            .resources()
            .iter()
            .filter(|r| r.kind == promo_model::ProjectResourceKind::Lut)
        {
            let Some(path) = project.resource_path(resource) else {
                continue;
            };
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let lut = promo_media::lut::parse_cube(&text)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let (pixels, width, height) = lut.strip_bgra8();
            frames.insert(resource.id.clone(), (pixels, width, height, 0));
        }
        // A picture of the world (rung 46): the environment's panorama is
        // an image no layer shows, so it is decoded here for the engine to
        // ask for by id, the way a LUT's strip is.
        if let Some(id) = project
            .meta
            .composition_settings
            .environment
            .as_ref()
            .and_then(|e| e.resource_id.clone())
        {
            if let Some(resource) = project
                .resource(&id)
                .filter(|r| r.kind == promo_model::ProjectResourceKind::Image)
            {
                if let Some(path) = project.resource_path(resource) {
                    if !frames.contains_key(&id) {
                        frames.insert(
                            id.clone(),
                            Self::baked(Self::decode_premultiplied(&path)?, None),
                        );
                    }
                }
            }
        }
        for layer in promo_model::nesting::all_layers(&project.meta) {
            if project.unsupported(layer).is_some() {
                continue;
            }
            let mut candidates: Vec<String> = layer.resource_id.iter().cloned().collect();
            candidates.extend(layer.keyframes.iter().filter_map(|k| k.resource_id.clone()));
            // A video mask (a matte) decodes like the layer's own clip and is
            // asked for under the same layer, at the same source time.
            candidates.extend(
                layer
                    .mask_resource_id
                    .iter()
                    .filter(|id| {
                        project
                            .resource(id)
                            .is_some_and(|r| r.kind == promo_model::ProjectResourceKind::Video)
                    })
                    .cloned(),
            );
            // A model layer's own file is a `.glb` (the engine gets its bytes
            // through `provide_models`); what it stages are the STILLS its
            // material slots are bound to, served by resource id like any
            // other picture.
            if layer.kind == promo_model::ProjectLayerKind::Model {
                candidates = candidates
                    .iter()
                    .filter_map(|id| project.resource(id))
                    .flat_map(|model| model.materials.iter().flat_map(|m| m.values()))
                    .filter_map(|binding| binding.resource_id().map(str::to_string))
                    .collect();
                // A bound VIDEO decodes like a video layer would, under the
                // synthetic slot layer the engine asks with.
                let bound_videos: Vec<promo_model::ProjectResource> = candidates
                    .iter()
                    .filter_map(|id| project.resource(id))
                    .filter(|r| r.kind == promo_model::ProjectResourceKind::Video)
                    .cloned()
                    .collect();
                for resource in bound_videos {
                    let Some(source) = project.resource_path(&resource) else {
                        continue;
                    };
                    let (path, proxied) = Self::pick_proxy(&source, proxy, output_long_edge)?;
                    registry
                        .open_decoder(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    let start = layer.start_time.max(0.0);
                    let end = layer.duration.map(|d| start + d).unwrap_or(f64::MAX);
                    videos.insert(
                        video_key(&format!("slot\u{1f}{}", resource.id), &resource.id),
                        VideoLayer {
                            path,
                            start,
                            end,
                            decoder: None,
                            last: None,
                            proxied,
                            flags: Self::colour_flags(&source),
                            nested: !top.contains(layer.id.as_str()),
                            last_used: f64::NEG_INFINITY,
                        },
                    );
                }
                candidates.retain(|id| {
                    project
                        .resource(id)
                        .is_some_and(|r| r.kind != promo_model::ProjectResourceKind::Video)
                });
            }
            candidates.dedup();
            // Stills are preloaded; a clip opens while its layer is on
            // screen. Every clip the layer can show — its own and each one a
            // keyframe swaps to — under (layer, resource), so a swap from
            // one clip to another, and its transition, has both.
            for candidate in &candidates {
                let Some(resource) = project
                    .resource(candidate)
                    .filter(|r| r.kind == promo_model::ProjectResourceKind::Video)
                else {
                    continue;
                };
                let key = video_key(&layer.id, &resource.id);
                if videos.contains_key(&key) {
                    continue;
                }
                let Some(source) = project.resource_path(resource) else {
                    continue;
                };
                let (path, proxied) = Self::pick_proxy(&source, proxy, output_long_edge)?;
                registry
                    .open_decoder(&path)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                let start = layer.start_time.max(0.0);
                let end = layer.duration.map(|d| start + d).unwrap_or(f64::MAX);
                videos.insert(
                    key,
                    VideoLayer {
                        path,
                        start,
                        end,
                        decoder: None,
                        last: None,
                        proxied,
                        flags: Self::colour_flags(&source),
                        nested: !top.contains(layer.id.as_str()),
                        last_used: f64::NEG_INFINITY,
                    },
                );
            }
            candidates.retain(|id| {
                project
                    .resource(id)
                    .is_some_and(|r| r.kind != promo_model::ProjectResourceKind::Video)
            });
            for candidate in &candidates {
                let Some(resource) = project.resource(candidate) else {
                    continue;
                };
                // A vector is drawn by the engine (`provide_vectors`).
                if resource.kind == promo_model::ProjectResourceKind::Vector {
                    continue;
                }
                let Some(path) = project.resource_path(resource) else {
                    continue;
                };
                if frames.contains_key(candidate) {
                    continue;
                }
                let wears = (resource.kind == promo_model::ProjectResourceKind::Image
                    && resource.sprite.is_none())
                .then_some(resource.frame.as_ref())
                .flatten();
                frames.insert(
                    candidate.clone(),
                    Self::baked(Self::decode_premultiplied(&path)?, wears),
                );
            }
            // The layer's image cut, if it names one its resource holds: the
            // crop's pixels are its own staged file, sitting beside the
            // source (the Mac app's layout). A cut with no file yet stages
            // nothing and the layer keeps showing the whole image — a
            // half-authored cut degrades, it does not blank the layer.
            if let (Some(cut_id), Some(resource_id)) =
                (layer.image_cut_id.as_ref(), layer.resource_id.as_ref())
            {
                if let Some(resource) = project
                    .resource(resource_id)
                    // A vector's cut is drawn by the engine, from the file.
                    .filter(|r| r.kind != promo_model::ProjectResourceKind::Vector)
                {
                    let cut = resource.image_cuts.iter().find(|c| &c.id == cut_id);
                    if let Some(cut) = cut.filter(|c| !c.filename.is_empty()) {
                        if let Some(path) = project
                            .resource_path(resource)
                            .map(|p| p.with_file_name(&cut.filename))
                            .filter(|p| p.is_file())
                        {
                            cuts.insert(layer.id.clone(), {
                                let wears = cut.frame.as_ref().or(resource.frame.as_ref());
                                let (px, w, h, flags) =
                                    Self::baked(Self::decode_premultiplied(&path)?, wears);
                                (resource_id.clone(), px, w, h, flags)
                            });
                        }
                    }
                }
            }
        }
        // A layer's `imageOrientation` is baked into ITS pixels — a layer
        // field, so the turned copy is keyed by layer like a cut (a keyframe
        // swap outranks it the same way). The apps turn the picture before
        // any device slab is baked, so the slab is baked around the turned
        // picture here too. Until this the field was parsed and ignored,
        // and a sideways photo rendered upright headless and turned in the
        // app.
        for layer in promo_model::nesting::all_layers(&project.meta) {
            let Some(orientation) = layer.image_orientation else {
                continue;
            };
            if matches!(orientation, promo_model::ImageOrientation::Original)
                || layer.kind != promo_model::ProjectLayerKind::Image
            {
                continue;
            }
            let Some(resource) = layer
                .resource_id
                .as_ref()
                .and_then(|id| project.resource(id))
                .filter(|r| r.kind != promo_model::ProjectResourceKind::Vector)
            else {
                continue;
            };
            let Some(base_path) = project.resource_path(resource) else {
                continue;
            };
            // The cut's file when the layer shows one, else the source.
            let cut = layer
                .image_cut_id
                .as_ref()
                .and_then(|cid| resource.image_cuts.iter().find(|c| &c.id == cid))
                .filter(|c| !c.filename.is_empty());
            let path = cut
                .map(|c| base_path.with_file_name(&c.filename))
                .filter(|p| p.is_file())
                .unwrap_or(base_path);
            let wears = cut
                .and_then(|c| c.frame.as_ref())
                .or(resource.frame.as_ref())
                .filter(|_| resource.sprite.is_none());
            let (px, w, h) = Self::decode_premultiplied(&path)?;
            let turned = promo_timeline::rotate_bgra(&px, w, h, orientation);
            let (px, w, h, flags) = Self::baked(turned, wears);
            cuts.insert(layer.id.clone(), (resource.id.clone(), px, w, h, flags));
        }
        Ok((frames, cuts, videos))
    }

    /// Bakes a device slab into freshly decoded pixels — the SAME bake the
    /// apps run with Core Graphics (`promo_timeline::bake_slab`), so a
    /// headless texture arrives already framed and flagged, and the
    /// slab-sized box layout resolves is the box the picture actually fills
    /// (issue #6: the frame silently rendered as nothing, and the bare
    /// picture drew mis-sized inside slab-sized layout).
    fn baked(
        decoded: (Vec<u8>, u32, u32),
        frame: Option<&promo_model::ResourceFrame>,
    ) -> (Vec<u8>, u32, u32, i32) {
        let (px, w, h) = decoded;
        if let Some(f) = frame {
            if let Some((baked, bw, bh)) = promo_timeline::bake_slab(&px, w, h, f) {
                return (baked, bw, bh, FLAG_PRE_FRAMED);
            }
        }
        (px, w, h, 0)
    }

    /// Whether the compositor converts this clip from BT.709 while sampling
    /// — what the apps do for the colour space their decoder attaches to HD
    /// video; without it headless midtones sat about 11/255 off the app's.
    fn colour_flags(source: &std::path::Path) -> i32 {
        match promo_media::probe_stream(source) {
            Ok(info) if info.bt709 => promo_engine::FLAG_COLOR_709,
            _ => 0,
        }
    }

    /// One image file as the compositor wants it: upright sRGB (EXIF
    /// orientation baked, an ICC profile converted, HEIC read through
    /// ffmpeg — what ImageIO does in the apps), premultiplied BGRA.
    /// Straight alpha saturates every soft edge.
    fn decode_premultiplied(path: &std::path::Path) -> Result<(Vec<u8>, u32, u32), String> {
        let still =
            promo_media::still::decode(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (w, h) = (still.width, still.height);
        let mut bgra = still.rgba;
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            let a = px[3] as u32;
            for channel in px.iter_mut().take(3) {
                *channel = ((*channel as u32 * a + 127) / 255) as u8;
            }
        }
        Ok((bgra, w, h))
    }

    /// Replaces the engine's project, keeping the GPU pipeline and every
    /// cached frame whose layer did not change — what an editor calls per
    /// edit instead of rebuilding the renderer. The staged media is
    /// re-read from the project too, so a command that grew the resource
    /// list previews without a reopen. The state swaps INSIDE the mutex:
    /// the engine holds a raw pointer to the box, so the box must never
    /// move.
    /// Every model resource's bytes, read here (the engine does no I/O)
    /// and handed over. A missing or undecodable file leaves the layer
    /// drawing nothing; `unsupported()` names the missing ones.
    fn provide_models(engine: &mut PreviewEngine, project: &Project) {
        for resource in project.meta.resources.as_deref().unwrap_or(&[]) {
            if resource.kind != promo_model::ProjectResourceKind::Model {
                continue;
            }
            let Some(path) = project.resource_path(resource) else {
                continue;
            };
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if let Err(why) = engine.provide_model(&resource.id, &bytes) {
                eprintln!("model {}: {why}", resource.filename);
            }
        }
    }

    /// Every vector resource's picture, parsed here (its file, or the
    /// outlines its import made) and handed over. A file that does not
    /// parse leaves its layers drawing nothing; validate says why.
    fn provide_vectors(engine: &mut PreviewEngine, project: &Project) {
        for resource in project.resources() {
            if resource.kind != promo_model::ProjectResourceKind::Vector {
                continue;
            }
            let Some(dir) = project
                .resource_path(&resource)
                .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            else {
                continue;
            };
            match promo_svg::load(&dir, &resource) {
                Ok(picture) => engine.provide_vector(&resource.id, std::sync::Arc::new(picture)),
                Err(why) => eprintln!("promo: {why}"),
            }
        }
    }

    pub fn set_project(&mut self, project: &Project) -> Result<(), String> {
        let (frames, cuts, videos) = Self::stage(project, &self.registry)?;
        {
            let mut state = self
                ._state
                .lock()
                .map_err(|_| "host state poisoned".to_string())?;
            state.frames = frames;
            state.cuts = cuts;
            state.videos = videos;
        }
        self.engine.set_project(project.meta.clone());
        Self::provide_models(&mut self.engine, project);
        Self::provide_vectors(&mut self.engine, project);
        Ok(())
    }

    /// Sets (or clears, with None) the overlay composited over every
    /// subsequent frame. `bgra` is PREMULTIPLIED BGRA, stretched over the
    /// canvas — rasterize it at canvas size for crisp pixels. Uploaded
    /// once here; per-frame cost is one extra quad.
    pub fn set_overlay(&mut self, overlay: Option<(&[u8], u32, u32)>) -> Result<(), String> {
        self.overlay = match overlay {
            None => None,
            Some((bgra, width, height)) => Some(
                promo_gpu::compositor::Compositor::upload_texture(self.ctx, bgra, width, height)
                    .map_err(|e| format!("overlay upload: {e:?}"))?,
            ),
        };
        Ok(())
    }

    /// Where every member of a camera-framed stage lands at each of
    /// `times`, measured by the engine's framing probe — the view the stage
    /// draws with, no stage drawn (3D plan §6½, R1).
    pub fn framing_samples(
        &mut self,
        times: &[f64],
    ) -> Result<Vec<promo_engine::FramingSample>, String> {
        self.engine.set_framing_probe(true);
        let mut out = Vec::new();
        for &time in times {
            let rendered = self.frame_bgra(time);
            out.extend(self.engine.take_framing_samples());
            if let Err(e) = rendered {
                self.engine.set_framing_probe(false);
                return Err(e);
            }
        }
        self.engine.set_framing_probe(false);
        Ok(out)
    }

    /// Renders one frame and returns it as RGBA rows, ready for PNG.
    pub fn frame_rgba(&mut self, time: f64) -> Result<Vec<u8>, String> {
        let mut bgra = self.frame_bgra(time)?;
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Ok(bgra)
    }

    /// How many decoders are open right now — the lifetime invariant is
    /// only observable from here, so this exists for its test.
    #[cfg(test)]
    pub fn open_decoders(&self) -> usize {
        self._state.lock().map(|s| s.open_decoders()).unwrap_or(0)
    }

    /// Renders one frame as BGRA rows — what a raw-video pipe wants.
    /// Render over nothing — for PNGs and ProRes 4444 exports with alpha.
    pub fn set_transparent_plate(&mut self, on: bool) {
        self.engine.set_transparent_plate(on);
    }

    pub fn frame_bgra(&mut self, time: f64) -> Result<Vec<u8>, String> {
        if let Ok(mut state) = self._state.lock() {
            state.retain_only_active(time, &self.registry);
        }
        self.engine
            .render_to_texture_with_overlay(
                time,
                &self.target,
                self.width,
                self.height,
                self.overlay.as_ref(),
            )
            .map_err(|e| format!("render at {time}s: {e:?}"))?;
        Ok(self.read_back())
    }

    fn read_back(&self) -> Vec<u8> {
        let unpadded = self.width * 4;
        // wgpu requires 256-byte-aligned rows for texture→buffer copies.
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = unpadded.div_ceil(align) * align;
        let buffer = self.ctx.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("promo-cli-readback"),
            size: (padded * self.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .ctx
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            wgpu::ImageCopyTexture {
                texture: &self.target,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::ImageCopyBuffer {
                buffer: &buffer,
                layout: wgpu::ImageDataLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        self.ctx.queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.ctx.device.poll(wgpu::Maintain::Wait);
        let mapped = slice.get_mapped_range();
        let mut out = Vec::with_capacity((unpadded * self.height) as usize);
        for row in 0..self.height as usize {
            let start = row * padded as usize;
            out.extend_from_slice(&mapped[start..start + unpadded as usize]);
        }
        drop(mapped);
        buffer.unmap();
        out
    }
}

/// How an export ended, when it did not fail.
#[derive(Debug, PartialEq, Eq)]
pub enum ExportOutcome {
    Finished,
    /// The progress callback said stop. The partial file is REMOVED: an
    /// mp4 that ends mid-scene but plays looks exported, and a cancelled
    /// export must never leave something that looks like an answer.
    Cancelled,
}

/// Everything an mp4 export needs decided up front.
pub struct ExportSettings {
    pub width: u32,
    pub height: u32,
    /// H.264 (mp4) by default; ProRes 422 HQ or 4444 (mov).
    pub codec: promo_media::VideoCodec,
    /// Keep alpha: the project renders over nothing and the frames'
    /// alpha goes into a ProRes 4444.
    pub alpha: bool,
    /// Seconds on the composition timeline.
    pub start: f64,
    pub end: f64,
    pub fps: f64,
    /// Host-rasterized overlay (watermark) over every frame: PREMULTIPLIED
    /// BGRA, stretched over the canvas. None exports clean.
    pub overlay: Option<(Vec<u8>, u32, u32)>,
}

/// Renders `project` straight into the encoder as raw BGRA — no
/// intermediate PNGs, no temp directory the size of the uncompressed
/// video. Encoding lives in promo-media, so every front end writes video
/// the same way.
///
/// `progress` is called once per encoded frame with (done, total);
/// returning false cancels. The CLI prints from it; the FFI's export job
/// stores it for polling.
pub fn export_video(
    project: &Project,
    out: &std::path::Path,
    settings: &ExportSettings,
    progress: &mut dyn FnMut(usize, usize) -> bool,
    proxy: ProxyPolicy,
) -> Result<ExportOutcome, String> {
    let ExportSettings {
        width,
        height,
        start,
        end,
        fps,
        ref overlay,
        ..
    } = *settings;
    let count = (((end - start) * fps).round() as usize).max(1);

    let mut renderer = Renderer::with_proxy(project, width, height, proxy)?;
    renderer.set_transparent_plate(settings.alpha);
    if let Some((bgra, overlay_width, overlay_height)) = overlay {
        renderer.set_overlay(Some((bgra, *overlay_width, *overlay_height)))?;
    }
    let audio = build_soundtrack_between(project, start, end)?;
    let chapters: Vec<(f64, String)> = project
        .meta
        .markers
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|m| m.kind == promo_model::MarkerKind::Chapter)
        .map(|m| (m.time, m.name.clone()))
        .collect();
    let spec = promo_media::EncodeSpec {
        chapters,
        chapters_end: (settings.end - settings.start).max(0.0),
        codec: if settings.alpha {
            promo_media::VideoCodec::ProRes4444
        } else {
            settings.codec
        },
        alpha: settings.alpha,
        width,
        height,
        fps,
        quality: 18,
        audio,
    };
    let registry = Registry::with_defaults();
    let mut encoder = registry
        .open_encoder(out, &spec)
        .map_err(|e| e.to_string())?;

    for i in 0..count {
        let time = start + i as f64 / fps;
        let mut bgra = renderer.frame_bgra(time)?;
        if settings.alpha {
            unpremultiply(&mut bgra);
        }
        encoder.write_frame(&bgra).map_err(|e| e.to_string())?;
        if !progress(i + 1, count) {
            // Dropping the encoder kills its ffmpeg (promo-media's Drop),
            // which is what releases the file for deletion on Windows.
            drop(encoder);
            match std::fs::remove_file(out) {
                Ok(()) => {}
                // A cancel that lands before ffmpeg created the file is the
                // promised state already: nothing left behind.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                // Said out loud: a partial mp4 that survives a cancel looks
                // exported, which is worse than an error.
                Err(e) => {
                    return Err(format!(
                        "cancelled, but the partial file could not be removed ({}): {e}",
                        out.display()
                    ))
                }
            }
            return Ok(ExportOutcome::Cancelled);
        }
    }
    encoder.finish().map_err(|e| e.to_string())?;
    Ok(ExportOutcome::Finished)
}

/// The compositor's output is premultiplied; an alpha container wants
/// straight alpha.
pub(crate) fn unpremultiply(bgra: &mut [u8]) {
    for px in bgra.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            px[0] = ((px[0] as u32 * 255 + a / 2) / a).min(255) as u8;
            px[1] = ((px[1] as u32 * 255 + a / 2) / a).min(255) as u8;
            px[2] = ((px[2] as u32 * 255 + a / 2) / a).min(255) as u8;
        }
    }
}

/// Writes RGBA rows as a picture in the format the extension names — a
/// PNG, normally. A JPEG has no alpha, so an opaque picture is written
/// without it and a transparent one is refused, naming PNG. The bytes are
/// encoded before the file is touched: a failed encode used to leave a
/// 0-byte file behind (issue #23).
pub fn write_png(
    path: &std::path::Path,
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<(), String> {
    let format = image::ImageFormat::from_path(path)
        .map_err(|_| format!("{}: name a .png (or .jpg) file", path.display()))?;
    let picture = image::RgbaImage::from_raw(width, height, rgba.to_vec()).ok_or_else(|| {
        format!(
            "{}: {width}x{height} does not match the pixels",
            path.display()
        )
    })?;
    let picture = if format == image::ImageFormat::Jpeg {
        if picture.pixels().any(|p| p[3] != 255) {
            return Err(format!(
                "{}: the picture is transparent and a JPEG cannot keep that — use a .png path",
                path.display()
            ));
        }
        image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(picture).to_rgb8())
    } else {
        image::DynamicImage::ImageRgba8(picture)
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, format)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(path, bytes.into_inner()).map_err(|e| format!("{}: {e}", path.display()))
}

/// One audio input decoded the way the mix hears it: the file, at the
/// input's speed, through the resource's effect chain (rung 21), and its
/// normalize applied as one static gain planned over the part of the take
/// the layer plays (issue #25: its included ranges, not the whole file) —
/// the rule the apps' stems follow, measured the same way (BS.1770, pauses
/// gated out). None when the file is gone or has no sound.
fn decode_input(
    project: &Project,
    reader: &dyn promo_media::AudioReader,
    input: &promo_timeline::AudioInput,
) -> Result<
    Option<(
        promo_media::AudioBuffer,
        f64,
        Option<promo_media::loudness::NormalizePlan>,
    )>,
    String,
> {
    use promo_media::TrackSelection;
    use promo_timeline::AudioSource;
    const SAMPLE_RATE: u32 = 48_000;
    const CHANNELS: u16 = 2;
    let path = match &input.source {
        AudioSource::Resource(id) => project
            .resource(id)
            .and_then(|res| project.resource_path(res)),
        AudioSource::VoiceClip(filename) => {
            let candidate = project.dir.join("Resources").join(filename);
            candidate.is_file().then_some(candidate)
        }
    };
    let Some(path) = path else { return Ok(None) };
    let chain: Option<&[promo_model::AudioEffect]> = match &input.source {
        AudioSource::Resource(id) => project
            .resource(id)
            .and_then(|res| res.audio_effects.as_deref()),
        AudioSource::VoiceClip(_) => None,
    };
    let effects: Option<String> = chain.and_then(promo_media::effects_chain);
    let speed = if input.speed.is_finite() {
        input.speed.clamp(0.1, 10.0)
    } else {
        1.0
    };
    let selection = if input.single_track {
        TrackSelection::First
    } else if input.disabled_audio_track_indices.is_empty() {
        TrackSelection::All
    } else {
        TrackSelection::Except(input.disabled_audio_track_indices.clone())
    };
    // Decode first: a layer contributes only if its asset has audio, which
    // most screen recordings do not. The stretched stream has its own
    // clock; source seconds divide by `speed` to index it.
    let decoded = reader
        .read_tracks_with(
            &path,
            SAMPLE_RATE,
            CHANNELS,
            speed,
            &selection,
            effects.as_deref(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let Some(mut audio) = decoded else {
        return Ok(None);
    };
    // The core's stages — de-essers, normalize's gain, the limiter — on
    // the chain's output, the passes the apps' stems run too.
    let mut plan = None;
    let frame = |source: f64| (source.max(0.0) / speed * SAMPLE_RATE as f64).round() as usize;
    let spans: Option<Vec<(usize, usize)>> = input.included_ranges.as_ref().map(|ranges| {
        ranges
            .iter()
            .map(|r| (frame(r.start), frame(r.end)))
            .collect()
    });
    if let Some(finisher) = chain.and_then(|chain| {
        promo_media::dynamics::Finisher::new(chain, CHANNELS as usize, SAMPLE_RATE as f64, spans)
    }) {
        let (samples, finished) = finisher.run(&audio.samples);
        audio.samples = samples;
        plan = finished;
    }
    Ok(Some((audio, speed, plan)))
}

/// A normalize that will land more than 1 LU short of its target — the
/// take's peaks already at the ceiling — named per layer, before a render
/// leaves it quieter than asked without a word (issue #24).
pub fn normalize_findings(project: &Project) -> Vec<String> {
    let registry = Registry::with_defaults();
    let reader = registry.audio_reader();
    let renderable = |layer: &promo_model::ProjectLayer| -> bool {
        match layer.resource_id.as_deref() {
            Some(id) => !project.is_missing(id),
            None => true,
        }
    };
    let lowered = project.meta.lowered();
    let (inputs, _) = promo_timeline::audio_graph(&lowered, &renderable);
    let mut found = Vec::new();
    for input in &inputs {
        let promo_timeline::AudioSource::Resource(id) = &input.source else {
            continue;
        };
        let Some(resource) = project.resource(id) else {
            continue;
        };
        if resource
            .audio_effects
            .as_deref()
            .and_then(promo_media::loudness::normalize_target)
            .is_none()
        {
            continue;
        }
        let Ok(Some((_, _, Some(plan)))) = decode_input(project, reader, input) else {
            continue;
        };
        let (Some(short), Some(reaches)) = (plan.short_by(), plan.reaches_lufs()) else {
            continue;
        };
        let layer = lowered
            .layers
            .iter()
            .flatten()
            .find(|l| l.id == input.layer_id)
            .map_or(input.layer_id.as_str(), |l| l.name.as_str());
        let why = if plan.held_by_peaks {
            format!(
                "the take's peaks ({:+.1} dBFS) leave no room under the {} dBFS ceiling, so it \
                 is turned up only as far as they allow; add a limiter after it \
                 ({{\"kind\": \"limiter\"}}), or lower the target",
                plan.peak_db.unwrap_or(0.0),
                promo_media::loudness::PEAK_CEILING_DB
            )
        } else {
            format!(
                "a normalize moves a take at most {} dB; record it louder, or lower the target",
                promo_media::loudness::MAX_GAIN_DB
            )
        };
        found.push(format!(
            "layer \"{layer}\": normalize reaches {reaches:.1} LUFS, {short:.1} LU short of the \
             {:.1} asked — {why}",
            plan.target_lufs,
        ));
    }
    found
}

/// The loudness numbers of one sound, as the mix hears it.
#[derive(Debug, Clone, Default)]
pub struct Loudness {
    pub integrated_lufs: Option<f64>,
    pub loudness_range: Option<f64>,
    pub sample_peak_db: Option<f64>,
    pub true_peak_db: Option<f64>,
}

impl Loudness {
    fn measure(
        samples: &[f32],
        channels: usize,
        rate: f64,
        spans: Option<&[(usize, usize)]>,
    ) -> Self {
        let Some(mut meter) = promo_media::loudness::LoudnessMeter::new(channels, rate) else {
            return Self::default();
        };
        for piece in promo_media::loudness::played_frames(samples, channels, spans) {
            meter.push(piece);
        }
        let peak = meter.peak() as f64;
        Self {
            integrated_lufs: meter.integrated_lufs(),
            loudness_range: meter.loudness_range(),
            sample_peak_db: (peak > 0.0).then(|| 20.0 * peak.log10()),
            true_peak_db: meter.true_peak_db(),
        }
    }

    fn to_json(&self) -> serde_json::Value {
        let round = |v: Option<f64>| v.map(|v| (v * 10.0).round() / 10.0);
        serde_json::json!({
            "integratedLufs": round(self.integrated_lufs),
            "loudnessRange": round(self.loudness_range),
            "samplePeakDb": round(self.sample_peak_db),
            "truePeakDb": round(self.true_peak_db),
        })
    }

    fn to_text(&self) -> String {
        let show =
            |v: Option<f64>, unit: &str| v.map_or("—".to_string(), |v| format!("{v:.1} {unit}"));
        format!(
            "{}, range {}, peak {} (true {})",
            show(self.integrated_lufs, "LUFS"),
            show(self.loudness_range, "LU"),
            show(self.sample_peak_db, "dBFS"),
            show(self.true_peak_db, "dBTP")
        )
    }
}

/// One sounding layer's loudness: its resource through its effects, over
/// the part of it the layer plays, and the normalize it carries.
#[derive(Debug, Clone)]
pub struct LayerLoudness {
    pub layer_id: String,
    pub name: String,
    pub resource_id: Option<String>,
    pub loudness: Loudness,
    pub normalize: Option<promo_media::loudness::NormalizePlan>,
}

/// `promo loudness`: every sounding layer and the whole mix (issue #38).
#[derive(Debug, Clone, Default)]
pub struct LoudnessReport {
    pub layers: Vec<LayerLoudness>,
    pub mix: Option<Loudness>,
}

impl LoudnessReport {
    pub fn to_json(&self) -> serde_json::Value {
        let layers: Vec<serde_json::Value> = self
            .layers
            .iter()
            .map(|l| {
                let mut v = l.loudness.to_json();
                v["layer"] = serde_json::json!(l.layer_id);
                v["name"] = serde_json::json!(l.name);
                v["resource"] = serde_json::json!(l.resource_id);
                if let Some(plan) = &l.normalize {
                    v["normalize"] = serde_json::json!({
                        "targetLufs": plan.target_lufs,
                        "gainDb": (plan.gain_db * 10.0).round() / 10.0,
                        "reachesLufs": plan.reaches_lufs().map(|r| (r * 10.0).round() / 10.0),
                        "heldByPeaks": plan.held_by_peaks,
                    });
                }
                v
            })
            .collect();
        serde_json::json!({
            "layers": layers,
            "mix": self.mix.as_ref().map(Loudness::to_json),
        })
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for l in &self.layers {
            out.push_str(&format!("layer \"{}\": {}", l.name, l.loudness.to_text()));
            if let Some(plan) = &l.normalize {
                out.push_str(&format!(
                    " — normalized by {:+.1} dB toward {:.1} LUFS",
                    plan.gain_db, plan.target_lufs
                ));
                if let Some(short) = plan.short_by() {
                    out.push_str(&format!(", {short:.1} LU short"));
                }
            }
            out.push('\n');
        }
        match &self.mix {
            Some(mix) => out.push_str(&format!("mix: {}", mix.to_text())),
            None => out.push_str("mix: silent"),
        }
        out
    }
}

/// The loudness of every sounding layer (only those playing `resource`,
/// when named) and of the whole mix.
pub fn loudness_report(
    project: &Project,
    resource: Option<&str>,
) -> Result<LoudnessReport, String> {
    const SAMPLE_RATE: f64 = 48_000.0;
    let registry = Registry::with_defaults();
    let reader = registry.audio_reader();
    let renderable = |layer: &promo_model::ProjectLayer| -> bool {
        match layer.resource_id.as_deref() {
            Some(id) => !project.is_missing(id),
            None => true,
        }
    };
    let lowered = project.meta.lowered();
    let (inputs, _) = promo_timeline::audio_graph(&lowered, &renderable);
    let mut report = LoudnessReport::default();
    for input in &inputs {
        let resource_id = match &input.source {
            promo_timeline::AudioSource::Resource(id) => Some(id.clone()),
            promo_timeline::AudioSource::VoiceClip(_) => None,
        };
        if resource.is_some() && resource_id.as_deref() != resource {
            continue;
        }
        let Some((audio, speed, plan)) = decode_input(project, reader, input)? else {
            continue;
        };
        let frame = |source: f64| (source.max(0.0) / speed * SAMPLE_RATE).round() as usize;
        let spans: Option<Vec<(usize, usize)>> = input.included_ranges.as_ref().map(|ranges| {
            ranges
                .iter()
                .map(|r| (frame(r.start), frame(r.end)))
                .collect()
        });
        let name = lowered
            .layers
            .iter()
            .flatten()
            .find(|l| l.id == input.layer_id)
            .map_or(input.layer_id.clone(), |l| l.name.clone());
        report.layers.push(LayerLoudness {
            layer_id: input.layer_id.clone(),
            name,
            resource_id,
            loudness: Loudness::measure(&audio.samples, 2, SAMPLE_RATE, spans.as_deref()),
            normalize: plan,
        });
    }
    if let Some(mix) = build_soundtrack(project, project.duration())? {
        report.mix = Some(Loudness::measure(
            &mix.samples,
            mix.channels as usize,
            mix.sample_rate as f64,
            None,
        ));
    }
    Ok(report)
}

/// The composition's soundtrack: the apps' mix graph (`audio_inputs` —
/// which layers sound, which slice plays where, at what level, ducked by
/// whom) executed by the core mixer. Trims, media cuts, extended pauses,
/// speed (pitch preserved), keyframed volume through the perceptual taper,
/// focus ducking and disabled tracks all land here, so `promo video` and
/// the Mac export describe the same sound.
pub fn build_soundtrack(
    project: &Project,
    duration: f64,
) -> Result<Option<promo_media::AudioBuffer>, String> {
    build_soundtrack_between(project, 0.0, duration)
}

/// [`build_soundtrack`] for the timeline's `[start, end)` — the window an
/// export writes. `promo video --from 5` used to mix sound from zero while
/// its frames began at 5, so every word landed five seconds early
/// (review 2026-09-27, P2-31).
pub fn build_soundtrack_between(
    project: &Project,
    start: f64,
    end: f64,
) -> Result<Option<promo_media::AudioBuffer>, String> {
    let start = start.max(0.0);
    let duration = end;
    use promo_engine::{mix_chunk, MixInput};
    use promo_timeline::{audio_graph, level_points_ducked, scaled_segments, VolumePoint};

    const SAMPLE_RATE: u32 = 48_000;
    const CHANNELS: u16 = 2;

    if duration <= 0.0 || end <= start {
        return Ok(None);
    }
    let registry = Registry::with_defaults();
    let reader = registry.audio_reader();

    // A layer whose file is gone contributes nothing (Swift `renderableLayers`).
    let renderable = |layer: &promo_model::ProjectLayer| -> bool {
        match layer.resource_id.as_deref() {
            Some(id) => !project.is_missing(id),
            None => true,
        }
    };
    // Stage members (rung 33) sound like any layer, so the mix walks the
    // lowered form the engine draws.
    let lowered = project.meta.lowered();
    let (inputs, focus) = audio_graph(&lowered, &renderable);

    // One placed slice of decoded PCM with its level curve.
    struct Placed {
        samples: Vec<f32>,
        start_time: f64,
        points: Vec<VolumePoint>,
    }
    let mut placed: Vec<Placed> = Vec::new();

    for input in &inputs {
        let Some((audio, speed, _plan)) = decode_input(project, reader, input)? else {
            continue;
        };
        let asset_seconds = audio.duration_s() * speed;

        let ranges = match &input.included_ranges {
            Some(ranges) => ranges.clone(),
            None => vec![promo_model::VideoTrimRange {
                start: 0.0,
                end: asset_seconds,
            }],
        };
        if ranges.is_empty() {
            continue;
        }
        let start_output = input.start_time.max(0.0);
        if start_output >= duration {
            continue;
        }
        let layer_limit = input
            .duration_cap
            .unwrap_or(f64::MAX)
            .min(duration - start_output);
        if layer_limit <= 0.0 {
            continue;
        }
        let segments = scaled_segments(
            &ranges,
            start_output,
            layer_limit,
            &input.extended_pauses,
            speed,
        );
        if segments.is_empty() {
            continue;
        }
        let track_start = segments
            .iter()
            .map(|s| s.output_start)
            .fold(f64::MAX, f64::min);
        let track_end = segments
            .iter()
            .map(|s| s.output_start + s.output_duration)
            .fold(f64::MIN, f64::max);
        let base_volume = input.volume.clamp(0.0, 1.0);
        let automation = input.volume_points.clone().unwrap_or_else(|| {
            vec![VolumePoint {
                time: track_start,
                volume: base_volume,
            }]
        });
        let points = level_points_ducked(
            &automation,
            track_start,
            track_end,
            &focus,
            input.is_focused,
        );

        let frame = CHANNELS as usize;
        for seg in segments {
            // Index the STRETCHED stream: a slice at source 4s of a 2x clip
            // begins 2s into the PCM ffmpeg produced.
            let from = ((seg.source_start / speed) * SAMPLE_RATE as f64).round() as usize * frame;
            let take = (seg.output_duration * SAMPLE_RATE as f64).round() as usize * frame;
            if from >= audio.samples.len() || take == 0 {
                continue;
            }
            let to = (from + take).min(audio.samples.len());
            placed.push(Placed {
                samples: audio.samples[from..to].to_vec(),
                start_time: seg.output_start,
                points: points.clone(),
            });
        }
    }
    if placed.is_empty() {
        return Ok(None);
    }

    let frames = ((end - start) * SAMPLE_RATE as f64).ceil() as usize;
    let mut output = vec![0.0f32; frames * CHANNELS as usize];
    let mix_inputs: Vec<MixInput> = placed
        .iter()
        .map(|p| MixInput {
            samples: &p.samples,
            start_time: p.start_time,
            points: &p.points,
        })
        .collect();
    mix_chunk(
        &mut output,
        CHANNELS as usize,
        SAMPLE_RATE as f64,
        start,
        &mix_inputs,
    );

    Ok(Some(promo_media::AudioBuffer {
        samples: output,
        channels: CHANNELS,
        sample_rate: SAMPLE_RATE,
    }))
}

#[cfg(test)]
mod tests {

    /// Issue #23: a .jpg writes a JPEG (an opaque picture loses only its
    /// alpha channel), a transparent one is refused, and a refusal leaves
    /// no file behind — the old writer left 0 bytes.
    #[test]
    fn a_jpeg_path_writes_a_jpeg_and_a_refusal_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("promo-jpeg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let opaque = [200u8, 30, 30, 255].repeat(8 * 4);
        let jpg = dir.join("sheet.jpg");
        write_png(&jpg, &opaque, 8, 4).unwrap();
        let back = image::open(&jpg).unwrap();
        assert_eq!((back.width(), back.height()), (8, 4));
        assert!(image::ImageFormat::from_path(&jpg).unwrap() == image::ImageFormat::Jpeg);
        assert_eq!(
            &std::fs::read(&jpg).unwrap()[..2],
            &[0xFF, 0xD8],
            "JPEG bytes"
        );

        let clear = [200u8, 30, 30, 0].repeat(8 * 4);
        let refused = dir.join("clear.jpg");
        let err = write_png(&refused, &clear, 8, 4).unwrap_err();
        assert!(err.contains("use a .png path"), "{err}");
        assert!(!refused.exists());
        let odd = dir.join("sheet.xyz");
        assert!(write_png(&odd, &opaque, 8, 4).is_err());
        assert!(!odd.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
    use super::*;
    use std::process::Command;

    /// Writes a tone file with ffmpeg's `sine` source; None when ffmpeg is
    /// not around.
    fn tone(path: &std::path::Path, hz: u32, seconds: f64) -> bool {
        Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={hz}:sample_rate=48000:duration={seconds}"),
                "-c:a",
                "pcm_s16le",
            ])
            .arg(path)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn rms(audio: &promo_media::AudioBuffer, from: f64, to: f64) -> f32 {
        let frame = audio.channels as usize;
        let a = (from * audio.sample_rate as f64) as usize * frame;
        let b = ((to * audio.sample_rate as f64) as usize * frame).min(audio.samples.len());
        let slice = &audio.samples[a..b];
        (slice.iter().map(|s| s * s).sum::<f32>() / slice.len().max(1) as f32).sqrt()
    }

    /// Issue #13: a looping layer's SOUND starts over like its picture —
    /// `looped` on the resource, `beyondEnd: "loop"` on the layer, trimmed or
    /// not, and inside a composition. A 3 s tone trimmed to 0.5–2.5 (or
    /// whole) under a 9 s layer used to play once and then render silence
    /// (-91 dB in the issue's volumedetect windows). Every 0.6 s window to
    /// the layer's end must sound at the first pass's level.
    #[test]
    fn a_looping_sound_repeats_for_the_whole_layer() {
        let dir = std::env::temp_dir().join(format!("promo-audio-loop-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        if !tone(&dir.join("Resources/bed.wav"), 220, 3.0) {
            eprintln!("no ffmpeg; skipping");
            return;
        }
        let write = |resource_extra: &str, layer_extra: &str, nested: bool| {
            let bed = format!(
                r#"{{"id":"bed","kind":"audio","filename":"bed.wav","displayName":"bed","addedAt":0,
                    "duration":3,"imageCuts":[],"disabledAudioTrackIndices":[]{resource_extra}}}"#
            );
            let layer = format!(
                r#"{{"id":"bedL","name":"bed","sortIndex":0,"kind":"audio","isEnabled":true,
                    "startTime":0,"duration":9,"resourceID":"bed","keyframes":[]{layer_extra}}}"#
            );
            let (resources, layers) = if nested {
                (
                    format!(
                        r#"{bed},{{"id":"C","kind":"composition","filename":"","displayName":"C","addedAt":0,"duration":9,
                            "pixelWidth":64,"pixelHeight":64,"imageCuts":[],"disabledAudioTrackIndices":[],
                            "composition":{{"canvasWidth":64,"canvasHeight":64,"layers":[{layer}]}}}}"#
                    ),
                    r#"{"id":"show","name":"show","sortIndex":0,"kind":"video","isEnabled":true,
                        "startTime":0,"duration":9,"resourceID":"C","keyframes":[]}"#
                        .to_string(),
                )
            } else {
                (bed, layer)
            };
            std::fs::write(
                dir.join("metadata.json"),
                format!(
                    r#"{{"id":"P","name":"loop","createdAt":0,"state":"recorded","minReaderVersion":50,
                    "trimStart":0,"trimEnd":9,"videoDuration":9,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"}},
                    "resources":[{resources}],"layers":[{layers}]}}"#
                ),
            )
            .unwrap();
        };
        let trim = r#","trimStart":0.5,"trimEnd":2.5"#;
        let cases = [
            (
                "resource looped, trimmed",
                format!(r#"{trim},"looped":true"#),
                "",
                false,
            ),
            (
                "layer beyondEnd loop, trimmed",
                trim.to_string(),
                r#","beyondEnd":"loop""#,
                false,
            ),
            (
                "resource looped, untrimmed",
                r#","looped":true"#.to_string(),
                "",
                false,
            ),
            (
                "inside a composition",
                trim.to_string(),
                r#","beyondEnd":"loop""#,
                true,
            ),
        ];
        let db = |audio: &promo_media::AudioBuffer, a: f64, b: f64| {
            20.0 * rms(audio, a, b).max(1e-6).log10()
        };
        for (name, resource_extra, layer_extra, nested) in cases {
            write(&resource_extra, layer_extra, nested);
            let project = crate::project::Project::open(&dir).expect("project");
            let mix = build_soundtrack(&project, 9.0)
                .expect("mixes")
                .expect("has sound");
            let first = db(&mix, 0.2, 0.8);
            assert!(
                first > -30.0,
                "{name}: the first pass sounds ({first:.1} dB)"
            );
            for from in [2.2, 3.2, 4.6, 6.2, 8.2] {
                let level = db(&mix, from, from + 0.6);
                assert!(
                    (level - first).abs() < 1.0,
                    "{name}: {from}-{} s is at the first pass's level: {level:.1} dB vs {first:.1} dB",
                    from + 0.6
                );
            }
        }
        // Hold (the default without `looped`) still plays once.
        write(trim, "", false);
        let project = crate::project::Project::open(&dir).expect("project");
        let mix = build_soundtrack(&project, 9.0)
            .expect("mixes")
            .expect("has sound");
        assert!(db(&mix, 4.0, 5.0) < -80.0, "a held sound does not repeat");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue #17: an audio layer on a VIDEO resource (an mp4 with AAC)
    /// plays the video's sound, through its media cut — it used to render no
    /// audio stream at all. The clip sounds only in source 7–13 s; the cut
    /// 7.1–13.1 under a layer at 1 s for 6 s is heard from 1 s to 7 s, and
    /// only there (a cut ignored would play the silent first seconds).
    #[test]
    fn an_audio_layer_plays_a_videos_sound_through_its_cut() {
        let dir = std::env::temp_dir().join(format!("promo-audio-video-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let made = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=gray:s=64x64:r=10:d=20",
                "-f",
                "lavfi",
                "-i",
                "aevalsrc=0.5*sin(2*PI*440*t)*between(t\\,7\\,13):s=48000:d=20",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-shortest",
            ])
            .arg(dir.join("Resources/av.mp4"))
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !made {
            eprintln!("no ffmpeg with libx264; skipping");
            return;
        }
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"av","createdAt":0,"state":"recorded",
                "trimStart":0,"trimEnd":10,"videoDuration":10,"subtitles":[],
                "compositionSettings":{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"},
                "resources":[{"id":"snd","kind":"video","filename":"av.mp4","displayName":"av","addedAt":0,
                  "duration":20,"imageCuts":[],"disabledAudioTrackIndices":[],
                  "mediaCuts":[{"id":"c","trimStart":7.1,"trimEnd":13.1}]}],
                "layers":[{"id":"orig","name":"orig","sortIndex":0,"kind":"audio","isEnabled":true,
                  "startTime":1,"duration":6,"resourceID":"snd","mediaCutID":"c","keyframes":[]}]}"#,
        )
        .unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mix = build_soundtrack(&project, 10.0)
            .expect("mixes")
            .expect("an audio layer on a video has sound");
        let db = |a: f64, b: f64| 20.0 * rms(&mix, a, b).max(1e-6).log10();
        assert!(
            db(0.0, 0.9) < -60.0,
            "silent before the layer: {:.1}",
            db(0.0, 0.9)
        );
        for from in [1.2, 3.0, 5.0, 6.2] {
            assert!(
                db(from, from + 0.5) > -20.0,
                "the cut sounds at {from} s: {:.1} dB",
                db(from, from + 0.5)
            );
        }
        assert!(
            db(7.2, 9.5) < -60.0,
            "silent after the layer: {:.1}",
            db(7.2, 9.5)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An export's sound is the window it writes (review 2026-09-27,
    /// P2-31): a voice starting at 1 s is heard from the first sample of
    /// an export that starts at 1 s. `promo video --from 1` used to mix
    /// from zero, so the file opened on a second of silence and every word
    /// landed a second early.
    #[test]
    fn a_window_starting_late_hears_what_plays_there() {
        let dir = std::env::temp_dir().join(format!("promo-window-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        if !tone(&dir.join("Resources/voice.wav"), 440, 1.0) {
            eprintln!("no ffmpeg; skipping");
            return;
        }
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"window","createdAt":0,"state":"recorded","minReaderVersion":18,
                "trimStart":0,"trimEnd":3,"videoDuration":3,"subtitles":[],
                "compositionSettings":{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"},
                "resources":[{"id":"A","kind":"audio","filename":"voice.wav","displayName":"v","addedAt":0,
                  "duration":1,"imageCuts":[],"disabledAudioTrackIndices":[]}],
                "layers":[{"id":"L","name":"voice","sortIndex":0,"kind":"audio","isEnabled":true,
                  "startTime":1,"duration":1,"resourceID":"A","keyframes":[]}]}"#,
        )
        .unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let late = build_soundtrack_between(&project, 1.0, 2.0)
            .expect("mixes")
            .expect("has sound");
        assert!(
            (late.duration_s() - 1.0).abs() < 0.01,
            "{}",
            late.duration_s()
        );
        // ffmpeg's sine plays at one-eighth amplitude: an RMS near 0.088.
        assert!(
            rms(&late, 0.05, 0.5) > 0.05,
            "the voice from the window's start: {}",
            rms(&late, 0.05, 0.5)
        );
        assert!(
            build_soundtrack_between(&project, 0.0, 1.0)
                .expect("mixes")
                .is_none(),
            "nothing sounds before 1 s, so that window has no track"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A mono 16-bit WAV of `samples` at 48 kHz.
    fn write_wav(path: &std::path::Path, samples: &[f32]) {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())
            .collect();
        let mut out = Vec::with_capacity(44 + data.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&48_000u32.to_le_bytes());
        out.extend_from_slice(&96_000u32.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        std::fs::write(path, out).unwrap();
    }

    /// Issues #24, #25: a layer playing the quiet half of a loud-then-quiet
    /// take hears that half at the target — the gain is measured over the
    /// cut it plays, not the whole file — and validate's finding for a
    /// target past the ±24 dB range names that limit.
    #[test]
    fn normalize_measures_the_cut_a_layer_plays() {
        let dir = std::env::temp_dir().join(format!("promo-normcut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let tone = |amp: f32| {
            (0..4 * 48_000).map(move |i| {
                amp * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin()
            })
        };
        let take: Vec<f32> = tone(0.3).chain(tone(0.03)).collect();
        write_wav(&dir.join("Resources/lq.wav"), &take);
        let write = |target: f64| {
            std::fs::write(
                dir.join("metadata.json"),
                format!(
                    r#"{{"id":"P","name":"cut","createdAt":0,"state":"recorded","minReaderVersion":21,
                    "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"}},
                    "resources":[{{"id":"A","kind":"audio","filename":"lq.wav","displayName":"v","addedAt":0,
                      "duration":8,"mediaCuts":[{{"id":"quiet","trimStart":4,"trimEnd":8}}],
                      "audioEffects":[{{"kind":"normalize","targetLufs":{target}}}]}}],
                    "layers":[{{"id":"L","name":"quiet half","sortIndex":0,"kind":"audio","isEnabled":true,
                      "startTime":0,"duration":4,"resourceID":"A","mediaCutID":"quiet","keyframes":[]}}]}}"#
                ),
            )
            .unwrap();
            crate::project::Project::open(&dir).expect("project")
        };
        let project = write(-20.0);
        let mixed = match build_soundtrack_between(&project, 0.0, 4.0) {
            Ok(Some(audio)) => audio,
            other => {
                eprintln!("no ffmpeg here ({:?}); skipping", other.err());
                return;
            }
        };
        let lufs = promo_media::loudness::integrated_lufs(&mixed.samples, 2, 48_000.0).unwrap();
        assert!(
            (lufs + 20.0).abs() < 0.5,
            "the quiet half lands on -20: {lufs}"
        );
        assert!(normalize_findings(&project).is_empty());
        let far = normalize_findings(&write(-5.0));
        assert!(
            far.iter()
                .any(|f| f.contains("layer \"quiet half\"") && f.contains("at most 24 dB")),
            "{far:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Normalize is one loudness on every host (review 2026-09-27, P2-30):
    /// a quiet narration that speaks a third of the time lands on its
    /// target as BS.1770 measures it — ffmpeg's loudnorm rode the level
    /// through the file and the apps planned from an RMS the pauses pulled
    /// down. Listed before or after a compressor it lands on the same
    /// target: the gain is planned from what the whole chain produced.
    #[test]
    fn narration_with_pauses_lands_on_its_target() {
        let dir = std::env::temp_dir().join(format!("promo-loudness-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let mut narration = Vec::new();
        for _ in 0..6 {
            narration.extend(
                (0..48_000).map(|i| {
                    0.03 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin()
                }),
            );
            narration.extend(std::iter::repeat_n(0.0f32, 96_000));
        }
        write_wav(&dir.join("Resources/voice.wav"), &narration);
        let mix = |effects: &str| {
            std::fs::write(
                dir.join("metadata.json"),
                format!(
                    r#"{{"id":"P","name":"level","createdAt":0,"state":"recorded","minReaderVersion":21,
                    "trimStart":0,"trimEnd":18,"videoDuration":18,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"}},
                    "resources":[{{"id":"A","kind":"audio","filename":"voice.wav","displayName":"v","addedAt":0,
                      "duration":18,"imageCuts":[],"disabledAudioTrackIndices":[],"audioEffects":{effects}}}],
                    "layers":[{{"id":"L","name":"voice","sortIndex":0,"kind":"audio","isEnabled":true,
                      "startTime":0,"duration":18,"resourceID":"A","keyframes":[]}}]}}"#
                ),
            )
            .unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            build_soundtrack_between(&project, 0.0, 18.0)
        };
        let dry = match mix("[]") {
            Ok(Some(audio)) => audio,
            other => {
                eprintln!("no ffmpeg here ({:?}); skipping", other.err());
                return;
            }
        };
        let lufs = |audio: &promo_media::AudioBuffer| {
            promo_media::loudness::integrated_lufs(&audio.samples, 2, 48_000.0).unwrap()
        };
        assert!(
            lufs(&dry) < -28.0,
            "the narration is quiet dry: {}",
            lufs(&dry)
        );
        let normalized = mix(r#"[{"kind":"normalize","targetLufs":-16}]"#)
            .unwrap()
            .unwrap();
        assert!(
            (lufs(&normalized) + 16.0).abs() < 0.2,
            "{}",
            lufs(&normalized)
        );
        let compressor = r#"{"kind":"compressor","thresholdDb":-30,"ratio":4}"#;
        let first = mix(&format!(r#"[{{"kind":"normalize"}},{compressor}]"#))
            .unwrap()
            .unwrap();
        let last = mix(&format!(r#"[{compressor},{{"kind":"normalize"}}]"#))
            .unwrap()
            .unwrap();
        assert!(
            (lufs(&first) + 16.0).abs() < 0.2,
            "normalize listed first: {}",
            lufs(&first)
        );
        assert!(
            (lufs(&last) + 16.0).abs() < 0.2,
            "normalize listed last: {}",
            lufs(&last)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue #14: an `audioFocus` layer's duck depth and ramp come from the
    /// project — `duckDb` and `duckRamp` on the focused layer — and without
    /// them the duck is the long-standing ≈ −14 dB over 0.1 s. A 220 Hz bed
    /// under a SILENT focused "voice" from 3 to 6 s, so the mix is the bed
    /// alone and its level is read straight off the buffer.
    #[test]
    fn a_focused_layer_ducks_by_its_own_depth_and_ramp() {
        let dir = std::env::temp_dir().join(format!("promo-duck-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        if !tone(&dir.join("Resources/bed.wav"), 220, 9.0) {
            eprintln!("no ffmpeg; skipping");
            return;
        }
        write_wav(&dir.join("Resources/voice.wav"), &vec![0.0f32; 48_000 * 3]);
        let mix = |duck: &str| {
            std::fs::write(
                dir.join("metadata.json"),
                format!(
                    r#"{{"id":"P","name":"duck","createdAt":0,"state":"recorded","minReaderVersion":50,
                    "trimStart":0,"trimEnd":9,"videoDuration":9,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"}},
                    "resources":[{{"id":"bed","kind":"audio","filename":"bed.wav","displayName":"bed","addedAt":0,
                      "duration":9,"imageCuts":[],"disabledAudioTrackIndices":[]}},
                      {{"id":"voice","kind":"audio","filename":"voice.wav","displayName":"voice","addedAt":0,
                      "duration":3,"imageCuts":[],"disabledAudioTrackIndices":[]}}],
                    "layers":[{{"id":"bedL","name":"bed","sortIndex":0,"kind":"audio","isEnabled":true,
                      "startTime":0,"duration":9,"resourceID":"bed","keyframes":[]}},
                      {{"id":"voiceL","name":"voice","sortIndex":1,"kind":"audio","isEnabled":true,
                      "startTime":3,"duration":3,"resourceID":"voice","keyframes":[],"audioFocus":true{duck}}}]}}"#
                ),
            )
            .unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            build_soundtrack(&project, 9.0)
                .expect("mixes")
                .expect("has sound")
        };
        let db = |audio: &promo_media::AudioBuffer, a: f64, b: f64| {
            20.0 * rms(audio, a, b).max(1e-6).log10()
        };
        let near = |what: &str, got: f32, want: f32| {
            assert!(
                (got - want).abs() < 0.3,
                "{what}: {got:.2} dB, want {want:.2} dB"
            );
        };

        // Today's duck: ≈ -14 dB, fully in at the voice's start.
        let default = mix("");
        let open = db(&default, 1.0, 2.0);
        near("default duck", db(&default, 3.2, 5.8) - open, -13.98);
        near("default: in by 3.0", db(&default, 3.0, 3.1) - open, -13.98);
        near("default: out by 6.1", db(&default, 6.1, 6.6) - open, 0.0);

        // A gentler, slower duck from the project.
        let set = mix(r#","duckDb":-6,"duckRamp":0.5"#);
        near("duckDb -6", db(&set, 3.2, 5.8) - open, -6.0);
        near("before the ramp", db(&set, 2.0, 2.45) - open, 0.0);
        near("after the ramp out", db(&set, 6.55, 7.5) - open, 0.0);
        // Half way down the 0.5 s ramp the gate is half way in amplitude:
        // 1 + (0.501 - 1) * 0.5 ≈ 0.75, ≈ -2.5 dB.
        let mid = db(&set, 2.74, 2.76) - open;
        assert!(
            (-3.2..-1.8).contains(&mid),
            "mid-ramp ({mid:.2} dB) is between open and ducked"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The headless soundtrack is the apps' mix: keyframed volume through
    /// the perceptual taper, a focused layer ducking everything else while
    /// it plays, trims placing a slice where the layer starts. Before this
    /// the CLI mixed every source at unity and `promo video` of a narrated
    /// project came out with the music never dipping under the voice.
    #[test]
    fn the_soundtrack_executes_the_apps_mix_graph() {
        let dir = std::env::temp_dir().join("promo-cli-soundtrack-test.promo");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).expect("dir");
        if !tone(&dir.join("Resources/music.wav"), 440, 8.0)
            || !tone(&dir.join("Resources/voice.wav"), 660, 2.0)
        {
            eprintln!("ffmpeg unavailable; skipping");
            return;
        }
        // Music 0…8s with a gain step to 0.25 at 6s (taper → 0.0625);
        // a SILENT focused voice at 2…4s that only ducks; a trimmed cut
        // of the music (4…5s of the file) placed at 9s.
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"mix","createdAt":0,"state":"recorded",
                "trimStart":0,"trimEnd":0,"videoDuration":0,"subtitles":[],
                "compositionSettings":{"canvasWidth":320,"canvasHeight":180,"backgroundColorHex":"000000"},
                "resources":[
                  {"id":"M","kind":"audio","filename":"music.wav","displayName":"m","addedAt":0,"duration":8,
                   "imageCuts":[],"disabledAudioTrackIndices":[],
                   "mediaCuts":[{"id":"C","name":"cut","trimStart":4,"trimEnd":5}]},
                  {"id":"V","kind":"audio","filename":"voice.wav","displayName":"v","addedAt":0,"duration":2,
                   "volume":0,"imageCuts":[],"disabledAudioTrackIndices":[]}],
                "layers":[
                  {"id":"BG","name":"bg","sortIndex":0,"kind":"background","isEnabled":true,"startTime":0,"duration":11,"keyframes":[]},
                  {"id":"L1","name":"music","sortIndex":1,"kind":"audio","isEnabled":true,"startTime":0,"duration":8,"resourceID":"M",
                   "keyframes":[{"id":"K0","time":0,"gain":1,"transitionDuration":0},{"id":"K1","time":6,"gain":0.25,"transitionDuration":0}]},
                  {"id":"L2","name":"voice","sortIndex":2,"kind":"audio","isEnabled":true,"startTime":2,"duration":2,"resourceID":"V",
                   "audioFocus":true,"keyframes":[]},
                  {"id":"L3","name":"cut","sortIndex":3,"kind":"audio","isEnabled":true,"startTime":9,"resourceID":"M","mediaCutID":"C","keyframes":[]}
                ]}"#,
        )
        .expect("metadata");
        let project = Project::open(&dir).expect("opens");
        let audio = build_soundtrack(&project, 11.0)
            .expect("mixes")
            .expect("has sound");
        let full = rms(&audio, 1.0, 1.5);
        assert!(full > 0.01, "music plays at full level: {full}");
        let ducked = rms(&audio, 3.0, 3.5);
        assert!(
            (ducked / full - DUCK_FACTOR_FOR_TEST).abs() < 0.02,
            "under the focused voice the music sits at the duck factor: {ducked} / {full}"
        );
        let back = rms(&audio, 5.0, 5.5);
        assert!(
            (back / full - 1.0).abs() < 0.02,
            "and comes back after it: {back} / {full}"
        );
        let tapered = rms(&audio, 7.0, 7.5);
        assert!(
            (tapered / full - 0.0625).abs() < 0.01,
            "a 0.25 gain keyframe lands at 0.25² through the taper: {tapered} / {full}"
        );
        let gap = rms(&audio, 8.2, 8.8);
        assert!(
            gap < 0.001,
            "nothing plays between the music and the cut: {gap}"
        );
        let cut = rms(&audio, 9.2, 9.8);
        assert!(
            (cut / full - 1.0).abs() < 0.02,
            "the cut plays its slice at 9s: {cut} / {full}"
        );
        let after = rms(&audio, 10.2, 10.8);
        assert!(after < 0.001, "and only its one second: {after}");
    }

    const DUCK_FACTOR_FOR_TEST: f32 = promo_timeline::DUCK_FACTOR;

    /// Builds a project with three sequential clips over one generated file.
    fn three_clip_project(dir: &std::path::Path) -> Option<Project> {
        std::fs::create_dir_all(dir.join("Resources")).ok()?;
        let clip = dir.join("Resources/clip.mp4");
        let ok = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=30:duration=2",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&clip)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return None;
        }
        let mut layers = String::new();
        let mut resources = String::new();
        for i in 0..3 {
            if i > 0 {
                layers.push(',');
                resources.push(',');
            }
            resources.push_str(&format!(
                r#"{{"id":"R{i}","kind":"video","filename":"clip.mp4",
                     "displayName":"c","addedAt":0,"duration":2,
                     "imageCuts":[],"disabledAudioTrackIndices":[]}}"#
            ));
            layers.push_str(&format!(
                r#"{{"id":"V{i}","name":"v","sortIndex":{i},"kind":"video",
                     "isEnabled":true,"startTime":{},"duration":2,"resourceID":"R{i}",
                     "keyframes":[{{"id":"K{i}","time":0,"zoom":1,"transitionDuration":0}}]}}"#,
                i * 2
            ));
        }
        let json = format!(
            r#"{{"id":"AAAAAAAA-0000-0000-0000-0000000000L1","name":"lifetime",
                 "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
                 "videoDuration":6,"subtitles":[],
                 "compositionSettings":{{"canvasWidth":160,"canvasHeight":120,
                   "backgroundColorHex":"000000"}},
                 "resources":[{resources}],"layers":[{layers}]}}"#
        );
        std::fs::write(dir.join("metadata.json"), json).ok()?;
        Project::open(dir).ok()
    }

    /// A layer aimed at an image cut draws the cut's own staged file — the
    /// Mac app's contract, which the portable path used to ignore (it
    /// honoured only the cut's frame, so a crop rendered as the whole
    /// picture). Red source, blue crop: the pointed layer must come out
    /// blue, and dropping the pointer via set_project brings red back.
    /// `imageOrientation` is a LAYER field the parser read and every
    /// headless render ignored: a photo turned right in the app rendered
    /// upright from the CLI. A red-over-blue picture turned right puts red
    /// on the right — sampled left and right of centre.
    #[test]
    fn a_layers_image_orientation_turns_its_picture() {
        let dir = std::env::temp_dir().join("promo-cli-orientation");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let mut img = image::RgbaImage::from_pixel(8, 16, image::Rgba([0, 0, 255, 255]));
        for y in 0..8 {
            for x in 0..8 {
                img.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        img.save(dir.join("Resources/tall.png")).unwrap();
        let json = |orientation: &str| {
            format!(
                r#"{{"id":"AAAAAAAA-0000-0000-0000-0000000000OR","name":"turn",
            "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
            "videoDuration":2,"subtitles":[],
            "compositionSettings":{{"canvasWidth":160,"canvasHeight":120,
              "backgroundColorHex":"00FF00"}},
            "resources":[{{"id":"R","kind":"image","filename":"tall.png",
              "displayName":"Tall","addedAt":0,"pixelWidth":8,"pixelHeight":16,"imageCuts":[]}}],
            "layers":[{{"id":"L","name":"Tall","sortIndex":0,"kind":"image",
              "isEnabled":true,"startTime":0.0,"duration":2.0,"resourceID":"R",
              "imageOrientation":"{orientation}",
              "keyframes":[{{"id":"K","time":0.0,"transitionDuration":0.0,
                "placement":{{"mode":"fill","anchor":"center"}}}}]}}]}}"#
            )
        };
        std::fs::write(dir.join("metadata.json"), json("rotateRight")).unwrap();
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let project = crate::project::Project::open(&dir).expect("project");
        // Staged first: the turned copy sits under the layer's key, 16 wide.
        let (_, cuts, _) = Renderer::stage(&project, &Registry::with_defaults()).expect("stage");
        let (base, _, w, h, _) = cuts.get("L").expect("the turned copy is staged by layer");
        assert_eq!((base.as_str(), *w, *h), ("R", 16, 8));
        let mut renderer = Renderer::new(&project, 160, 120).expect("renderer");
        let sample = |px: &[u8], x: usize| {
            let at = (60 * 160 + x) * 4;
            (px[at], px[at + 2]) // (b, r)
        };
        let frame = renderer.frame_bgra(1.0).expect("frame");
        let (lb, lr) = sample(&frame, 40);
        let (rb, rr) = sample(&frame, 120);
        assert!(
            lb > 200 && lr < 40,
            "turned right, blue is on the left: b={lb} r={lr}"
        );
        assert!(rr > 200 && rb < 40, "and red on the right: b={rb} r={rr}");

        std::fs::write(dir.join("metadata.json"), json("original")).unwrap();
        let upright = crate::project::Project::open(&dir).expect("project");
        renderer.set_project(&upright).expect("set_project");
        let frame = renderer.frame_bgra(1.0).expect("frame");
        let at = (20 * 160 + 80) * 4;
        let top = (frame[at], frame[at + 2]);
        let at = (100 * 160 + 80) * 4;
        let bottom = (frame[at], frame[at + 2]);
        assert!(top.1 > 200 && top.0 < 40, "upright, red is on top: {top:?}");
        assert!(
            bottom.0 > 200 && bottom.1 < 40,
            "and blue below: {bottom:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_image_cut_layer_draws_the_cut_file() {
        let dir = std::env::temp_dir().join("promo-cli-imagecut");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let paint = |name: &str, rgba: [u8; 4]| {
            let img = image::RgbaImage::from_pixel(8, 8, image::Rgba(rgba));
            img.save(dir.join("Resources").join(name)).unwrap();
        };
        paint("red.png", [255, 0, 0, 255]);
        paint("crop.png", [0, 0, 255, 255]);
        let json = r#"{"id":"AAAAAAAA-0000-0000-0000-0000000000IC","name":"cut",
            "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
            "videoDuration":2,"subtitles":[],
            "compositionSettings":{"canvasWidth":160,"canvasHeight":120,
              "backgroundColorHex":"00FF00"},
            "resources":[{"id":"R","kind":"image","filename":"red.png",
              "displayName":"Red","addedAt":0,
              "imageCuts":[{"id":"IC","rect":[[0.25,0.25],[0.5,0.5]],
                "filename":"crop.png","createdAt":0}]}],
            "layers":[{"id":"L","name":"Red","sortIndex":0,"kind":"image",
              "isEnabled":true,"startTime":0.0,"duration":2.0,"resourceID":"R",
              "imageCutID":"IC",
              "keyframes":[{"id":"K","time":0.0,"transitionDuration":0.0,
                "placement":{"mode":"fill","anchor":"center"}}]}]}"#;
        std::fs::write(dir.join("metadata.json"), json).unwrap();
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 160, 120).expect("renderer");
        let center = |px: &[u8]| {
            let at = (60 * 160 + 80) * 4;
            (px[at], px[at + 2]) // (b, r)
        };
        let (b, r) = center(&renderer.frame_bgra(1.0).expect("cut frame"));
        assert!(
            b > 200 && r < 40,
            "the cut layer should draw the blue crop file, got b={b} r={r}"
        );

        std::fs::write(
            dir.join("metadata.json"),
            json.replace(r#""imageCutID":"IC","#, ""),
        )
        .unwrap();
        let uncut = crate::project::Project::open(&dir).expect("project");
        renderer.set_project(&uncut).expect("set_project");
        let (b, r) = center(&renderer.frame_bgra(1.0).expect("uncut frame"));
        assert!(
            r > 200 && b < 40,
            "without the pointer the source shows again, got b={b} r={r}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A drawing layer renders on the PORTABLE path — the engine's own
    /// wgpu rasterizer, no Apple anywhere. This failed before the device
    /// carried TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES: the vector
    /// pipeline asked for 8x MSAA on the adapter's word alone, which
    /// Metal allowed and D3D12 refused at pipeline creation.
    #[test]
    fn a_drawing_layer_renders_portably() {
        let dir = std::env::temp_dir().join("promo-cli-drawing");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let json = r#"{"id":"AAAAAAAA-0000-0000-0000-0000000000DR","name":"ink",
            "createdAt":0,"state":"recorded","trimStart":0,"trimEnd":0,
            "videoDuration":2,"subtitles":[],
            "compositionSettings":{"canvasWidth":160,"canvasHeight":120,
              "backgroundColorHex":"000000"},
            "resources":[{"id":"D","kind":"drawing","filename":"",
              "displayName":"Ink","addedAt":0,
              "drawing":{"shapes":[{"id":"S","kind":"oval",
                "points":[[0,0],[400,300]],
                "strokeColorHex":"FF0000","strokeWidth":8,
                "fillColorHex":"FF0000",
                "arrowStart":false,"arrowEnd":false}]}}],
            "layers":[{"id":"L","name":"Ink","sortIndex":0,"kind":"drawing",
              "isEnabled":true,"startTime":0.0,"duration":2.0,"resourceID":"D",
              "keyframes":[{"id":"K","time":0.0,"transitionDuration":0.0,
                "placement":{"mode":"fit","anchor":"center"}}]}]}"#;
        std::fs::write(dir.join("metadata.json"), json).unwrap();
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 160, 120).expect("renderer");
        let pixels = renderer.frame_bgra(1.0).expect("drawing frame");
        let at = (60 * 160 + 80) * 4;
        assert!(
            pixels[at + 2] > 180 && pixels[at] < 60,
            "the filled oval's ink should reach the frame, got b={} r={}",
            pixels[at],
            pixels[at + 2]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// B3.1: `auto` reads a proxy only when one is built AND the output
    /// fits it; `off` never; `on` builds it. The staged path says which.
    #[test]
    fn proxy_policy_picks_the_proxy_only_when_small_and_told_to() {
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| !s.success())
            .unwrap_or(true)
        {
            eprintln!("ffmpeg unavailable; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-proxy-policy-{}", std::process::id()));
        let cache = dir.join("cache");
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::env::set_var("PROMO_PROXY_DIR", &cache);
        let clip = dir.join("Resources/clip.mp4");
        assert!(std::process::Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-nostdin",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=1280x720:rate=30:duration=1",
                "-pix_fmt",
                "yuv420p"
            ])
            .arg(&clip)
            .status()
            .unwrap()
            .success());
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"Proxy","createdAt":0,"state":"recorded","trimStart":0,"trimEnd":1,
            "videoDuration":1,"subtitles":[],"compositionSettings":{"canvasWidth":1280,"canvasHeight":720},
            "resources":[{"id":"V","kind":"video","filename":"clip.mp4","displayName":"clip","addedAt":0,
              "duration":1,"imageCuts":[],"disabledAudioTrackIndices":[]}],
            "layers":[{"id":"L","name":"clip","sortIndex":0,"kind":"video","isEnabled":true,
              "startTime":0,"duration":1,"resourceID":"V","keyframes":[]}]}"#,
        )
        .unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let registry = Registry::with_defaults();
        let staged = |policy: ProxyPolicy, long_edge: u32| -> (bool, PathBuf) {
            let (_, _, videos) =
                Renderer::stage_with(&project, &registry, policy, long_edge).expect("stage");
            let v = videos
                .get(&video_key("L", "V"))
                .expect("staged by layer and clip");
            (v.proxied, v.path.clone())
        };
        // Nothing built yet: auto reads the source.
        assert!(!staged(ProxyPolicy::Auto, 640).0);
        // On builds it, and uses it for a small output.
        let (used, path) = staged(ProxyPolicy::On, 640);
        assert!(used && path.starts_with(&cache), "{}", path.display());
        // Now auto finds it — for a small output only.
        assert!(staged(ProxyPolicy::Auto, 640).0);
        assert!(
            !staged(ProxyPolicy::Auto, 1280).0,
            "a full-size render reads the source"
        );
        // Off never.
        assert!(!staged(ProxyPolicy::Off, 640).0);
        std::env::remove_var("PROMO_PROXY_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// B3.4: a chroma key cuts the plate and keeps the subject — the plate's
    /// pixels show the background, the subject's stay their colour, the
    /// unkeyed twin shows the plate.
    #[test]
    fn a_chroma_key_cuts_the_plate_and_keeps_the_subject() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-key-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        // A green plate with a red square in the middle.
        let (w, h) = (64u32, 48u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let red = (20..44).contains(&x) && (12..36).contains(&y);
                rgba[i..i + 4].copy_from_slice(if red {
                    &[220, 30, 30, 255]
                } else {
                    &[0, 255, 0, 255]
                });
            }
        }
        write_png(&dir.join("Resources/plate.png"), &rgba, w, h).unwrap();
        let doc = |keyed: bool| {
            format!(
                r#"{{"id":"P","name":"Key","createdAt":0,"state":"recorded","minReaderVersion":22,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":64,"canvasHeight":48,"backgroundColorHex":"1020C0"}},
                "resources":[{{"id":"I","kind":"image","filename":"plate.png","displayName":"plate","addedAt":0,
                  "pixelWidth":64,"pixelHeight":48,"imageCuts":[],"disabledAudioTrackIndices":[]}}],
                "layers":[{{"id":"L","name":"plate","sortIndex":0,"kind":"image","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"I"{key},"keyframes":[]}}]}}"#,
                key = if keyed {
                    r#","chromaKey":{"colorHex":"00FF00","tolerance":0.25,"softness":0.05}"#
                } else {
                    ""
                }
            )
        };
        let render = |json: &str| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 64, 48).expect("renderer");
            renderer.frame_bgra(1.0).expect("frame")
        };
        let px = |frame: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = (y * 64 + x) * 4;
            [frame[i + 2], frame[i + 1], frame[i]] // r, g, b
        };
        let keyed = render(&doc(true));
        let plain = render(&doc(false));
        let corner_keyed = px(&keyed, 4, 4);
        let corner_plain = px(&plain, 4, 4);
        assert!(
            corner_plain[1] > 200 && corner_plain[0] < 40,
            "unkeyed shows the plate: {corner_plain:?}"
        );
        assert!(
            corner_keyed[2] > 150 && corner_keyed[1] < 60,
            "keyed shows the background through the plate: {corner_keyed:?}"
        );
        let centre = px(&keyed, 32, 24);
        assert!(
            centre[0] > 180 && centre[1] < 70,
            "the red subject survives the key: {centre:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Image effects (rung 24) through a real project: a blur softens the
    /// plate's hard edge, a keyframed blur ramps from sharp, a vignette
    /// darkens the plate's corner, a glow spills light past the bright
    /// half, grain speckles a flat field — and the twin without effects
    /// is untouched.
    #[test]
    fn image_effects_render_through_the_project() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-fx-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        // White on the left half, black on the right.
        let (w, h) = (64u32, 48u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let v = if x < 32 { 255 } else { 0 };
                rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        write_png(&dir.join("Resources/plate.png"), &rgba, w, h).unwrap();
        let doc = |effects: &str, keyframes: &str| {
            format!(
                r#"{{"id":"P","name":"Fx","createdAt":0,"state":"recorded","minReaderVersion":24,
                "trimStart":0,"trimEnd":3,"videoDuration":3,"subtitles":[],
                "compositionSettings":{{"canvasWidth":64,"canvasHeight":48,"backgroundColorHex":"000000"}},
                "resources":[{{"id":"I","kind":"image","filename":"plate.png","displayName":"plate","addedAt":0,
                  "pixelWidth":64,"pixelHeight":48,"imageCuts":[],"disabledAudioTrackIndices":[]}}],
                "layers":[{{"id":"L","name":"plate","sortIndex":0,"kind":"image","isEnabled":true,
                  "startTime":0,"duration":3,"resourceID":"I"{effects},"keyframes":[{keyframes}]}}]}}"#
            )
        };
        let render = |json: &str, at: f64| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 64, 48).expect("renderer");
            renderer.frame_bgra(at).expect("frame")
        };
        let lum = |frame: &[u8], x: usize, y: usize| -> u8 { frame[(y * 64 + x) * 4 + 1] };

        let plain = render(&doc("", ""), 1.0);
        assert!(
            lum(&plain, 30, 24) > 240 && lum(&plain, 33, 24) < 10,
            "the twin is a hard edge"
        );

        let blurred = render(&doc(r#","effects":{"blur":8}"#, ""), 1.0);
        assert!(
            lum(&blurred, 33, 24) > 25,
            "blur spills white past the edge: {}",
            lum(&blurred, 33, 24)
        );
        assert!(
            lum(&blurred, 30, 24) < 230,
            "and black into the white: {}",
            lum(&blurred, 30, 24)
        );
        assert!(lum(&blurred, 3, 24) > 240, "the far field is untouched");

        let ramp = render(
            &doc(
                "",
                r#"{"id":"K1","time":0,"blur":0,"transitionDuration":0},{"id":"K2","time":2,"blur":12,"transitionDuration":2}"#,
            ),
            0.0,
        );
        assert!(lum(&ramp, 33, 24) < 10, "keyframed blur starts sharp");
        let ramp_end = render(
            &doc(
                "",
                r#"{"id":"K1","time":0,"blur":0,"transitionDuration":0},{"id":"K2","time":2,"blur":12,"transitionDuration":2}"#,
            ),
            2.0,
        );
        assert!(
            lum(&ramp_end, 33, 24) > 25,
            "and arrives blurred: {}",
            lum(&ramp_end, 33, 24)
        );

        let vignetted = render(&doc(r#","effects":{"vignette":1.0}"#, ""), 1.0);
        assert!(
            lum(&vignetted, 2, 2) < 80,
            "the corner darkens: {}",
            lum(&vignetted, 2, 2)
        );
        assert!(
            lum(&vignetted, 20, 24) > 150,
            "nearer the centre it does not: {}",
            lum(&vignetted, 20, 24)
        );

        let glowing = render(
            &doc(
                r#","effects":{"glow":1.0,"glowRadius":10,"glowThreshold":0.5}"#,
                "",
            ),
            1.0,
        );
        assert!(
            lum(&glowing, 36, 24) > 20,
            "the glow spills past the bright half: {}",
            lum(&glowing, 36, 24)
        );

        let grainy = render(&doc(r#","effects":{"grain":1.0}"#, ""), 1.0);
        let samples: Vec<u8> = (0..16).map(|i| lum(&grainy, 2 + i, 10 + i)).collect();
        assert!(
            samples.iter().any(|&v| v < 250),
            "grain speckles the white: {samples:?}"
        );
        assert!(
            samples.iter().all(|&v| v >= 200),
            "within bounds: {samples:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stage (rung 30): two cubes, red at depth +1 and blue at -1, seen
    /// straight on through the first member's camera — the near one is
    /// what the middle shows, and swapping the depths swaps it; a green
    /// picture member at +2.5 (clear of the near cube's front face at
    /// its depth plus half its side) stands in front of both.
    #[test]
    fn a_stage_orders_its_members_by_depth() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-stage-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("red.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.9, 0.1, 0.1, 1.0]),
        )
        .unwrap();
        std::fs::write(
            dir.join("Resources").join("blue.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.1, 0.1, 0.9, 1.0]),
        )
        .unwrap();
        let green = image::RgbaImage::from_pixel(64, 64, image::Rgba([20, 220, 60, 255]));
        green.save(dir.join("Resources").join("green.png")).unwrap();
        let doc = |red_depth: f64, blue_depth: f64, picture: &str| {
            format!(
                r#"{{"id":"P","name":"Stage","createdAt":0,"state":"recorded","minReaderVersion":30,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[
                  {{"id":"R","kind":"model","filename":"red.glb","displayName":"Red","addedAt":0}},
                  {{"id":"B","kind":"model","filename":"blue.glb","displayName":"Blue","addedAt":0}},
                  {{"id":"G","kind":"image","filename":"green.png","displayName":"Green","addedAt":0,"pixelWidth":64,"pixelHeight":64}}],
                "layers":[
                  {{"id":"L1","name":"red","sortIndex":0,"kind":"model","isEnabled":true,"stage":"s",
                    "startTime":0,"duration":2,"resourceID":"R",
                    "keyframes":[{{"id":"K1","time":0,"camera":{{"yaw":0,"pitch":0,"distance":3.5}},"depth":{red_depth},"transitionDuration":0}}]}},
                  {{"id":"L2","name":"blue","sortIndex":1,"kind":"model","isEnabled":true,"stage":"s",
                    "startTime":0,"duration":2,"resourceID":"B",
                    "keyframes":[{{"id":"K2","time":0,"depth":{blue_depth},"transitionDuration":0}}]}}{picture}]}}"#
            )
        };
        let centre = |json: &str| -> (u8, u8, u8) {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(0.5).expect("frame");
            let i = (160 * 320 + 160) * 4;
            (frame[i + 2], frame[i + 1], frame[i])
        };
        let (r, g, b) = centre(&doc(1.0, -1.0, ""));
        assert!(r > 100 && r > b + 60, "red in front: {r},{g},{b}");
        let (r, g, b) = centre(&doc(-1.0, 1.0, ""));
        assert!(
            b > 100 && b > r + 60,
            "blue in front after the swap: {r},{g},{b}"
        );
        let picture = r#",{"id":"L3","name":"green","sortIndex":2,"kind":"image","isEnabled":true,"stage":"s",
            "startTime":0,"duration":2,"resourceID":"G",
            "keyframes":[{"id":"K3","time":0,"zoom":0.6,"depth":2.5,"transitionDuration":0}]}"#;
        let (r, g, b) = centre(&doc(1.0, -1.0, picture));
        assert!(
            g > 120 && g > r + 60 && g > b + 60,
            "the picture stands in front of both: {r},{g},{b}"
        );
        // A caption member in front of everything: white glyph pixels reach
        // the middle band, and the red cube shows between its glyphs. Its
        // margins are explicit: the defaults (120 px a side) leave 80 px of
        // a 320 px canvas, so the word wrapped a glyph or two per line on
        // EVERY platform — the column happened to land in the band on the
        // Mac and beside it with DejaVu Sans on Linux.
        let caption = r#",{"id":"L4","name":"words","sortIndex":3,"kind":"caption","isEnabled":true,"stage":"s",
            "startTime":0,"duration":2,"captionText":"III",
            "captionStyle":{"alignment":"center","subtitleFontSize":100,"subtitleColorHex":"FFFFFF","subtitleBackgroundOpacity":0,"leftMargin":10,"rightMargin":10},
            "keyframes":[{"id":"K4","time":0,"depth":3.0,"transitionDuration":0}]}"#;
        std::fs::write(dir.join("metadata.json"), doc(1.0, -1.0, caption)).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let frame = renderer.frame_bgra(0.5).expect("frame");
        // Read by INTENT, not by a fixed band — the band depended on font
        // metrics (a caption's box, and so the stage's frame, differs
        // between Helvetica Neue and DejaVu Sans): the cube is still drawn,
        // and white glyph pixels stand inside the cube's own box — in front
        // of it, with the cube showing between the glyphs.
        let pixels = |keep: &dyn Fn(u8, u8, u8) -> bool| -> Vec<(usize, usize)> {
            (0..320)
                .flat_map(|y| (0..320).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let i = (y * 320 + x) * 4;
                    keep(frame[i + 2], frame[i + 1], frame[i])
                })
                .collect()
        };
        let bbox = |ps: &[(usize, usize)]| {
            ps.iter()
                .fold((320, 320, 0, 0), |(x0, y0, x1, y1), &(x, y)| {
                    (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
                })
        };
        let white = pixels(&|r, g, b| r > 200 && g > 200 && b > 200);
        let red = pixels(&|r, g, b| r > 120 && g < 80 && b < 80);
        let cube = bbox(&red);
        assert!(
            red.len() > 200,
            "the cube is still drawn: {} red px, bbox {cube:?}; white {} px, bbox {:?}",
            red.len(),
            white.len(),
            bbox(&white)
        );
        let on_cube = white
            .iter()
            .filter(|&&(x, y)| x >= cube.0 && x <= cube.2 && y >= cube.1 && y <= cube.3)
            .count();
        assert!(
            on_cube > 30,
            "the caption stands in front of the cube: {on_cube} white px inside its box {cube:?}; \
             white {} px, bbox {:?}",
            white.len(),
            bbox(&white)
        );
        // A drawing member — a filled green oval — in front the same way.
        let drawing = r#"{"id":"D","kind":"drawing","filename":"","displayName":"Oval","addedAt":0,
            "pixelWidth":320,"pixelHeight":320,
            "drawing":{"shapes":[{"id":"S","kind":"oval","points":[[60,60],[260,260]],
              "strokeColorHex":"10E040","strokeWidth":4,"fillColorHex":"10E040","fillOpacity":1,
              "arrowStart":false,"arrowEnd":false}]}},"#;
        let json = doc(1.0, -1.0, r#",{"id":"L5","name":"oval","sortIndex":4,"kind":"drawing","isEnabled":true,"stage":"s",
            "startTime":0,"duration":2,"resourceID":"D",
            "keyframes":[{"id":"K5","time":0,"depth":3.0,"transitionDuration":0}]}"#)
            .replacen(r#""resources":["#, &format!(r#""resources":[{drawing}"#), 1);
        std::fs::write(dir.join("metadata.json"), json).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let frame = renderer.frame_bgra(0.5).expect("frame");
        let i = (160 * 320 + 160) * 4;
        let (r, g, b) = (frame[i + 2], frame[i + 1], frame[i]);
        assert!(
            g > 120 && g > r + 60 && g > b + 60,
            "the drawing stands in front: {r},{g},{b}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Across the stage (rung 31): the red cube offset right and the other
    /// left at the same depth, the scene placed 300 wide — the right of the
    /// frame is red, the left the other cube's bound green, the middle
    /// the ground.
    #[test]
    fn a_stage_places_members_side_by_side() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-across-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("red.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.9, 0.1, 0.1, 1.0]),
        )
        .unwrap();
        std::fs::write(
            dir.join("Resources").join("blue.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.1, 0.1, 0.9, 1.0]),
        )
        .unwrap();
        let doc = r#"{"id":"P","name":"Across","createdAt":0,"state":"recorded","minReaderVersion":31,
            "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
            "compositionSettings":{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"},
            "resources":[
              {"id":"R","kind":"model","filename":"red.glb","displayName":"Red","addedAt":0},
              {"id":"B","kind":"model","filename":"blue.glb","displayName":"Blue","addedAt":0}],
            "layers":[
              {"id":"L1","name":"red","sortIndex":0,"kind":"model","isEnabled":true,"stage":"s",
                "startTime":0,"duration":2,"resourceID":"R",
                "keyframes":[{"id":"K1","time":0,"camera":{"yaw":0,"pitch":0,"distance":3.0},"stageOffset":[1.6,0],
                  "placement":{"width":300,"anchor":"center"},"transitionDuration":0}]},
              {"id":"L2","name":"green","sortIndex":1,"kind":"model","isEnabled":true,"stage":"s",
                "startTime":0,"duration":2,"resourceID":"B",
                "keyframes":[{"id":"K2","time":0,"stageOffset":[-1.6,0],"transitionDuration":0}]}]}"#
            .replace(
                r#""filename":"blue.glb","displayName":"Blue","addedAt":0}"#,
                r#""filename":"blue.glb","displayName":"Blue","addedAt":0,"materials":{"Body":"10E040"}}"#,
            );
        std::fs::write(dir.join("metadata.json"), &doc).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let frame = renderer.frame_bgra(0.5).expect("frame");
        let strip = |x0: usize, x1: usize| -> (u64, u64, u64) {
            let (mut r, mut b, mut n) = (0u64, 0u64, 0u64);
            for y in 120..200 {
                for x in x0..x1 {
                    let i = (y * 320 + x) * 4;
                    r += frame[i + 2] as u64;
                    b += frame[i] as u64;
                    n += 1;
                }
            }
            (r / n, b / n, n)
        };
        let (r, b, _) = strip(220, 300);
        assert!(r > 60 && r > b * 2, "the right is red: r {r} b {b}");
        let (r, b, _) = strip(20, 100);
        // The file's own blue would read well above 100 here; the green
        // binding keeps blue near its own 0x40, plus the sky a glossy
        // dielectric reflects.
        assert!(
            b < 96 && r < 60,
            "the left cube took its binding, not its file colour: r {r} b {b}"
        );
        let g = {
            let mut g = 0u64;
            let mut n = 0u64;
            for y in 120..200 {
                for x in 20..100 {
                    g += frame[(y * 320 + x) * 4 + 1] as u64;
                    n += 1;
                }
            }
            g / n
        };
        assert!(g > 60, "the left is the bound green: g {g}");
        // The left member keyed with its own camera yaw turns in place: two
        // faces, two shades on its side of the frame; the right stays one.
        let turned = doc.replace(
            r#""keyframes":[{"id":"K2","time":0,"stageOffset":[-1.6,0],"transitionDuration":0}]"#,
            r#""keyframes":[{"id":"K2","time":0,"stageOffset":[-1.6,0],"camera":{"yaw":40},"transitionDuration":0}]"#,
        );
        assert_ne!(turned, doc, "the member keyframe was rewritten");
        std::fs::write(dir.join("metadata.json"), &turned).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let frame = renderer.frame_bgra(0.5).expect("frame");
        let spread = |x0: usize, x1: usize| -> u32 {
            let mut lum: Vec<u32> = (120..200)
                .flat_map(|y| (x0..x1).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let i = (y * 320 + x) * 4;
                    (frame[i + 2] as u32 * 299 + frame[i + 1] as u32 * 587 + frame[i] as u32 * 114)
                        / 1000
                })
                .filter(|&l| l > 30)
                .collect();
            lum.sort_unstable();
            if lum.len() < 20 {
                return 0;
            }
            lum[lum.len() * 9 / 10] - lum[lum.len() / 10]
        };
        assert!(
            spread(0, 130) > 25,
            "the turned member shows two shades: {}",
            spread(0, 130)
        );
        assert!(
            spread(190, 320) < 25,
            "the untouched member stays one: {}",
            spread(190, 320)
        );
        let (r, b, _) = strip(150, 170);
        assert!(r < 30 && b < 30, "the middle is the ground: r {r} b {b}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Placement measures the model, not its sphere: a cube placed 200
    /// tall on a 320 canvas, seen face-on, spans about 200 rows of lit
    /// pixels.
    #[test]
    fn a_model_placement_height_is_the_models_height() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-modelbox-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("cube.glb"),
            promo_engine::model::sample_cube_glb(),
        )
        .unwrap();
        let doc = r#"{"id":"P","name":"Box","createdAt":0,"state":"recorded","minReaderVersion":29,
            "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
            "compositionSettings":{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"},
            "resources":[{"id":"M","kind":"model","filename":"cube.glb","displayName":"Cube","addedAt":0}],
            "layers":[{"id":"L","name":"cube","sortIndex":0,"kind":"model","isEnabled":true,
              "startTime":0,"duration":2,"resourceID":"M",
              "keyframes":[{"id":"K0","time":0,"camera":{"yaw":0,"pitch":0,"distance":6},
                "placement":{"height":200,"anchor":"center"},"transitionDuration":0}]}]}"#;
        std::fs::write(dir.join("metadata.json"), doc).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let frame = renderer.frame_bgra(0.5).expect("frame");
        let lit_rows = (0..320)
            .filter(|&y| (0..320).any(|x| frame[(y * 320 + x) * 4 + 2] > 40))
            .count();
        assert!(
            (180..=222).contains(&lit_rows),
            "the cube stands about 200 tall as placed: {lit_rows} rows"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A video on a slot: the slab's Screen bound to the practice clip
    /// shows a picture that differs from the slot's own dark material and
    /// changes between two moments — the recording plays on the screen.
    #[test]
    fn a_video_bound_to_a_slot_plays_on_it() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        if Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg unavailable; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-slotvideo-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("slab.glb"),
            promo_engine::model::sample_slab_glb(),
        )
        .unwrap();
        // Two seconds of red then two of blue, so two moments differ for
        // certain wherever the screen is sampled.
        let clip = dir.join("Resources").join("talk.mp4");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("color=c=red:size=320x200:rate=10:duration=2")
            .args(["-f", "lavfi", "-i"])
            .arg("color=c=blue:size=320x200:rate=10:duration=2")
            .args([
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&clip)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !made {
            eprintln!("ffmpeg could not write the test clip; skipping");
            return;
        }
        let doc = |materials: &str| {
            format!(
                r#"{{"id":"P","name":"SlotVideo","createdAt":0,"state":"recorded","minReaderVersion":29,
                "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[
                  {{"id":"V","kind":"video","filename":"talk.mp4","displayName":"Talk","addedAt":0,"duration":4,
                    "imageCuts":[],"disabledAudioTrackIndices":[]}},
                  {{"id":"M","kind":"model","filename":"slab.glb","displayName":"Slab","addedAt":0{materials}}}],
                "layers":[{{"id":"L","name":"slab","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":4,"resourceID":"M",
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":0,"distance":3.0}},"transitionDuration":0}}]}}]}}"#
            )
        };
        let screen = |json: &str, time: f64| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(time).expect("frame");
            // The middle 40×40 of the frame: inside the screen, seen straight on.
            (140..180)
                .flat_map(|y| (140..180).map(move |x| (x, y)))
                .flat_map(|(x, y)| frame[(y * 320 + x) * 4..(y * 320 + x) * 4 + 3].to_vec())
                .collect()
        };
        let dark = screen(&doc(""), 0.5);
        let bound = doc(r#","materials":{"Screen":{"resourceID":"V"}}"#);
        let early = screen(&bound, 0.5);
        let late = screen(&bound, 2.5);
        let differ = |a: &[u8], b: &[u8]| -> usize {
            a.iter()
                .zip(b)
                .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 24)
                .count()
        };
        assert!(
            differ(&early, &dark) > early.len() / 4,
            "the recording shows on the screen"
        );
        assert!(
            differ(&early, &late) > early.len() / 20,
            "and it moves between moments"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A clip: the turning cube's `Turn` scrubbed to 0.5 s shows two
    /// faces where clip time 0 shows one; with no time keyed the clip runs
    /// on layer time, so the layer at 0.5 s shows the same two faces.
    #[test]
    fn a_clip_keyframe_poses_the_model() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-clip-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("cube.glb"),
            promo_engine::model::sample_turning_cube_glb(),
        )
        .unwrap();
        let doc = |clip: &str| {
            format!(
                r#"{{"id":"P","name":"Clip","createdAt":0,"state":"recorded","minReaderVersion":29,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[{{"id":"M","kind":"model","filename":"cube.glb","displayName":"Cube","addedAt":0}}],
                "layers":[{{"id":"L","name":"cube","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"M",
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":0}}{clip},"transitionDuration":0}}]}}]}}"#
            )
        };
        let spread = |json: &str, time: f64| -> u32 {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(time).expect("frame");
            let mut lum: Vec<u32> = frame
                .chunks_exact(4)
                .filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 40)
                .map(|p| (p[2] as u32 * 299 + p[1] as u32 * 587 + p[0] as u32 * 114) / 1000)
                .collect();
            lum.sort_unstable();
            let n = lum.len();
            assert!(n > 320 * 320 / 12, "the cube is there: {n}");
            lum[n * 9 / 10] - lum[n / 10]
        };
        let rest = spread(&doc(r#","clip":{"name":"Turn","time":0}"#), 0.5);
        assert!(rest < 30, "at clip time 0 the cube is face-on: {rest}");
        let turned = spread(&doc(r#","clip":{"name":"Turn","time":0.5}"#), 0.5);
        assert!(turned > 30, "at clip time 0.5 it shows two faces: {turned}");
        let running = spread(&doc(r#","clip":{"name":"Turn"}"#), 0.5);
        assert!(
            running > 30,
            "untimed, the clip runs on layer time: {running}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A resource on a slot: the generated slab's Screen bound to a green
    /// PNG shows green where the screen is, seen straight on; the same
    /// project with the binding dropped shows the slab's own dark screen.
    #[test]
    fn a_model_slot_bound_to_an_image_shows_the_picture() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-slot-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("phone.glb"),
            promo_engine::model::sample_slab_glb(),
        )
        .unwrap();
        let green = image::RgbaImage::from_pixel(64, 64, image::Rgba([20, 220, 60, 255]));
        green.save(dir.join("Resources").join("shot.png")).unwrap();
        let doc = |materials: &str| {
            format!(
                r#"{{"id":"P","name":"Slot","createdAt":0,"state":"recorded","minReaderVersion":29,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[
                  {{"id":"S","kind":"image","filename":"shot.png","displayName":"Shot","addedAt":0,"pixelWidth":64,"pixelHeight":64}},
                  {{"id":"M","kind":"model","filename":"phone.glb","displayName":"Phone","addedAt":0{materials}}}],
                "layers":[{{"id":"L","name":"phone","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"M",
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":0,"distance":3.0}},"transitionDuration":0}}]}}]}}"#
            )
        };
        let centre = |json: &str| -> (u8, u8, u8) {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(0.5).expect("frame");
            let i = (160 * 320 + 160) * 4;
            (frame[i + 2], frame[i + 1], frame[i])
        };
        let (r, g, b) = centre(&doc(r#","materials":{"Screen":{"resourceID":"S"}}"#));
        assert!(
            g > 120 && g > r + 60 && g > b + 60,
            "the screen shows the green shot: {r},{g},{b}"
        );
        let (r, g, b) = centre(&doc(""));
        assert!(
            g < 80 && (g as i32 - r as i32).abs() < 30,
            "unbound, the screen is its own dark material: {r},{g},{b}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A composition on a video layer, for the transport tests: a room in
    /// one colour and a caption that ARRIVES at the film's own second one —
    /// so a still says where the film's clock is.
    fn transport_project(dir: &std::path::Path, keyframes: &str) -> String {
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let film = |id: &str, hex: &str, word: &str| {
            format!(
                r#"{{"id":"{id}","kind":"composition","filename":"","displayName":"{word}","addedAt":0,"duration":20,
                     "pixelWidth":800,"pixelHeight":500,"imageCuts":[],"disabledAudioTrackIndices":[],
                     "composition":{{"canvasWidth":800,"canvasHeight":500,"backgroundColorHex":"{hex}","layers":[
                       {{"id":"{id}-bg","name":"room","sortIndex":0,"kind":"background","isEnabled":true,"startTime":0,"duration":20,
                        "keyframes":[{{"id":"{id}-k","time":0,"transitionDuration":0,"colorHex":"{hex}"}}]}},
                       {{"id":"{id}-cap","name":"word","sortIndex":1,"kind":"caption","isEnabled":true,"startTime":1.0,"duration":19,
                        "captionText":"{word}","captionStyle":{{"alignment":"center","fontSize":180,"isBold":true,"textColorHex":"FFFFFF",
                        "placement":{{"anchor":"center"}}}},
                        "keyframes":[{{"id":"{id}-o","time":0,"transitionDuration":0,"opacity":1}}]}}]}}}}"#
            )
        };
        let json = format!(
            r#"{{"id":"P","name":"Transport","createdAt":0,"state":"recorded","minReaderVersion":47,
            "trimStart":0,"trimEnd":10,"videoDuration":10,"subtitles":[],
            "compositionSettings":{{"canvasWidth":1280,"canvasHeight":800,"backgroundColorHex":"101010"}},
            "resources":[{a},{b}],
            "layers":[{{"id":"L","name":"deck","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":10,"resourceID":"A",
              "keyframes":[{{"id":"K0","time":0,"transitionDuration":0,"placement":{{"height":500,"anchor":"center"}}}}{keyframes}]}}]}}"#,
            a = film("A", "C03030", "A"),
            b = film("B", "3050C0", "B"),
        );
        std::fs::write(dir.join("metadata.json"), &json).unwrap();
        json
    }

    /// (red at the card's left and right sample, blue there, white anywhere)
    fn read_transport(frame: &[u8], w: usize) -> ((bool, bool), (bool, bool), usize) {
        let at = |x: usize, y: usize| {
            let i = (y * w + x) * 4;
            (frame[i + 2], frame[i + 1], frame[i])
        };
        let red = |p: (u8, u8, u8)| p.0 > 150 && p.2 < 90;
        let blue = |p: (u8, u8, u8)| p.2 > 150 && p.0 < 90;
        let (l, r) = (at(300, 400), at(980, 400));
        let white = frame
            .chunks_exact(4)
            .filter(|p| p[0] > 230 && p[1] > 230 && p[2] > 230)
            .count();
        ((red(l), red(r)), (blue(l), blue(r)), white)
    }

    /// The consumer's transport (rung 47): a pause holds a composition's
    /// clock — its caption, due at its own second one, never arrives while
    /// the layer is paused — play resumes it from where it stood, and a
    /// seek to 0 starts it over.
    #[test]
    fn a_layer_pauses_and_seeks_the_film_it_plays() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-transport-{}", std::process::id()));
        transport_project(
            &dir,
            r#",{"id":"K1","time":0.5,"transitionDuration":0,"playback":"pause"},
               {"id":"K2","time":3.0,"transitionDuration":0,"playback":"play"},
               {"id":"K3","time":5.0,"transitionDuration":0,"sourceTime":0}"#,
        );
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 1280, 800).expect("renderer");
        let white_at = |renderer: &mut Renderer, t: f64| {
            read_transport(&renderer.frame_bgra(t).expect("frame"), 1280).2
        };
        assert_eq!(
            white_at(&mut renderer, 0.25),
            0,
            "before its second one the film has no caption"
        );
        assert_eq!(
            white_at(&mut renderer, 2.0),
            0,
            "paused at 0.5 s of its own, the caption never arrives"
        );
        assert!(
            white_at(&mut renderer, 3.8) > 200,
            "played again at 3 s, the film is at 1.3 s of its own: the caption is there"
        );
        assert_eq!(
            white_at(&mut renderer, 5.2),
            0,
            "sought to 0 at 5 s, the film starts over: no caption at 0.2 s"
        );
        assert!(
            white_at(&mut renderer, 6.5) > 200,
            "and it arrives again at 1.5 s of its own"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The takeover (rung 47): a video layer swaps to a composition, and
    /// the swap's wipe draws both — the outgoing film whole, the arriving
    /// one wiping in from the left. `sourceTime: 0` on the swap starts the
    /// arriving film fresh; without it the film is wherever the layer's
    /// clock already is.
    #[test]
    fn a_video_layer_swaps_to_a_composition_through_a_wipe() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-takeover-{}", std::process::id()));
        // Fresh at the takeover.
        transport_project(
            &dir,
            r#",{"id":"K1","time":3.0,"transitionDuration":0,"resourceID":"B","sourceTime":0,
                "transition":{"kind":"wipe","from":"left","duration":0.6}}"#,
        );
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 1280, 800).expect("renderer");
        let (red, blue, _) = read_transport(&renderer.frame_bgra(2.9).expect("frame"), 1280);
        assert_eq!(
            (red, blue),
            ((true, true), (false, false)),
            "before the swap the deck shows A, red"
        );
        let (red, blue, _) = read_transport(&renderer.frame_bgra(3.3).expect("frame"), 1280);
        assert!(blue.0, "halfway through the wipe B has arrived on the left");
        assert!(red.1, "and A still shows on the right");
        let (red, blue, white) = read_transport(&renderer.frame_bgra(3.8).expect("frame"), 1280);
        assert_eq!(
            (red, blue),
            ((false, false), (true, true)),
            "after the wipe the deck shows B, blue"
        );
        assert_eq!(
            white, 0,
            "started fresh at 3 s, B is at 0.8 s of its own: its caption is not due"
        );
        let (_, _, white) = read_transport(&renderer.frame_bgra(4.5).expect("frame"), 1280);
        assert!(white > 200, "at 1.5 s of its own, B's caption is there");
        // Wherever the clock already is: no sourceTime.
        transport_project(
            &dir,
            r#",{"id":"K1","time":3.0,"transitionDuration":0,"resourceID":"B",
                "transition":{"kind":"wipe","from":"left","duration":0.6}}"#,
        );
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 1280, 800).expect("renderer");
        let (_, blue, white) = read_transport(&renderer.frame_bgra(3.8).expect("frame"), 1280);
        assert_eq!(blue, (true, true), "B has arrived");
        assert!(
            white > 200,
            "B has run since the layer's start, so at 3.8 s its caption is long there"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// White text pixels in the rows `y0..y1` (x 20..400) of a BGRA frame.
    fn white_rows(frame: &[u8], w: usize, y0: usize, y1: usize) -> usize {
        (y0..y1)
            .flat_map(|y| (20..400).map(move |x| (y * w + x) * 4))
            .filter(|&i| frame[i] > 200 && frame[i + 1] > 200 && frame[i + 2] > 200)
            .count()
    }

    /// Issue #11: after a takeover the ARRIVING composition's clock is its
    /// own — its length, its loop. A starts the layer (3.5 s long), B (12 s,
    /// four captions stacked at y 40/100/160/220) takes over at 3 s, fresh.
    /// B used to be mapped through A's length: frozen at B-local 3.5, or with
    /// `beyondEnd: "loop"` wrapped at 3.5.
    #[test]
    fn a_takeover_runs_on_the_arriving_compositions_clock() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-swap-clock-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let cap = |id: &str, start: f64, dur: f64, text: &str, y: u32| {
            format!(
                r#"{{"id":"{id}","name":"{id}","sortIndex":0,"kind":"caption","isEnabled":true,"startTime":{start},"duration":{dur},
                    "captionText":"{text}","captionStyle":{{"fontSize":40,"placement":{{"anchor":"topLeft","offset":[40,{y}]}},"backgroundOpacity":0}},"keyframes":[]}}"#
            )
        };
        let comp = |id: &str, dur: f64, layers: Vec<String>| {
            format!(
                r#"{{"id":"{id}","kind":"composition","filename":"","displayName":"{id}","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],
                    "pixelWidth":640,"pixelHeight":360,"duration":{dur},"composition":{{"canvasWidth":640,"canvasHeight":360,"layers":[{}]}}}}"#,
                layers.join(",")
            )
        };
        let write = |beyond: &str| {
            let json = format!(
                r#"{{"id":"R1","name":"R1","createdAt":0,"state":"recorded","minReaderVersion":50,"trimStart":0,"trimEnd":12,"videoDuration":12,"subtitles":[],
                "compositionSettings":{{"canvasWidth":640,"canvasHeight":360,"backgroundColorHex":"222222","fps":30}},
                "resources":[{a},{b}],
                "layers":[{{"id":"show","name":"show","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":12,"resourceID":"A",{beyond}
                  "keyframes":[{{"id":"k0","time":0,"placement":{{"height":360,"anchor":"topLeft","offset":[0,0]}}}},
                               {{"id":"k1","time":3,"resourceID":"B","sourceTime":0}}]}}]}}"#,
                a = comp("A", 3.5, vec![cap("a0", 0.0, 3.5, "A", 40)]),
                b = comp(
                    "B",
                    12.0,
                    vec![
                        cap("b0", 0.0, 2.0, "B 0-2", 40),
                        cap("b1", 2.0, 2.0, "B 2-4", 100),
                        cap("b2", 4.0, 2.0, "B 4-6", 160),
                        cap("b3", 6.0, 6.0, "B 6-12", 220),
                    ]
                ),
            );
            std::fs::write(dir.join("metadata.json"), json).unwrap();
        };
        // Which caption band lights up: 0 for y 40, 1 for 100, …
        let band = |renderer: &mut Renderer, t: f64| -> Vec<usize> {
            let frame = renderer.frame_bgra(t).expect("frame");
            [40usize, 100, 160, 220]
                .iter()
                .enumerate()
                .filter(|(_, &y)| white_rows(&frame, 640, y, y + 50) > 30)
                .map(|(i, _)| i)
                .collect()
        };
        for beyond in ["", r#""beyondEnd":"loop","#] {
            write(beyond);
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 640, 360).expect("renderer");
            for (t, want) in [(4.0, 0usize), (6.0, 1), (8.0, 2), (10.0, 3), (11.5, 3)] {
                assert_eq!(
                    band(&mut renderer, t),
                    vec![want],
                    "{beyond:?} t={t}: B-local {} shows its caption band {want}",
                    t - 3.0
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Models (rung 29): a generated cube glb on a model layer renders lit
    /// — face-on it is one shade, from a keyed three-quarter camera it is
    /// several with the top face brightest — and a `@accent` material
    /// binding paints it the palette's red.
    #[test]
    fn a_model_layer_renders_lit_and_takes_the_palette() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-model-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("cube.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.75, 0.75, 0.75, 1.0]),
        )
        .unwrap();
        let doc = |materials: &str| {
            format!(
                r#"{{"id":"P","name":"Model","createdAt":0,"state":"recorded","minReaderVersion":29,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000",
                  "palette":[{{"name":"accent","colorHex":"E02020"}}]}},
                "resources":[{{"id":"M","kind":"model","filename":"cube.glb","displayName":"Cube","addedAt":0{materials}}}],
                "layers":[{{"id":"L","name":"cube","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"M",
                  "keyframes":[
                    {{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":0}},"transitionDuration":0}},
                    {{"id":"K1","time":1,"camera":{{"yaw":35,"pitch":25}},"transitionDuration":0}}]}}]}}"#
            )
        };
        let render = |json: &str, time: f64| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            renderer.frame_bgra(time).expect("frame")
        };
        // Luminance of the pixels that are not the black background, read
        // between the 10th and 90th percentiles so anti-aliased edges, the
        // rim light and the contact shadow do not decide the answer.
        let lit = |frame: &[u8]| -> (usize, u32, u32) {
            let mut lum: Vec<u32> = frame
                .chunks_exact(4)
                .filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 40)
                .map(|p| (p[2] as u32 * 299 + p[1] as u32 * 587 + p[0] as u32 * 114) / 1000)
                .collect();
            lum.sort_unstable();
            let n = lum.len();
            if n == 0 {
                return (0, 0, 0);
            }
            (n, lum[n / 10], lum[n * 9 / 10])
        };
        let (n, lo, hi) = lit(&render(&doc(""), 0.0));
        assert!(n > 320 * 320 / 8, "the cube is there: {n} lit");
        assert!(hi - lo < 30, "face-on is one shade: {lo}..{hi}");
        let (_, lo, hi) = lit(&render(&doc(""), 1.0));
        assert!(
            hi - lo > 30,
            "three-quarter view shows several shades: {lo}..{hi}"
        );

        let red = render(&doc(r#","materials":{"Body":"@accent"}"#), 1.0);
        let (mut r, mut b, mut n) = (0u64, 0u64, 0u64);
        for p in red.chunks_exact(4) {
            if p[0] as u32 + p[1] as u32 + p[2] as u32 > 30 {
                r += p[2] as u64;
                b += p[0] as u64;
                n += 1;
            }
        }
        assert!(
            n > 0 && r > b * 2,
            "painted with the palette's red: r {r} vs b {b} over {n}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Kinetic reveals (rung 28): flip, tumble and slide each render a
    /// mid-walk frame that is neither empty nor finished — the arriving
    /// units are on their way — and land on the same picture a wipe does.
    #[test]
    fn kinetic_reveals_arrive_mid_walk_and_land() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-kinetic-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = |mode: &str| {
            format!(
                r#"{{"id":"P","name":"Kinetic","createdAt":0,"state":"recorded","minReaderVersion":28,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":640,"canvasHeight":360,"backgroundColorHex":"000000",
                  "subtitleFontSize":72,"subtitleBold":true,"subtitleColorHex":"FFFFFF",
                  "subtitleBackgroundOpacity":0,"subtitleVerticalMargin":120}},
                "resources":[],
                "layers":[{{"id":"L","name":"words","sortIndex":0,"kind":"caption","isEnabled":true,
                  "startTime":0,"duration":2,"captionText":"ONE TWO THREE FOUR",
                  "captionStyle":{{"alignment":"center","reveal":{{"by":"word","mode":"{mode}","seconds":1.6}}}},
                  "keyframes":[]}}]}}"#
            )
        };
        let lit = |json: &str, time: f64| -> usize {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 640, 360).expect("renderer");
            let frame = renderer.frame_bgra(time).expect("frame");
            frame.chunks(4).filter(|p| p[2] > 128).count()
        };
        let landed = lit(&doc("wipe"), 1.9);
        assert!(
            landed > 2000,
            "the wipe lands with the words showing: {landed}"
        );
        for mode in ["flip", "tumble", "slide"] {
            let mid = lit(&doc(mode), 0.8);
            assert!(
                mid > landed / 20 && mid < landed * 19 / 20,
                "{mode} is on its way at mid-walk: {mid} of {landed}"
            );
            let end = lit(&doc(mode), 1.9);
            assert!(
                end > landed * 9 / 10 && end < landed * 11 / 10,
                "{mode} lands on the wipe's picture: {end} vs {landed}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// BT.709 video (review 2026-09-27, P1-23): a clip whose stream says
    /// its transfer is BT.709 is converted to sRGB while sampling, as the
    /// apps convert it from the colour space their decoder attaches — mid
    /// grey 128 reads about 139 — while the same pixels untagged stay as
    /// they are. Headless used to draw every clip untagged: midtones about
    /// 11/255 darker than the app's.
    #[test]
    fn bt709_video_is_converted_like_the_apps_convert_it() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-709-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let clip = |name: &str, tags: &[&str]| -> bool {
            Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .arg("color=c=0x808080:size=64x64:rate=30:duration=1")
                .args(["-pix_fmt", "yuv420p"])
                .args(tags)
                .arg(dir.join("Resources").join(name))
                .status()
                .is_ok_and(|s| s.success())
        };
        // Tagged through the frames (setparams): ffmpeg takes a stream's
        // colour tags from its frames, and output flags alone do not stick.
        let tagged = [
            "-vf",
            "setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709",
        ];
        assert!(
            clip("tagged.mp4", &tagged) && clip("plain.mp4", &[]),
            "ffmpeg makes the clips"
        );
        let centre = |file: &str| -> i32 {
            std::fs::write(
                dir.join("metadata.json"),
                format!(
                    r#"{{"id":"P","name":"709","createdAt":0,"state":"recorded","minReaderVersion":18,
                    "trimStart":0,"trimEnd":1,"videoDuration":1,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":64,"canvasHeight":64,"backgroundColorHex":"000000"}},
                    "resources":[{{"id":"R","kind":"video","filename":"{file}","displayName":"c","addedAt":0,
                      "duration":1,"imageCuts":[],"disabledAudioTrackIndices":[]}}],
                    "layers":[{{"id":"V","name":"v","sortIndex":0,"kind":"video","isEnabled":true,
                      "startTime":0,"duration":1,"resourceID":"R","keyframes":[]}}]}}"#
                ),
            )
            .unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 64, 64).expect("renderer");
            let stride = renderer.width as usize;
            let frame = renderer.frame_bgra(0.5).expect("frame");
            frame[(32 * stride + 32) * 4 + 1] as i32
        };
        let plain = centre("plain.mp4");
        let converted = centre("tagged.mp4");
        assert!((plain - 128).abs() <= 3, "untagged grey stays: {plain}");
        assert!(
            (converted - 139).abs() <= 3,
            "BT.709 grey is converted: {converted} (plain {plain})"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A still stored sideways with an EXIF orientation renders upright, and
    /// a P3-tagged picture renders as the colour it shows (review
    /// 2026-09-27, P1-23) — what ImageIO does in the apps. Headless used to
    /// draw the stored pixels: sideways, and desaturated.
    #[test]
    fn a_rotated_p3_still_renders_upright_and_in_its_colour() {
        use image::ImageEncoder;
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-still-render-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        // Stored 40 wide, 20 tall, P3 (180, 60, 60) on the left half and
        // black on the right; EXIF orientation 6 turns it 90° clockwise,
        // so upright it is 20 wide, 40 tall, the colour along the top.
        let mut stored = Vec::new();
        for _y in 0..20 {
            for x in 0..40 {
                stored.extend_from_slice(if x < 20 {
                    &[180, 60, 60, 255]
                } else {
                    &[0, 0, 0, 255]
                });
            }
        }
        let exif: Vec<u8> = vec![
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0,
            0,
        ];
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        encoder.set_exif_metadata(exif).unwrap();
        encoder
            .set_icc_profile(moxcms::ColorProfile::new_display_p3().encode().unwrap())
            .unwrap();
        encoder
            .write_image(&stored, 40, 20, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(dir.join("Resources/photo.png"), &bytes).unwrap();
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"photo","createdAt":0,"state":"recorded","minReaderVersion":18,
                "trimStart":0,"trimEnd":1,"videoDuration":1,"subtitles":[],
                "compositionSettings":{"canvasWidth":20,"canvasHeight":40,"backgroundColorHex":"000000"},
                "resources":[{"id":"I","kind":"image","filename":"photo.png","displayName":"p","addedAt":0,
                  "pixelWidth":20,"pixelHeight":40,"imageCuts":[],"disabledAudioTrackIndices":[]}],
                "layers":[{"id":"L","name":"p","sortIndex":0,"kind":"image","isEnabled":true,
                  "startTime":0,"duration":1,"resourceID":"I","keyframes":[]}]}"#,
        )
        .unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 20, 40).expect("renderer");
        let stride = renderer.width as usize;
        let frame = renderer.frame_bgra(0.5).expect("frame");
        let at = |x: usize, y: usize| {
            let i = (y * stride + x) * 4;
            (frame[i + 2] as i32, frame[i + 1] as i32, frame[i] as i32)
        };
        let (r, g, b) = at(10, 8);
        assert!(
            r > 188 && g < 54 && b < 60,
            "upright, and redder than its raw numbers: {:?}",
            (r, g, b)
        );
        let (r, _, _) = at(10, 32);
        assert!(r < 20, "the black half is at the bottom: {r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Keyframed caption placement (review 2026-09-27, P1-20): a caption
    /// whose keyframes place it travels between the rules' ORIGINS — here
    /// from the top-left corner to the bottom-right over a two-second ramp,
    /// over a style that says `top` — where it used to stand still at the
    /// style's place (an agent's fly-across rendered as a parked title).
    /// Read by intent: the lit pixels' centre starts in the top-left
    /// quarter, ends in the bottom-right one, and is halfway at mid-ramp.
    #[test]
    fn a_caption_travels_between_keyframed_placements() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-capmove-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"Move","createdAt":0,"state":"recorded","minReaderVersion":18,
                "trimStart":0,"trimEnd":3,"videoDuration":3,"subtitles":[],
                "compositionSettings":{"canvasWidth":640,"canvasHeight":360,"backgroundColorHex":"000000",
                  "subtitleFontSize":48,"subtitleBold":true,"subtitleColorHex":"FFFFFF",
                  "subtitleBackgroundOpacity":0},
                "resources":[],
                "layers":[{"id":"L","name":"word","sortIndex":0,"kind":"caption","isEnabled":true,
                  "startTime":0,"duration":3,"captionText":"III",
                  "captionStyle":{"alignment":"center","leftMargin":10,"rightMargin":10,
                                  "placement":{"anchor":"top"}},
                  "keyframes":[
                    {"id":"A","time":0,"transitionDuration":0,
                     "placement":{"anchor":"topLeft","offset":[20,20]}},
                    {"id":"B","time":2,"transitionDuration":2,
                     "placement":{"anchor":"bottomRight","offset":[-20,-20]}}]}]}"#,
        )
        .unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 640, 360).expect("renderer");
        let stride = renderer.width as usize;
        let mut centre = |time: f64| -> (f64, f64) {
            let frame = renderer.frame_bgra(time).expect("frame");
            let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
            for y in 0..360 {
                for x in 0..640 {
                    if frame[(y * stride + x) * 4 + 2] > 128 {
                        sx += x as f64;
                        sy += y as f64;
                        n += 1.0;
                    }
                }
            }
            assert!(n > 50.0, "the caption is drawn at {time}s");
            (sx / n, sy / n)
        };
        let start = centre(0.0);
        let middle = centre(1.0);
        let end = centre(2.5);
        assert!(
            start.0 < 160.0 && start.1 < 90.0,
            "starts top-left: {start:?}"
        );
        assert!(end.0 > 480.0 && end.1 > 270.0, "ends bottom-right: {end:?}");
        let halfway = ((start.0 + end.0) / 2.0, (start.1 + end.1) / 2.0);
        assert!(
            (middle.0 - halfway.0).abs() < 12.0 && (middle.1 - halfway.1).abs() < 12.0,
            "halfway at mid-ramp: {middle:?} vs {halfway:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Caption tilt: `tiltY` keyframes on a caption layer lean it in
    /// perspective — the lit width of a wide white word narrows against
    /// its flat twin, and its near edge stays the taller one.
    #[test]
    fn a_caption_with_tilt_keyframes_leans() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-tilt-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = |keyframes: &str| {
            format!(
                r#"{{"id":"P","name":"Tilt","createdAt":0,"state":"recorded",
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":640,"canvasHeight":360,"backgroundColorHex":"000000",
                  "subtitleFontSize":120,"subtitleBold":true,"subtitleColorHex":"FFFFFF",
                  "subtitleBackgroundOpacity":0,"subtitleVerticalMargin":100}},
                "resources":[],
                "layers":[{{"id":"L","name":"word","sortIndex":0,"kind":"caption","isEnabled":true,
                  "startTime":0,"duration":2,"captionText":"WWWWWW",
                  "captionStyle":{{"alignment":"center"}},"keyframes":[{keyframes}]}}]}}"#
            )
        };
        let lit = |json: &str| -> (usize, usize, usize) {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 640, 360).expect("renderer");
            let stride = renderer.width as usize;
            let frame = renderer.frame_bgra(1.0).expect("frame");
            let mut columns = vec![0usize; 640];
            for y in 0..360 {
                for (x, count) in columns.iter_mut().enumerate() {
                    if frame[(y * stride + x) * 4 + 2] > 128 {
                        *count += 1;
                    }
                }
            }
            let first = columns.iter().position(|&c| c > 0).unwrap_or(0);
            let last = columns.iter().rposition(|&c| c > 0).unwrap_or(0);
            // The outermost lit column of a glyph raster is a letter's own
            // edge, so the edges are read as the tallest column in each
            // outer third of the lit span.
            let third = (last.saturating_sub(first) / 3).max(1);
            let tallest =
                |range: std::ops::Range<usize>| columns[range].iter().copied().max().unwrap_or(0);
            (
                last.saturating_sub(first),
                tallest(first..(first + third).min(last + 1)),
                tallest(last.saturating_sub(third)..last + 1),
            )
        };
        let flat = lit(&doc(""));
        let leaning = lit(&doc(
            r#"{"id":"K","time":0,"tiltX":0,"tiltY":60,"transitionDuration":0}"#,
        ));
        // A sanity floor, not a font measurement: six W's are ~257 px wide
        // in DejaVu Sans (Linux) and wider in Helvetica Neue.
        assert!(flat.0 > 200, "the flat word is wide: {}", flat.0);
        assert!(
            leaning.0 < flat.0 * 3 / 4,
            "a tilted caption is narrower: {} vs {} flat",
            leaning.0,
            flat.0
        );
        assert!(
            leaning.1 > leaning.2,
            "its near edge is taller: {} vs {}",
            leaning.1,
            leaning.2
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Extruded type (rung 27): a big white word on black gains a side —
    /// grey pixels down-right of every stroke that the flat twin does not
    /// have — and the face stays white.
    #[test]
    fn extruded_type_has_a_side() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-depth-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = |depth: &str| {
            format!(
                r#"{{"id":"P","name":"Depth","createdAt":0,"state":"recorded","minReaderVersion":27,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":640,"canvasHeight":360,"backgroundColorHex":"000000",
                  "subtitleFontSize":160,"subtitleBold":true,"subtitleColorHex":"FFFFFF",
                  "subtitleBackgroundOpacity":0,"subtitleVerticalMargin":80}},
                "resources":[],
                "layers":[{{"id":"L","name":"word","sortIndex":0,"kind":"caption","isEnabled":true,
                  "startTime":0,"duration":2,"captionText":"IIII",
                  "captionStyle":{{"alignment":"center"{depth}}},"keyframes":[]}}]}}"#
            )
        };
        let render = |json: &str| -> (Vec<u8>, usize) {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 640, 360).expect("renderer");
            let stride = renderer.width as usize;
            (renderer.frame_bgra(1.0).expect("frame"), stride)
        };
        let count = |frame: &[u8], stride: usize, keep: &dyn Fn(u8, u8, u8) -> bool| -> usize {
            (0..360)
                .flat_map(|y| (0..640).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let i = (y * stride + x) * 4;
                    keep(frame[i + 2], frame[i + 1], frame[i])
                })
                .count()
        };
        let grey = |r: u8, g: u8, b: u8| r == g && g == b && r > 40 && r < 200;
        let white = |r: u8, g: u8, _b: u8| r > 250 && g > 250;
        let (flat, stride) = render(&doc(""));
        let (deep, _) = render(&doc(r#","depth":{"count":6,"offset":[3,3],"shade":0.6}"#));
        let (flat_greys, deep_greys) = (count(&flat, stride, &grey), count(&deep, stride, &grey));
        assert!(
            deep_greys > flat_greys + 400,
            "the side is grey where the flat twin is black: {deep_greys} vs {flat_greys}"
        );
        assert!(
            count(&deep, stride, &white) > 2000 && count(&flat, stride, &white) > 2000,
            "the face stays white"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Follow the pointer (rung 26): a synthetic track on the plate — the
    /// pointer on the white left half, then jumping to the black right
    /// half — and a layer that follows it at zoom 2: the window is where
    /// the pointer settled, and a click draws its ring for half a second.
    #[test]
    fn a_layer_follows_the_pointer_and_rings_its_clicks() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-follow-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let (w, h) = (64u32, 48u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let v = if x < 32 { 255 } else { 0 };
                rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        write_png(&dir.join("Resources/plate.png"), &rgba, w, h).unwrap();
        // A canvas big enough for a ring to have a size: rings scale with it.
        let json = r#"{"id":"P","name":"Follow","createdAt":0,"state":"recorded","minReaderVersion":26,
            "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
            "compositionSettings":{"canvasWidth":640,"canvasHeight":480,"backgroundColorHex":"1020C0"},
            "resources":[{"id":"I","kind":"image","filename":"plate.png","displayName":"plate","addedAt":0,
              "pixelWidth":64,"pixelHeight":48,"imageCuts":[],"disabledAudioTrackIndices":[],
              "pointer":{"samples":[[0,0.25,0.5],[1.5,0.75,0.5]],"clicks":[[1.0,0.25,0.5]]}}],
            "layers":[{"id":"L","name":"plate","sortIndex":0,"kind":"image","isEnabled":true,
              "startTime":0,"duration":4,"resourceID":"I",
              "follow":{"zoom":2,"smoothing":0.2,"clickColorHex":"FF6A00"},"keyframes":[]}]}"#;
        std::fs::write(dir.join("metadata.json"), json).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 640, 480).expect("renderer");
        // Rows are strided by the renderer's own width, whatever it settled on.
        let stride = renderer.width as usize;
        let px = move |frame: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = (y * stride + x) * 4;
            [frame[i + 2], frame[i + 1], frame[i]]
        };
        let early = renderer.frame_bgra(0.5).expect("frame");
        assert!(
            px(&early, 320, 240)[1] > 200,
            "on the white half at first: {:?} (stride {stride})",
            px(&early, 320, 240)
        );
        let late = renderer.frame_bgra(3.5).expect("frame");
        assert!(
            px(&late, 320, 240)[1] < 20,
            "settled on the black half: {:?}",
            px(&late, 320, 240)
        );
        // The ring: an antialiased orange stroke over white — red stays full
        // and blue drops well below it — somewhere around the click's place,
        // and nowhere before the click or half a second after it.
        let orange = |frame: &[u8]| {
            (160..480).any(|x| {
                (80..400).any(|y| {
                    let p = px(frame, x, y);
                    p[0] > 200 && p[0] as i32 > p[2] as i32 + 60
                })
            })
        };
        let ringed = renderer.frame_bgra(1.1).expect("frame");
        assert!(orange(&ringed), "a click ring at 1.1 s (stride {stride})");
        assert!(!orange(&early), "no ring before the click");
        let gone = renderer.frame_bgra(2.0).expect("frame");
        assert!(!orange(&gone), "the ring is gone half a second later");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The five newer transition kinds (rung 25), mid-way through a
    /// layer's own entry, each against a plain fade at the same instant:
    /// the blur dissolve softens the plate's edge, the zoom moves it, the
    /// flash lifts the black half, the glitch pulls the channels apart,
    /// and the dip is still dark where the fade already shows.
    #[test]
    fn the_newer_transitions_read_mid_way() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-trans-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        // White for the left quarter, black beyond: an edge at x = 16.
        let (w, h) = (64u32, 48u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let v = if x < 16 { 255 } else { 0 };
                rgba[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        write_png(&dir.join("Resources/plate.png"), &rgba, w, h).unwrap();
        let doc = |kind: &str| {
            format!(
                r#"{{"id":"P","name":"Tr","createdAt":0,"state":"recorded","minReaderVersion":25,
                "trimStart":0,"trimEnd":3,"videoDuration":3,"subtitles":[],
                "compositionSettings":{{"canvasWidth":64,"canvasHeight":48,"backgroundColorHex":"000000"}},
                "resources":[{{"id":"I","kind":"image","filename":"plate.png","displayName":"plate","addedAt":0,
                  "pixelWidth":64,"pixelHeight":48,"imageCuts":[],"disabledAudioTrackIndices":[]}}],
                "layers":[{{"id":"L","name":"plate","sortIndex":0,"kind":"image","isEnabled":true,
                  "startTime":0,"duration":3,"resourceID":"I",
                  "transitionIn":{{"kind":"{kind}","duration":1.0}},"keyframes":[]}}]}}"#
            )
        };
        let render = |json: &str, at: f64| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 64, 48).expect("renderer");
            renderer.frame_bgra(at).expect("frame")
        };
        let px = |frame: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = (y * 64 + x) * 4;
            [frame[i + 2], frame[i + 1], frame[i]]
        };
        let fade = render(&doc("fade"), 0.5);
        assert!(
            px(&fade, 14, 24)[1] > 100 && px(&fade, 18, 24)[1] < 10,
            "the fade twin: a hard edge at half opacity — {:?} {:?} (row: {:?})",
            px(&fade, 14, 24),
            px(&fade, 18, 24),
            (0..64)
                .step_by(4)
                .map(|x| px(&fade, x, 24)[1])
                .collect::<Vec<_>>()
        );

        // The softness scales with the canvas: 28 px at 900 tall is 1.5 px
        // here, so the tell is the texel beside the edge, not two away.
        let soft = render(&doc("blurDissolve"), 0.5);
        assert!(
            px(&soft, 16, 24)[1] > px(&fade, 16, 24)[1] + 8,
            "blur dissolve softens the edge: {:?} vs fade {:?}",
            px(&soft, 16, 24),
            px(&fade, 16, 24)
        );

        let zoom = render(&doc("zoom"), 0.5);
        // 17.5% larger about the centre: the edge at 16 moves to about 13.
        assert!(
            px(&zoom, 15, 24)[1] < 60,
            "zoom moved the edge inward: {:?}",
            px(&zoom, 15, 24)
        );

        let flash = render(&doc("flash"), 0.5);
        assert!(
            px(&flash, 40, 24)[1] > 60,
            "flash lifts the black half: {:?}",
            px(&flash, 40, 24)
        );

        let glitch = render(&doc("glitch"), 0.5);
        let split = (0..48).any(|y| {
            let p = px(&glitch, 15, y);
            (p[0] as i32 - p[2] as i32).abs() > 40
        });
        assert!(split, "glitch pulls the channels apart at the edge");

        let dip = render(&doc("dip"), 0.25);
        assert!(
            px(&dip, 8, 24)[1] < 5,
            "dip is still dark at a quarter: {:?}",
            px(&dip, 8, 24)
        );
        let dip_late = render(&doc("dip"), 0.75);
        assert!(
            px(&dip_late, 8, 24)[1] > 100,
            "and half way in by three quarters"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// B3.4 (LUT): an inverting cube on the plate turns red into cyan and
    /// green into magenta; the unlutted twin keeps its colours; amount 0
    /// is the twin.
    #[test]
    fn a_lut_grades_the_layer_through_the_cube() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-lut-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let (w, h) = (64u32, 48u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = (y * w as usize + x) * 4;
                let red = (20..44).contains(&x) && (12..36).contains(&y);
                rgba[i..i + 4].copy_from_slice(if red {
                    &[255, 0, 0, 255]
                } else {
                    &[0, 255, 0, 255]
                });
            }
        }
        write_png(&dir.join("Resources/plate.png"), &rgba, w, h).unwrap();
        // Size-2 inverting cube: every corner maps to its opposite.
        std::fs::write(
            dir.join("Resources/invert.cube"),
            "LUT_3D_SIZE 2\n1 1 1\n0 1 1\n1 0 1\n0 0 1\n1 1 0\n0 1 0\n1 0 0\n0 0 0\n",
        )
        .unwrap();
        let doc = |amount: Option<f64>| {
            let adjustments = match amount {
                Some(a) => format!(r#","adjustments":{{"lutResourceID":"K","lutAmount":{a}}}"#),
                None => String::new(),
            };
            // A plain neighbour on the right: the strip must never land on
            // it (texture slots are per quad; the strip joins after them).
            let neighbour = r#",{"id":"N","name":"plain","sortIndex":1,"kind":"image","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"I",
                  "keyframes":[{"id":"nk","time":0,"placement":{"width":16,"anchor":"topRight"},"transitionDuration":0}]}"#;
            format!(
                r#"{{"id":"P","name":"Lut","createdAt":0,"state":"recorded","minReaderVersion":23,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":64,"canvasHeight":48,"backgroundColorHex":"101014"}},
                "resources":[{{"id":"I","kind":"image","filename":"plate.png","displayName":"plate","addedAt":0,
                  "pixelWidth":64,"pixelHeight":48,"imageCuts":[],"disabledAudioTrackIndices":[]}},
                  {{"id":"K","kind":"lut","filename":"invert.cube","displayName":"invert","addedAt":0,
                  "imageCuts":[],"disabledAudioTrackIndices":[]}}],
                "layers":[{{"id":"L","name":"plate","sortIndex":0,"kind":"image","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"I"{adjustments},"keyframes":[]}}{neighbour}]}}"#
            )
        };
        let render = |json: &str| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 64, 48).expect("renderer");
            renderer.frame_bgra(1.0).expect("frame")
        };
        let px = |frame: &[u8], x: usize, y: usize| -> [u8; 3] {
            let i = (y * 64 + x) * 4;
            [frame[i + 2], frame[i + 1], frame[i]]
        };
        let graded = render(&doc(Some(1.0)));
        // The 16-px neighbour in the top-right corner is the plain plate.
        let corner = px(&graded, 62, 1);
        assert!(
            corner[1] > 200 && corner[0] < 40 && corner[2] < 40,
            "the neighbour stays green: {corner:?}"
        );
        let plain = render(&doc(None));
        let zero = render(&doc(Some(0.0)));
        assert_eq!(
            px(&plain, 32, 24),
            px(&zero, 32, 24),
            "amount 0 is the plain picture"
        );
        let subject = px(&graded, 32, 24);
        assert!(
            subject[0] < 30 && subject[1] > 225 && subject[2] > 225,
            "red inverts to cyan: {subject:?}"
        );
        let plate = px(&graded, 4, 4);
        assert!(
            plate[0] > 225 && plate[1] < 30 && plate[2] > 225,
            "green inverts to magenta: {plate:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// B3.5: an alpha export renders over nothing — the container says
    /// yuva, an empty corner decodes fully transparent, and the drawn
    /// subject keeps its colour and coverage.
    #[test]
    fn an_alpha_export_keeps_transparency_and_the_subject() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        if std::process::Command::new("ffmpeg")
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| !s.success())
            .unwrap_or(true)
        {
            eprintln!("ffmpeg unavailable; skipping");
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-alpha-cli-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A red disc drawing in the middle, nothing else; the settings
        // colour must not paint under an alpha export.
        std::fs::write(
            dir.join("metadata.json"),
            r#"{"id":"P","name":"Alpha","createdAt":0,"state":"recorded","minReaderVersion":18,
            "trimStart":0,"trimEnd":1,"videoDuration":1,"subtitles":[],
            "compositionSettings":{"canvasWidth":64,"canvasHeight":48,"backgroundColorHex":"1020C0"},
            "resources":[{"id":"D","kind":"drawing","filename":"","displayName":"disc","addedAt":0,"imageCuts":[],
              "disabledAudioTrackIndices":[],"drawing":{"shapes":[{"id":"S","kind":"oval","points":[[16,8],[48,40]],
              "strokeColorHex":"FF0000","strokeWidth":1,"fillColorHex":"FF0000","arrowStart":false,"arrowEnd":false}]}}],
            "layers":[{"id":"L","name":"disc","sortIndex":0,"kind":"drawing","isEnabled":true,
              "startTime":0,"duration":1,"resourceID":"D","keyframes":[]}]}"#,
        )
        .unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let out = dir.join("alpha.mov");
        let settings = ExportSettings {
            width: 64,
            height: 48,
            codec: promo_media::VideoCodec::ProRes4444,
            alpha: true,
            start: 0.0,
            end: 0.5,
            fps: 30.0,
            overlay: None,
        };
        export_video(
            &project,
            &out,
            &settings,
            &mut |_, _| true,
            ProxyPolicy::Off,
        )
        .expect("export");
        use promo_media::VideoDecoder;
        let mut decoder = promo_media::ffmpeg::FfmpegDecoder::open(&out).expect("decoder");
        assert!(decoder.info().has_alpha, "{:?}", decoder.info());
        let Some(promo_gpu::GpuSurface::CpuPixels { data, width, .. }) =
            decoder.frame_at(0.2).expect("frame")
        else {
            panic!("cpu pixels expected");
        };
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * width as usize + x) * 4;
            [data[i], data[i + 1], data[i + 2], data[i + 3]]
        };
        let corner = px(2, 2);
        assert!(
            corner[3] < 8,
            "the empty corner is transparent, not the settings colour: {corner:?}"
        );
        let centre = px(32, 24);
        assert!(
            centre[3] > 240 && centre[2] > 200 && centre[1] < 60,
            "the disc is opaque red: {centre:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The nesting oracle: a composition placed as a clip must render
    /// pixel-identical to the same layers flattened into the parent with
    /// their times offset — the recursion adds a texture round trip and
    /// nothing else. An independent oracle: both documents go through the
    /// CLI's own renderer, not a twin of it.
    #[test]
    fn a_nested_composition_renders_as_its_layers_flattened() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-nest-oracle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shape = r#"{"id":"S","kind":"oval","points":[[20,10],[140,80]],"strokeColorHex":"FFFFFF",
            "strokeWidth":2,"fillColorHex":"5B8CFF","arrowStart":false,"arrowEnd":false}"#;
        let drawing = format!(
            r#"{{"id":"D","kind":"drawing","filename":"","displayName":"Blob","addedAt":0,"imageCuts":[],
            "disabledAudioTrackIndices":[],"drawing":{{"shapes":[{}]}}}}"#,
            shape
        );
        // The composition's layers: a plate and the drawing, on the
        // composition's own clock (0…3). The flattened twin carries the same
        // two layers offset by the card's start and NO plate of its own: one
        // background layer paints per document level, and outside the card's
        // window both documents show the settings colour.
        let inner = |offset: f64| {
            format!(
                r#"{{"id":"IB","name":"plate","sortIndex":0,"kind":"background","isEnabled":true,
                  "startTime":{o},"duration":3,"keyframes":[
                    {{"id":"IK","time":0,"colorHex":"203040","transitionDuration":0}}]}},
                  {{"id":"ID","name":"blob","sortIndex":1,"kind":"drawing","isEnabled":true,
                  "startTime":{o1},"duration":2,"resourceID":"D","keyframes":[]}}"#,
                o = offset,
                o1 = offset + 0.5
            )
        };
        let nested = format!(
            r#"{{"id":"P","name":"Nested","createdAt":0,"state":"recorded","minReaderVersion":19,
            "trimStart":0,"trimEnd":5,"videoDuration":5,"subtitles":[],
            "compositionSettings":{{"canvasWidth":160,"canvasHeight":90,"backgroundColorHex":"101014"}},
            "resources":[{drawing},
              {{"id":"C","kind":"composition","filename":"","displayName":"Card","addedAt":0,
               "duration":3,"pixelWidth":160,"pixelHeight":90,"imageCuts":[],
               "composition":{{"canvasWidth":160,"canvasHeight":90,"layers":[{inner}]}}}}],
            "layers":[
              {{"id":"BG","name":"bg","sortIndex":0,"kind":"background","isEnabled":true,
               "startTime":0,"duration":5,"keyframes":[]}},
              {{"id":"L","name":"card","sortIndex":1,"kind":"video","isEnabled":true,
               "startTime":1,"duration":3,"resourceID":"C","keyframes":[]}}]}}"#,
            drawing = drawing,
            inner = inner(0.0)
        );
        let flattened = format!(
            r#"{{"id":"P","name":"Flat","createdAt":0,"state":"recorded","minReaderVersion":18,
            "trimStart":0,"trimEnd":5,"videoDuration":5,"subtitles":[],
            "compositionSettings":{{"canvasWidth":160,"canvasHeight":90,"backgroundColorHex":"101014"}},
            "resources":[{drawing}],
            "layers":[{inner}]}}"#,
            drawing = drawing,
            inner = inner(1.0)
                .replace(
                    r#""sortIndex":0,"kind":"background""#,
                    r#""sortIndex":1,"kind":"background""#
                )
                .replace(
                    r#""sortIndex":1,"kind":"drawing""#,
                    r#""sortIndex":2,"kind":"drawing""#
                )
        );
        let render = |json: &str, at: f64| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 160, 90).expect("renderer");
            renderer.frame_bgra(at).expect("frame")
        };
        for at in [0.5, 1.2, 2.0, 3.5] {
            let a = render(&nested, at);
            let b = render(&flattened, at);
            assert_eq!(a.len(), b.len());
            let worst = a
                .iter()
                .zip(&b)
                .map(|(x, y)| (*x as i32 - *y as i32).abs())
                .max()
                .unwrap();
            let differing = a.iter().zip(&b).filter(|(x, y)| x != y).count();
            assert!(
                worst <= 3,
                "t={at}: nested and flattened differ by up to {worst} ({differing} bytes); \
                 first px nested={:?} flat={:?}, centre nested={:?} flat={:?}",
                &a[0..4],
                &b[0..4],
                &a[(45 * 160 + 80) * 4..(45 * 160 + 80) * 4 + 4],
                &b[(45 * 160 + 80) * 4..(45 * 160 + 80) * 4 + 4]
            );
            if at == 2.0 {
                // The picture is not trivially empty: the blob (visible from
                // 0.5 on the card's clock, 1.5 on the parent's) is there.
                let blue = a.chunks(4).filter(|px| px[0] > 200 && px[2] < 140).count();
                assert!(
                    blue > 500,
                    "t={at}: the nested blob is drawn ({blue} blue pixels)"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The outgoing clip runs on its OWN mapping through the transition: a
    /// clip trimmed to start at 5 s, taken over by a composition fresh at
    /// 3 s through a wipe from the left, still shows source 5.3 s on the
    /// right at t=3.3 — the frame the layer shows at material 0.3 without
    /// the swap. Mapped through the arriving composition it would read 0.3.
    #[test]
    fn an_outgoing_clip_keeps_its_own_trim_through_a_takeover() {
        let dir = std::env::temp_dir().join(format!("promo-outgoing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=30:duration=10")
            .args(["-pix_fmt", "yuv420p"])
            .arg(dir.join("Resources/clip.mp4"))
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok || promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let write = |swap: &str| {
            let json = format!(
                r#"{{"id":"P","name":"P","createdAt":0,"state":"recorded","minReaderVersion":50,"trimStart":0,"trimEnd":8,"videoDuration":8,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":180,"backgroundColorHex":"000000","fps":30}},
                "resources":[
                  {{"id":"clip","kind":"video","filename":"clip.mp4","displayName":"clip","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],
                    "videoNaturalWidth":320,"videoNaturalHeight":180,"duration":10,"trimStart":5,"trimEnd":10}},
                  {{"id":"C","kind":"composition","filename":"","displayName":"C","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],
                    "pixelWidth":320,"pixelHeight":180,"duration":20,"composition":{{"canvasWidth":320,"canvasHeight":180,"backgroundColorHex":"3050C0","layers":[]}}}}],
                "layers":[{{"id":"L","name":"L","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":8,"resourceID":"clip",
                  "keyframes":[{{"id":"k0","time":0,"placement":{{"height":180,"anchor":"topLeft","offset":[0,0]}}}}{swap}]}}]}}"#
            );
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            Renderer::new(&project, 320, 180).expect("renderer")
        };
        let mut swapped = write(
            r#",{"id":"k1","time":3,"resourceID":"C","sourceTime":0,
                "transition":{"kind":"wipe","from":"left","duration":1.0}}"#,
        );
        let during = swapped.frame_bgra(3.3).expect("frame");
        let mut alone = write("");
        let reference = alone.frame_bgra(0.3).expect("frame");
        // The right fifth is still the outgoing clip at 30% of the wipe.
        let right = |f: &[u8]| -> Vec<u8> {
            (0..180)
                .flat_map(|y| {
                    (260..320).flat_map(move |x| (0..3).map(move |c| (y * 320 + x) * 4 + c))
                })
                .map(|i| f[i])
                .collect()
        };
        let (a, b) = (right(&during), right(&reference));
        let worst = a
            .iter()
            .zip(&b)
            .map(|(x, y)| x.abs_diff(*y))
            .max()
            .unwrap_or(0);
        assert!(
            worst <= 8,
            "the outgoing clip shows its own source 5.3 s (worst channel diff {worst})"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A swap's transition draws the OUTGOING picture underneath the
    /// arriving one, whatever each is made of: video → composition, video →
    /// video, video → image, composition → video and image → video, under
    /// every transition kind. Red goes out, blue comes in over black: at 30%
    /// of the transition red must still be on screen (where a wipe has not
    /// reached, under a fade, beside a push…), before it only red, after it
    /// none. The engine used to drop a video layer's own clip as the
    /// outgoing material (the swap rule filtered it), and the headless host
    /// served one clip per layer, so a second clip could not arrive at all.
    #[test]
    fn the_outgoing_picture_stays_through_every_swap_transition() {
        let dir = std::env::temp_dir().join(format!("promo-swap-out-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let make = |args: &[&str], out: &str| {
            Command::new("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
                .args(args)
                .arg(dir.join("Resources").join(out))
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };
        let ok = make(
            &["color=c=red:s=160x90:r=30:d=6", "-pix_fmt", "yuv420p"],
            "red.mp4",
        ) && make(
            &["color=c=blue:s=160x90:r=30:d=6", "-pix_fmt", "yuv420p"],
            "blue.mp4",
        ) && make(&["color=c=red:s=160x90", "-frames:v", "1"], "red.png")
            && make(&["color=c=blue:s=160x90", "-frames:v", "1"], "blue.png");
        if !ok || promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let video = |id: &str, file: &str| {
            format!(
                r#"{{"id":"{id}","kind":"video","filename":"{file}","displayName":"{id}","addedAt":0,"imageCuts":[],
                    "disabledAudioTrackIndices":[],"videoNaturalWidth":160,"videoNaturalHeight":90,"duration":6}}"#
            )
        };
        let image = |id: &str, file: &str| {
            format!(
                r#"{{"id":"{id}","kind":"image","filename":"{file}","displayName":"{id}","addedAt":0,"imageCuts":[],
                    "disabledAudioTrackIndices":[],"pixelWidth":160,"pixelHeight":90}}"#
            )
        };
        let comp = |id: &str, hex: &str| {
            format!(
                r#"{{"id":"{id}","kind":"composition","filename":"","displayName":"{id}","addedAt":0,"imageCuts":[],
                    "disabledAudioTrackIndices":[],"pixelWidth":160,"pixelHeight":90,"duration":6,
                    "composition":{{"canvasWidth":160,"canvasHeight":90,"backgroundColorHex":"{hex}","layers":[]}}}}"#
            )
        };
        let resources = [
            video("Vr", "red.mp4"),
            video("Vb", "blue.mp4"),
            image("Ir", "red.png"),
            image("Ib", "blue.png"),
            comp("Cr", "FF0000"),
            comp("Cb", "0000FF"),
        ]
        .join(",");
        // (name, layer kind, outgoing, incoming)
        let pairs = [
            ("video → composition", "video", "Vr", "Cb"),
            ("video → video", "video", "Vr", "Vb"),
            ("video → image", "video", "Vr", "Ib"),
            ("composition → video", "video", "Cr", "Vb"),
            ("image → video", "image", "Ir", "Vb"),
        ];
        // Each sampled where its arrival is still partial (see `at`).
        let kinds = [
            "fade",
            "wipe",
            "slide",
            "push",
            "scale",
            "blurDissolve",
            "zoom",
            "flash",
            "glitch",
            "dip",
        ];
        // BGRA: red-dominant pixels can only be the outgoing picture.
        let red = |f: &[u8]| {
            f.chunks_exact(4)
                .filter(|p| p[2] > 100 && p[2] as i32 > p[0] as i32 + 60)
                .count()
        };
        let blue = |f: &[u8]| {
            f.chunks_exact(4)
                .filter(|p| p[0] > 100 && p[0] as i32 > p[2] as i32 + 60)
                .count()
        };
        let total = 160 * 90;
        let mut failures = Vec::new();
        for (name, kind, from, to) in pairs {
            for transition in kinds {
                let json = format!(
                    r#"{{"id":"P","name":"P","createdAt":0,"state":"recorded","minReaderVersion":50,"trimStart":0,"trimEnd":5,
                    "videoDuration":5,"subtitles":[],
                    "compositionSettings":{{"canvasWidth":160,"canvasHeight":90,"backgroundColorHex":"000000","fps":30}},
                    "resources":[{resources}],
                    "layers":[{{"id":"L","name":"L","sortIndex":0,"kind":"{kind}","isEnabled":true,"startTime":0,"duration":5,
                      "resourceID":"{from}","keyframes":[
                        {{"id":"k0","time":0,"placement":{{"height":90,"anchor":"topLeft","offset":[0,0]}}}},
                        {{"id":"k1","time":2,"resourceID":"{to}",
                          "transition":{{"kind":"{transition}","from":"left","duration":1.0}}}}]}}]}}"#
                );
                std::fs::write(dir.join("metadata.json"), json).unwrap();
                let project = crate::project::Project::open(&dir).expect("project");
                let mut r = Renderer::new(&project, 160, 90).expect("renderer");
                let before = r.frame_bgra(1.5).expect("frame");
                // 30% in — earlier for the kinds whose arrival is nearly
                // opaque at once (a flash, a glitch) or whose departure
                // fades (zoom), so the departure is still there to see.
                let at = match transition {
                    "flash" => 2.1,
                    "glitch" => 2.05,
                    "zoom" => 2.15,
                    _ => 2.3,
                };
                let during = r.frame_bgra(at).expect("frame");
                let after = r.frame_bgra(3.5).expect("frame");
                let (rb, rd, ra, ba) = (red(&before), red(&during), red(&after), blue(&after));
                if rb < total * 9 / 10 || rd < total / 10 || ra > 0 || ba < total * 9 / 10 {
                    failures.push(format!(
                        "{name} {transition}: red before {rb}, during {rd}, after {ra}; blue after {ba} (of {total})"
                    ));
                }
                if transition == "wipe" {
                    // From the left: at 30% the left edge is the arrival,
                    // the right edge — not yet reached — the departure.
                    let px = |x: usize, y: usize| {
                        let i = (y * 160 + x) * 4;
                        (during[i + 2], during[i])
                    };
                    let (left, right) = (px(10, 45), px(150, 45));
                    if !(left.1 > 150 && left.0 < 80 && right.0 > 150 && right.1 < 80) {
                        failures.push(format!(
                            "{name} wipe: left (r,b) {left:?} should be blue, right {right:?} red"
                        ));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Issue #12: a clip inside a composition is windowed on the
    /// COMPOSITION's clock. C holds a 4 s clip at C-local 0–4; the outer
    /// layer starts on C0 and swaps to C at t=12. The host windowed the
    /// clip's decoder by the PARENT time, so from t=12 it was "past" and the
    /// clip never drew — only C's caption did.
    #[test]
    fn a_nested_clip_plays_in_a_late_swapped_composition() {
        let dir = std::env::temp_dir().join(format!("promo-nested-clip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=30:duration=4")
            .args(["-pix_fmt", "yuv420p"])
            .arg(dir.join("Resources/clip.mp4"))
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok || promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let json = r#"{"id":"R2","name":"R2","createdAt":0,"state":"recorded","minReaderVersion":50,"trimStart":0,"trimEnd":20,"videoDuration":20,"subtitles":[],
          "compositionSettings":{"canvasWidth":640,"canvasHeight":360,"backgroundColorHex":"222222","fps":30},
          "resources":[
            {"id":"clip","kind":"video","filename":"clip.mp4","displayName":"clip","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],"videoNaturalWidth":320,"videoNaturalHeight":180,"duration":4},
            {"id":"C0","kind":"composition","filename":"","displayName":"C0","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],"pixelWidth":640,"pixelHeight":360,"duration":30,
             "composition":{"canvasWidth":640,"canvasHeight":360,"layers":[
               {"id":"c0","name":"c0","sortIndex":0,"kind":"caption","isEnabled":true,"startTime":0,"duration":30,"captionText":"C0","captionStyle":{"fontSize":40,"placement":{"anchor":"topLeft","offset":[40,40]},"backgroundOpacity":0},"keyframes":[]}]}},
            {"id":"C","kind":"composition","filename":"","displayName":"C","addedAt":0,"imageCuts":[],"disabledAudioTrackIndices":[],"pixelWidth":640,"pixelHeight":360,"duration":8,
             "composition":{"canvasWidth":640,"canvasHeight":360,"layers":[
               {"id":"nclip","name":"clip","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":4,"resourceID":"clip",
                "keyframes":[{"id":"kc","time":0,"placement":{"height":300,"anchor":"topLeft","offset":[20,30]}}]},
               {"id":"lbl","name":"lbl","sortIndex":1,"kind":"caption","isEnabled":true,"startTime":0,"duration":8,"captionText":"C local","captionStyle":{"fontSize":40,"placement":{"anchor":"topLeft","offset":[40,300]},"backgroundOpacity":0},"keyframes":[]}]}}],
          "layers":[{"id":"show","name":"show","sortIndex":0,"kind":"video","isEnabled":true,"startTime":0,"duration":16,"resourceID":"C0",
            "keyframes":[{"id":"k0","time":0,"placement":{"height":360,"anchor":"topLeft","offset":[0,0]}},
                         {"id":"k1","time":12,"resourceID":"C","sourceTime":0}]}]}"#;
        std::fs::write(dir.join("metadata.json"), json).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 640, 360).expect("renderer");
        // testsrc2 is saturated colour; everything else here is grey/white.
        let colourful = |frame: &[u8]| {
            frame
                .chunks_exact(4)
                .filter(|p| {
                    let (lo, hi) = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
                    hi as i32 - lo as i32 > 80
                })
                .count()
        };
        let before = renderer.frame_bgra(2.0).expect("frame");
        assert_eq!(colourful(&before), 0, "C0 shows no clip");
        let mut shown = Vec::new();
        for t in [13.0, 14.0, 15.5] {
            let frame = renderer.frame_bgra(t).expect("frame");
            let n = colourful(&frame);
            assert!(
                n > 20_000,
                "t={t}: C-local {} — the nested clip draws ({n} colourful px)",
                t - 12.0
            );
            shown.push(frame);
        }
        assert_ne!(
            shown[0], shown[2],
            "the clip plays: C-local 1 and 3.5 differ"
        );
        renderer.frame_bgra(18.0).expect("frame");
        assert_eq!(
            renderer.open_decoders(),
            0,
            "once nothing asks for it, the nested clip's decoder closes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Decoders must follow the playhead, not the composition.
    ///
    /// Each open decoder is a live ffmpeg process. Holding one per clip for
    /// the whole render is fine for five clips and a scaling cliff at fifty,
    /// so a clip's decoder opens when its window arrives and closes once it
    /// has passed.
    #[test]
    fn decoders_open_and_close_with_the_playhead() {
        let dir = std::env::temp_dir().join("promo-cli-lifetime");
        let _ = std::fs::remove_dir_all(&dir);
        let Some(project) = three_clip_project(&dir) else {
            eprintln!("ffmpeg unavailable; skipping");
            return;
        };
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let mut renderer = Renderer::new(&project, 160, 120).expect("renderer");
        assert_eq!(
            renderer.open_decoders(),
            0,
            "nothing is open before the first frame"
        );

        renderer.frame_bgra(0.5).expect("first clip");
        assert_eq!(renderer.open_decoders(), 1, "only the clip on screen");

        renderer.frame_bgra(5.0).expect("third clip");
        assert_eq!(
            renderer.open_decoders(),
            1,
            "the earlier clips' decoders were closed, not accumulated"
        );
    }

    /// A finish on a binding (rung 32) changes the shading: the same grey
    /// cube reads differently as chrome than as the file's own half-metal
    /// — and the object form with a colour alone renders exactly as the
    /// bare colour string does.
    #[test]
    fn a_finish_on_a_binding_changes_the_shading() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-finish-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("grey.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.7, 0.7, 0.7, 1.0]),
        )
        .unwrap();
        let doc = |materials: &str| {
            format!(
                r#"{{"id":"P","name":"Finish","createdAt":0,"state":"recorded","minReaderVersion":32,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[
                  {{"id":"M","kind":"model","filename":"grey.glb","displayName":"Grey","addedAt":0,
                    "materials":{materials}}}],
                "layers":[{{"id":"L","name":"grey","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"M",
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":25,"pitch":20,"distance":3.0}},"transitionDuration":0}}]}}]}}"#
            )
        };
        let render = |json: &str| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(0.5).expect("frame");
            // The middle of the frame: on the cube, whatever faces show.
            (100..220)
                .flat_map(|y| (100..220).map(move |x| (x, y)))
                .flat_map(|(x, y)| frame[(y * 320 + x) * 4..(y * 320 + x) * 4 + 3].to_vec())
                .collect()
        };
        let bare = render(&doc(r#"{"Body":"B0B0B0"}"#));
        let object = render(&doc(r#"{"Body":{"colorHex":"B0B0B0"}}"#));
        assert_eq!(
            bare, object,
            "the object form with a colour alone is the bare colour"
        );
        let chrome = render(&doc(
            r#"{"Body":{"colorHex":"B0B0B0","metallic":1,"roughness":0.1}}"#,
        ));
        let matte = render(&doc(
            r#"{"Body":{"colorHex":"B0B0B0","metallic":0,"roughness":1}}"#,
        ));
        let differ = |a: &[u8], b: &[u8]| -> usize {
            a.iter()
                .zip(b)
                .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12)
                .count()
        };
        assert!(
            differ(&chrome, &bare) > bare.len() / 5,
            "chrome shades differently from the file's finish: {} of {}",
            differ(&chrome, &bare),
            bare.len()
        );
        assert!(
            differ(&chrome, &matte) > bare.len() / 5,
            "chrome and matte differ: {} of {}",
            differ(&chrome, &matte),
            bare.len()
        );

        // The WORDS (rung 44), under the studio so a mirror has light
        // boxes to show and a grain has them to smear: each one shades
        // its own way through the whole path, a number beside a word
        // overrides the word's, and thin glass over a black background
        // lets the black through.
        let studio = |materials: &str| {
            render(&doc(materials).replace(
                r#""backgroundColorHex":"000000""#,
                r#""backgroundColorHex":"000000","environment":{"preset":"studio"}"#,
            ))
        };
        let word = |finish: &str| {
            studio(&format!(
                r#"{{"Body":{{"colorHex":"B0B0B0","finish":"{finish}"}}}}"#
            ))
        };
        let lit_bare = studio(r#"{"Body":"B0B0B0"}"#);
        let chrome_word = word("chrome");
        let matte_word = word("matte");
        let brushed_word = word("brushed");
        let glass_word = word("glass");
        let gloss_word = word("gloss");
        assert!(
            differ(&chrome_word, &lit_bare) > bare.len() / 5,
            "chrome is not the file"
        );
        assert!(
            differ(&chrome_word, &matte_word) > bare.len() / 5,
            "chrome is not matte"
        );
        // On a flat cube the studio's soft boxes barely move with the
        // lobe's width, so the grain and a tuned roughness show as small
        // shifts over most of the body; the pass's own test measures the
        // shape of the highlight. Here the point is that the word and
        // the number beside it both reach the shader.
        let touched = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x != y).count();
        assert!(
            touched(&chrome_word, &brushed_word) > bare.len() / 4,
            "the grain changes the picture: {} of {}",
            touched(&chrome_word, &brushed_word),
            bare.len()
        );
        let dull = studio(r#"{"Body":{"colorHex":"B0B0B0","finish":"chrome","roughness":0.9}}"#);
        assert!(
            touched(&dull, &chrome_word) > bare.len() / 4,
            "a number beside the word tunes it: {} of {}",
            touched(&dull, &chrome_word),
            bare.len()
        );
        let brightness = |px: &[u8]| px.iter().map(|v| *v as u64).sum::<u64>();
        assert!(
            brightness(&glass_word) < brightness(&gloss_word) * 3 / 4,
            "glass lets the black behind it through: {} vs {}",
            brightness(&glass_word),
            brightness(&gloss_word)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A floor (rung 45) through the whole path: with no floor, or
    /// `none`, the frame under the cube is the background alone and the
    /// two render identically; on a `glossy` floor the cut reaches below
    /// the cube and holds a shadow and the cube's mirror image there,
    /// while the cube itself still reads as the cube.
    #[test]
    fn a_floor_shows_under_a_stage() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-floor-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = |floor: &str| {
            format!(
                r#"{{"id":"P","name":"Floor","createdAt":0,"state":"recorded","minReaderVersion":45,
                "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"1030A0",
                    "environment":{{"preset":"studio"}}}},
                "resources":[
                  {{"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
                    "recipe":{{"parts":[{{"slot":"Cube","shape":{{"box":{{"size":[0.8,0.8,0.8]}}}}}}]}},
                    "materials":{{"Cube":"E04030"}}}}],
                "layers":[{{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4{floor},
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":25,"pitch":22,"distance":3.2}},
                    "light":{{"yaw":205,"pitch":45}},"placement":{{"height":220,"anchor":"center"}},"transitionDuration":0}}],
                  "members":[
                    {{"id":"C","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"CUBE",
                     "keyframes":[{{"id":"M0","time":0,"stageOffset":[0,0],"transitionDuration":0}}]}}]}}]}}"#
            )
        };
        let render = |json: &str| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            renderer.frame_bgra(1.0).expect("frame")
        };
        let bare = render(&doc(""));
        let none = render(&doc(r#","floor":"none""#));
        let glossy = render(&doc(r#","floor":"glossy""#));
        let matte = render(&doc(r#","floor":"matte""#));
        let mirror = render(&doc(r#","floor":"mirror""#));
        if let Ok(out) = std::env::var("PROMO_FLOOR_DUMP") {
            for (name, px) in [
                ("none", &none),
                ("matte", &matte),
                ("glossy", &glossy),
                ("mirror", &mirror),
            ] {
                std::fs::write(format!("{out}/{name}.bgra"), px).unwrap();
            }
        }
        assert_eq!(bare, none, "none is no floor at all");
        // Under the cube: the rows below its base, the middle third across.
        let background = [0xA0u8, 0x30, 0x10];
        let off_background = |px: &[u8], y0: usize, y1: usize| -> usize {
            (y0..y1)
                .flat_map(|y| (110..210).map(move |x| (x, y)))
                .filter(|(x, y)| {
                    let i = (y * 320 + x) * 4;
                    (0..3).any(|k| (px[i + k] as i32 - background[k] as i32).abs() > 12)
                })
                .count()
        };
        // Where the cube's base lands: the lowest row with the cube's red.
        let base = (0..320)
            .rev()
            .find(|&y| {
                (110..210).any(|x| {
                    let i = (y * 320 + x) * 4;
                    none[i + 2] > 150 && none[i] < 100
                })
            })
            .expect("the cube is drawn");
        let (y0, y1) = ((base + 4).min(319), (base + 70).min(320));
        let under_none = off_background(&none, y0, y1);
        let under_matte = off_background(&matte, y0, y1);
        assert!(
            under_none < 50,
            "no floor: background under the cube ({under_none})"
        );
        assert!(
            under_matte > 300,
            "matte: a shadow under the cube ({under_matte} vs {under_none})"
        );
        // The mirror is COLOUR under the cube — the cube's red where a
        // matte floor only darkens the blue — clearer from glossy to mirror.
        let red_under = |px: &[u8]| -> usize {
            (y0..y1)
                .flat_map(|y| (110..210).map(move |x| (x, y)))
                .filter(|(x, y)| {
                    let i = (y * 320 + x) * 4;
                    px[i + 2] > 60 && px[i + 2] > px[i] + 20
                })
                .count()
        };
        let (red_matte, red_glossy, red_mirror) =
            (red_under(&matte), red_under(&glossy), red_under(&mirror));
        assert!(
            red_matte < 30,
            "matte: no image, only darkening ({red_matte})"
        );
        assert!(
            red_glossy > 100,
            "glossy: the cube's image below it ({red_glossy})"
        );
        assert!(
            red_mirror > red_glossy,
            "mirror: clearer still ({red_mirror} vs {red_glossy})"
        );
        // The cube's own top: same colour either way (no floor changes a body).
        let top_row = base.saturating_sub(60);
        let mean = |px: &[u8]| -> [u64; 3] {
            let mut sum = [0u64; 3];
            let mut n = 0u64;
            for y in top_row..top_row + 8 {
                for x in 150..170 {
                    let i = (y * 320 + x) * 4;
                    for k in 0..3 {
                        sum[k] += px[i + k] as u64;
                    }
                    n += 1;
                }
            }
            [sum[0] / n, sum[1] / n, sum[2] / n]
        };
        let (a, b) = (mean(&none), mean(&mirror));
        for k in 0..3 {
            assert!(
                (a[k] as i64 - b[k] as i64).abs() < 30,
                "the body is the body: {a:?} vs {b:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A picture of the world (rung 46) through the whole path: a PNG
    /// panorama, red on the left and blue on the right, named by the
    /// environment; a chrome cube mirrors it, half a turn of the world
    /// swaps the colour, and the studio preset reads differently again.
    #[test]
    fn a_picture_of_the_world_lights_a_stage() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-pano-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let (w, h) = (256u32, 128u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for _y in 0..h {
            for x in 0..w {
                let px: [u8; 4] = if x < w / 2 {
                    [230, 20, 20, 255]
                } else {
                    [20, 20, 230, 255]
                };
                rgba.extend_from_slice(&px);
            }
        }
        write_png(&dir.join("Resources").join("pano.png"), &rgba, w, h).unwrap();
        let doc = |environment: &str| {
            format!(
                r#"{{"id":"P","name":"Pano","createdAt":0,"state":"recorded","minReaderVersion":46,
                "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"202020",
                    "environment":{environment}}},
                "resources":[
                  {{"id":"PANO","kind":"image","filename":"pano.png","displayName":"Pano","addedAt":0,
                    "pixelWidth":256,"pixelHeight":128}},
                  {{"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
                    "recipe":{{"parts":[{{"slot":"Cube","shape":{{"box":{{"size":[0.8,0.8,0.8]}}}}}}]}},
                    "materials":{{"Cube":{{"colorHex":"E0E0E0","finish":"chrome"}}}}}}],
                "layers":[{{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":25,"pitch":15,"distance":3.0}},
                    "light":{{"yaw":40,"pitch":50,"intensity":0}},"placement":{{"height":220,"anchor":"center"}},"transitionDuration":0}}],
                  "members":[
                    {{"id":"C","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"CUBE",
                     "keyframes":[{{"id":"M0","time":0,"stageOffset":[0,0],"transitionDuration":0}}]}}]}}]}}"#
            )
        };
        let render = |json: &str| -> (u64, u64) {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(1.0).expect("frame");
            let (mut r, mut b) = (0u64, 0u64);
            for y in 110..210 {
                for x in 110..210 {
                    let i = (y * 320 + x) * 4;
                    b += frame[i] as u64;
                    r += frame[i + 2] as u64;
                }
            }
            (r, b)
        };
        let (r0, b0) = render(&doc(r#"{"resourceID":"PANO"}"#));
        let (r180, b180) = render(&doc(r#"{"resourceID":"PANO","rotation":180}"#));
        assert!(
            (r0 > b0 * 3 / 2) != (r180 > b180 * 3 / 2),
            "half a turn of the world swaps what the chrome mirrors: {r0}/{b0} vs {r180}/{b180}"
        );
        let (rs, bs) = render(&doc(r#"{"preset":"studio"}"#));
        assert!(
            (rs as i64 - bs as i64).abs() * 4 < (r0 as i64 - b0 as i64).abs().max(1) * 4
                || (rs as i64 - bs as i64).abs() < (r0 + b0) as i64 / 40,
            "the studio is grey where the picture is coloured: {rs}/{bs} vs {r0}/{b0}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Glass through the whole path: a `glass` sphere in front of a red
    /// box shows the box through itself — red at its centre — where a
    /// `gloss` sphere hides it.
    #[test]
    fn a_glass_body_shows_the_body_behind_it() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-glass-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = |finish: &str| {
            format!(
                r#"{{"id":"P","name":"Glass","createdAt":0,"state":"recorded","minReaderVersion":44,
                "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"202020",
                    "environment":{{"preset":"studio"}}}},
                "resources":[
                  {{"id":"BOX","kind":"model","filename":"","displayName":"Box","addedAt":0,
                    "recipe":{{"parts":[{{"slot":"Box","shape":{{"box":{{"size":[1.2,1.2,0.4]}}}}}}]}},
                    "materials":{{"Box":{{"colorHex":"E02020","finish":"matte"}}}}}},
                  {{"id":"BALL","kind":"model","filename":"","displayName":"Ball","addedAt":0,
                    "recipe":{{"parts":[{{"slot":"Ball","shape":{{"sphere":{{"radius":0.45}}}}}}]}},
                    "materials":{{"Ball":{{"colorHex":"F0F0F0","finish":"{finish}"}}}}}}],
                "layers":[{{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":5,"distance":3.4}},
                    "light":{{"yaw":40,"pitch":50}},"placement":{{"height":260,"anchor":"center"}},"transitionDuration":0}}],
                  "members":[
                    {{"id":"B","name":"Box","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"BOX",
                     "keyframes":[{{"id":"M0","time":0,"depth":-0.9,"transitionDuration":0}}]}},
                    {{"id":"G","name":"Ball","sortIndex":1,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"BALL",
                     "keyframes":[{{"id":"M1","time":0,"depth":0.5,"transitionDuration":0}}]}}]}}]}}"#
            )
        };
        let render = |json: &str| -> (u64, u64, usize) {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(1.0).expect("frame");
            // The middle of the frame: the ball's face, the box behind it.
            let (mut r, mut b, mut red) = (0u64, 0u64, 0usize);
            for y in 135..185 {
                for x in 135..185 {
                    let i = (y * 320 + x) * 4;
                    b += frame[i] as u64;
                    r += frame[i + 2] as u64;
                    if frame[i + 2] as i32 > frame[i] as i32 + 40 {
                        red += 1;
                    }
                }
            }
            (r, b, red)
        };
        let (rg, bg, red_glass) = render(&doc("glass"));
        let (_rs, _bs, red_gloss) = render(&doc("gloss"));
        assert!(
            red_glass > red_gloss + 200,
            "the box shows through the glass, not through the gloss: {red_glass} vs {red_gloss}"
        );
        assert!(rg > bg, "red through the glass: {rg} vs {bg}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A route (rung 40) through the whole path: a member flown into its
    /// keyframe along an arc is somewhere else mid-move than the same
    /// member moving straight, a camera flown along a route with its gaze
    /// on the member frames differently from the plain orbit, and the same
    /// instant renders the same twice.
    #[test]
    fn a_route_bends_a_member_and_flies_the_camera() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-route-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = |member_path: &str, camera_extra: &str| {
            format!(
                r#"{{"id":"P","name":"Route","createdAt":0,"state":"recorded","minReaderVersion":40,
                "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[
                  {{"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
                    "recipe":{{"parts":[{{"slot":"Cube","shape":{{"box":{{"size":[0.6,0.6,0.6]}}}}}}]}},
                    "materials":{{"Cube":"FF8040"}}}},
                  {{"id":"ARC","kind":"path","filename":"","displayName":"Arc","addedAt":0,
                    "route":{{"points":[[0,0,0],[1,2,0],[2,0,0]],"curve":"linear"}}}}],
                "layers":[{{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":10,"distance":5.0}},"placement":{{"height":300,"anchor":"center"}},"transitionDuration":0}},
                               {{"id":"K1","time":4,"camera":{{"yaw":120,"pitch":10,"distance":5.0{camera_extra}}},"placement":{{"height":300,"anchor":"center"}},"transitionDuration":4}}],
                  "members":[
                    {{"id":"C","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":4,"resourceID":"CUBE",
                     "keyframes":[{{"id":"M0","time":0,"stageOffset":[-1,0],"transitionDuration":0}},
                                  {{"id":"M1","time":4,"stageOffset":[1,0]{member_path},"transitionDuration":4}}]}}]}}]}}"#
            )
        };
        let render = |json: &str, t: f64| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            renderer.frame_bgra(t).expect("frame")
        };
        let differ = |a: &[u8], b: &[u8]| {
            a.iter()
                .zip(b)
                .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12)
                .count()
        };
        let straight = render(&doc("", ""), 2.0);
        let arced = render(&doc(r#","motionPath":{"pathResourceID":"ARC"}"#, ""), 2.0);
        let n = straight.len();
        assert!(
            differ(&straight, &arced) > n / 40,
            "mid-move the arced cube is elsewhere: {} of {n}",
            differ(&straight, &arced)
        );
        let again = render(&doc(r#","motionPath":{"pathResourceID":"ARC"}"#, ""), 2.0);
        assert_eq!(arced, again, "the same instant is the same frame");
        let at_end = render(&doc(r#","motionPath":{"pathResourceID":"ARC"}"#, ""), 4.0);
        let at_end_straight = render(&doc("", ""), 4.0);
        assert!(
            differ(&at_end, &at_end_straight) < n / 200,
            "at the keyframe both are where it says: {} of {n}",
            differ(&at_end, &at_end_straight)
        );
        // Both of these are FLOWN, so they share the canvas-shaped frame the
        // stage draws for a moving camera; any difference between them is
        // the gaze and the route themselves, not the frame's shape.
        // At t=1 the cube is half way from -1 to 1, so it is OFF the stage's
        // centre and the two gazes really are two different points. (At the
        // midpoint they coincide, which is how this assertion first caught
        // itself.)
        let gaze_member = render(
            &doc(
                "",
                r#","motionPath":{"pathResourceID":"ARC"},"target":{"member":"C"}"#,
            ),
            1.0,
        );
        let gaze_centre = render(
            &doc(
                "",
                r#","motionPath":{"pathResourceID":"ARC"},"target":"center""#,
            ),
            1.0,
        );
        assert!(
            // Renders are deterministic, so any real difference is signal.
            differ(&gaze_member, &gaze_centre) > n / 200,
            "looking at the cube is not looking at the stage's centre: {} of {n}",
            differ(&gaze_member, &gaze_centre)
        );
        let no_route = render(&doc("", r#","target":{"member":"C"}"#), 1.0);
        assert!(
            differ(&gaze_member, &no_route) > n / 200,
            "flying the route moves the eye, gaze held equal: {} of {n}",
            differ(&gaze_member, &no_route)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A morph (rung 39) through the whole path: a faced cube bursts into
    /// points that gather on a word. The frames at the start, mid-flight
    /// and the end differ from one another, the cloud is drawn when no
    /// body is, and the same instant renders the same twice.
    #[test]
    fn a_morph_flies_out_and_gathers_on_the_word() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-morph-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = r#"{"id":"P","name":"Morph","createdAt":0,"state":"recorded","minReaderVersion":39,
            "trimStart":0,"trimEnd":4,"videoDuration":4,"subtitles":[],
            "compositionSettings":{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000",
              "palette":[{"name":"accent","colorHex":"5B8CFF"}]},
            "resources":[
              {"id":"CUBE","kind":"model","filename":"","displayName":"Cube","addedAt":0,
               "recipe":{"parts":[{"slot":"Cube","shape":{"box":{"size":[1,1,1],"radius":0.03,"faces":true}}}]},
               "materials":{"Cube/front":"FF8040","Cube/back":"40FF80","Cube/left":"8040FF","Cube/right":"FFFF40",
                            "Cube/top":"40FFFF","Cube/bottom":"FF40FF"}},
              {"id":"WORD","kind":"model","filename":"","displayName":"Word","addedAt":0,
               "recipe":{"text":{"text":"GO","bold":true,"depth":0.3}},"materials":{"Face":"@accent"}},
              {"id":"M","kind":"particles","filename":"","displayName":"Points","addedAt":0,
               "particles":{"colors":["@accent","FFFFFF"],"seed":5,
                            "morph":{"from":"CUBE","to":"WORD","count":1500,"size":0.03,"spread":1.2}}}],
            "layers":[{"id":"S","name":"Stage","sortIndex":0,"kind":"stage","isEnabled":true,"startTime":0,"duration":4,
              "keyframes":[{"id":"K","time":0,"camera":{"yaw":25,"pitch":15,"distance":4.0},"light":{"yaw":30,"pitch":40},
                            "placement":{"height":300,"anchor":"center"},"transitionDuration":0}],
              "members":[
                {"id":"C","name":"Cube","sortIndex":0,"kind":"model","isEnabled":true,"startTime":0,"duration":1,"resourceID":"CUBE","keyframes":[]},
                {"id":"W","name":"Word","sortIndex":1,"kind":"model","isEnabled":true,"startTime":3,"duration":1,"resourceID":"WORD","keyframes":[]},
                {"id":"P","name":"Points","sortIndex":2,"kind":"drawing","isEnabled":true,"startTime":0,"duration":4,"resourceID":"M",
                 "keyframes":[{"id":"P0","time":0,"progress":0,"transitionDuration":0},
                              {"id":"P1","time":4,"progress":1,"transitionDuration":4}]}]}]}"#;
        std::fs::write(dir.join("metadata.json"), doc).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let mut frame = |t: f64| renderer.frame_bgra(t).expect("frame");
        let (start, flight, end) = (frame(0.5), frame(2.0), frame(3.5));
        let again = frame(2.0);
        assert_eq!(flight, again, "the same instant is the same cloud");
        let lit = |f: &[u8]| {
            f.chunks_exact(4)
                .filter(|px| px[0] > 8 || px[1] > 8 || px[2] > 8)
                .count()
        };
        assert!(
            lit(&flight) > 300,
            "mid-flight the cloud is drawn with no body on stage: {} lit",
            lit(&flight)
        );
        let differ = |a: &[u8], b: &[u8]| {
            a.iter()
                .zip(b)
                .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12)
                .count()
        };
        let n = start.len();
        assert!(
            differ(&start, &flight) > n / 30,
            "start and flight differ: {} of {n}",
            differ(&start, &flight)
        );
        assert!(
            differ(&flight, &end) > n / 30,
            "flight and end differ: {} of {n}",
            differ(&flight, &end)
        );
        assert!(
            differ(&start, &end) > n / 30,
            "start and end differ: {} of {n}",
            differ(&start, &end)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A picture WORN by a slot (rung 38) takes the light through the
    /// whole path — project, engine, pass: the same label bound to a
    /// cube reads the same under a frontal and a grazing key light as a
    /// screen, and darker under the grazing one once worn.
    #[test]
    fn a_worn_picture_takes_the_light() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-worn-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("grey.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.7, 0.7, 0.7, 1.0]),
        )
        .unwrap();
        let mut label = image::RgbaImage::new(8, 8);
        for px in label.pixels_mut() {
            *px = image::Rgba([170, 120, 60, 255]);
        }
        label.save(dir.join("Resources").join("label.png")).unwrap();
        let doc = |binding: &str, light_yaw: f64| {
            format!(
                r#"{{"id":"P","name":"Worn","createdAt":0,"state":"recorded","minReaderVersion":38,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"}},
                "resources":[
                  {{"id":"S","kind":"image","filename":"label.png","displayName":"Label","addedAt":0,
                    "pixelWidth":8,"pixelHeight":8}},
                  {{"id":"M","kind":"model","filename":"grey.glb","displayName":"Grey","addedAt":0,
                    "materials":{{"Body":{binding}}}}}],
                "layers":[{{"id":"L","name":"grey","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"M",
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":0,"distance":3.0}},
                    "light":{{"yaw":{light_yaw},"pitch":15}},"transitionDuration":0}}]}}]}}"#
            )
        };
        let mean = |json: &str| -> u32 {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(0.5).expect("frame");
            let (mut sum, mut count) = (0u32, 0u32);
            for y in 120..200 {
                for x in 120..200 {
                    let i = (y * 320 + x) * 4;
                    sum += frame[i] as u32 + frame[i + 1] as u32 + frame[i + 2] as u32;
                    count += 3;
                }
            }
            sum / count
        };
        let screen = r#"{"resourceID":"S"}"#;
        let (front, grazing) = (mean(&doc(screen, 0.0)), mean(&doc(screen, 85.0)));
        assert!(
            (front as i32 - grazing as i32).abs() < 3,
            "a screen ignores the light: frontal {front}, grazing {grazing}"
        );
        let worn = r#"{"resourceID":"S","mode":"surface","roughness":0.6}"#;
        let (front, grazing) = (mean(&doc(worn, 0.0)), mean(&doc(worn, 85.0)));
        assert!(
            front as i32 - grazing as i32 > 20,
            "a worn picture is lit: frontal {front}, grazing {grazing}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stage as one layer (rung 33) draws exactly what its flat form
    /// draws: the same two cubes across a stage, once as members sharing a
    /// stage name with the first carrying the camera and placement, once
    /// as a stage layer holding both — pixel for pixel.
    #[test]
    fn a_stage_layer_renders_as_its_flat_form() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-stagelayer-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        std::fs::write(
            dir.join("Resources").join("red.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.9, 0.1, 0.1, 1.0]),
        )
        .unwrap();
        std::fs::write(
            dir.join("Resources").join("blue.glb"),
            promo_engine::model::sample_cube_glb_with(0.5, "Body", [0.1, 0.1, 0.9, 1.0]),
        )
        .unwrap();
        let head = r#"{"id":"P","name":"Across","createdAt":0,"state":"recorded",
            "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
            "compositionSettings":{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"},
            "resources":[
              {"id":"R","kind":"model","filename":"red.glb","displayName":"Red","addedAt":0},
              {"id":"B","kind":"model","filename":"blue.glb","displayName":"Blue","addedAt":0,"materials":{"Body":"10E040"}}],"#;
        let flat = format!(
            r#"{head}"minReaderVersion":31,"layers":[
              {{"id":"L1","name":"red","sortIndex":0,"kind":"model","isEnabled":true,"stage":"s",
                "startTime":0,"duration":2,"resourceID":"R",
                "keyframes":[{{"id":"K1","time":0,"camera":{{"yaw":0,"pitch":0,"distance":3.0}},"stageOffset":[1.6,0],
                  "placement":{{"width":300,"anchor":"center"}},"transitionDuration":0}}]}},
              {{"id":"L2","name":"green","sortIndex":1,"kind":"model","isEnabled":true,"stage":"s",
                "startTime":0,"duration":2,"resourceID":"B",
                "keyframes":[{{"id":"K2","time":0,"stageOffset":[-1.6,0],"transitionDuration":0}}]}}]}}"#
        );
        let nested = format!(
            r#"{head}"minReaderVersion":33,"layers":[
              {{"id":"S","name":"bench","sortIndex":0,"kind":"stage","isEnabled":true,
                "startTime":0,"duration":2,
                "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":0,"pitch":0,"distance":3.0}},
                  "placement":{{"width":300,"anchor":"center"}},"transitionDuration":0}}],
                "members":[
                  {{"id":"L1","name":"red","sortIndex":0,"kind":"model","isEnabled":true,
                    "startTime":0,"duration":2,"resourceID":"R",
                    "keyframes":[{{"id":"K1","time":0,"stageOffset":[1.6,0],"transitionDuration":0}}]}},
                  {{"id":"L2","name":"green","sortIndex":1,"kind":"model","isEnabled":true,
                    "startTime":0,"duration":2,"resourceID":"B",
                    "keyframes":[{{"id":"K2","time":0,"stageOffset":[-1.6,0],"transitionDuration":0}}]}}]}}]}}"#
        );
        let render = |json: &str| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            renderer.frame_bgra(0.5).expect("frame")
        };
        let a = render(&flat);
        let b = render(&nested);
        let strip = |frame: &[u8], x0: usize, x1: usize| -> (u64, u64) {
            let (mut r, mut g, mut n) = (0u64, 0u64, 0u64);
            for y in 120..200 {
                for x in x0..x1 {
                    let i = (y * 320 + x) * 4;
                    r += frame[i + 2] as u64;
                    g += frame[i + 1] as u64;
                    n += 1;
                }
            }
            (r / n, g / n)
        };
        let (r, _) = strip(&b, 220, 300);
        let (_, g) = strip(&b, 20, 100);
        assert!(
            r > 60 && g > 60,
            "the stage layer draws both cubes: r {r} g {g}"
        );
        let differing = a
            .iter()
            .zip(&b)
            .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 2)
            .count();
        assert_eq!(
            differing, 0,
            "the stage layer is its flat form, pixel for pixel"
        );
        // And the LIFT of the flat document — what the app and promo_apply
        // write back — draws the same picture again.
        let lifted = promo_model::ProjectMetadata::from_json(&flat)
            .expect("flat")
            .lifted();
        assert_eq!(
            lifted.layers.as_deref().unwrap().len(),
            1,
            "one stage layer stands for the two members"
        );
        let c = render(&lifted.to_json().expect("encode"));
        let differing = a
            .iter()
            .zip(&c)
            .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 2)
            .count();
        assert_eq!(
            differing, 0,
            "the lifted document is the flat one, pixel for pixel"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A scene environment (rung 35) is what a metal mirrors: the same
    /// chrome cube reads brighter and differently under the studio than
    /// under the synthetic sky, and turning the environment turns the
    /// reflection.
    #[test]
    fn a_scene_environment_lights_a_metal() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-env-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        // A sphere: its reflections sweep every direction, so a turned
        // environment must show — a cube's flat faces each mirror one
        // direction and can land on the same radiance twice.
        std::fs::write(
            dir.join("Resources").join("grey.glb"),
            promo_engine::model::shape_glb(promo_engine::model::ShapeKind::Sphere),
        )
        .unwrap();
        let doc = |environment: &str| {
            format!(
                r#"{{"id":"P","name":"Env","createdAt":0,"state":"recorded","minReaderVersion":35,
                "trimStart":0,"trimEnd":2,"videoDuration":2,"subtitles":[],
                "compositionSettings":{{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"{environment}}},
                "resources":[
                  {{"id":"M","kind":"model","filename":"grey.glb","displayName":"Grey","addedAt":0,
                    "materials":{{"Body":{{"colorHex":"C8C8C8","metallic":1,"roughness":0.1}}}}}}],
                "layers":[{{"id":"L","name":"grey","sortIndex":0,"kind":"model","isEnabled":true,
                  "startTime":0,"duration":2,"resourceID":"M",
                  "keyframes":[{{"id":"K0","time":0,"camera":{{"yaw":25,"pitch":20,"distance":3.0}},"transitionDuration":0}}]}}]}}"#
            )
        };
        let render = |json: &str| -> Vec<u8> {
            std::fs::write(dir.join("metadata.json"), json).unwrap();
            let project = crate::project::Project::open(&dir).expect("project");
            let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
            let frame = renderer.frame_bgra(0.5).expect("frame");
            (100..220)
                .flat_map(|y| (100..220).map(move |x| (x, y)))
                .flat_map(|(x, y)| frame[(y * 320 + x) * 4..(y * 320 + x) * 4 + 3].to_vec())
                .collect()
        };
        let plain = render(&doc(""));
        let studio = render(&doc(r#","environment":{"preset":"studio"}"#));
        let turned = render(&doc(r#","environment":{"preset":"studio","rotation":180}"#));
        let mean = |a: &[u8]| a.iter().map(|v| *v as u64).sum::<u64>() / a.len() as u64;
        let differ = |a: &[u8], b: &[u8]| -> usize {
            a.iter()
                .zip(b)
                .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12)
                .count()
        };
        assert!(
            differ(&studio, &plain) > plain.len() / 5,
            "the studio changes a chrome cube: {} of {}",
            differ(&studio, &plain),
            plain.len()
        );
        assert!(
            mean(&studio) > mean(&plain),
            "the studio is brighter than the synthetic sky: {} vs {}",
            mean(&studio),
            mean(&plain)
        );
        assert!(
            differ(&turned, &studio) > plain.len() / 20,
            "turning the environment turns the reflection: {} of {}",
            differ(&turned, &studio),
            plain.len()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A particle system (rung 36) draws through a drawing layer: a
    /// confetti burst puts colour on a black canvas, the same instant
    /// renders the same bytes twice, and a later instant differs.
    #[test]
    fn a_particle_burst_draws_and_is_deterministic() {
        if promo_gpu::gpu_for_test().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("promo-particles-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Resources")).unwrap();
        let doc = r#"{"id":"P","name":"Confetti","createdAt":0,"state":"recorded","minReaderVersion":36,
            "trimStart":0,"trimEnd":3,"videoDuration":3,"subtitles":[],
            "compositionSettings":{"canvasWidth":320,"canvasHeight":320,"backgroundColorHex":"000000"},
            "resources":[{"id":"C","kind":"particles","filename":"","displayName":"Confetti","addedAt":0,
              "particles":{"burst":200,"rate":0,"anchor":[0.5,0.6],"speed":[0.6,1.0],"spread":60,
                           "size":[0.03,0.05],"life":[2,3],"colors":["FF4040","40FF40","4080FF"],"shape":"square"}}],
            "layers":[{"id":"L","name":"confetti","sortIndex":0,"kind":"drawing","isEnabled":true,
              "startTime":0,"duration":3,"resourceID":"C","keyframes":[]}]}"#;
        std::fs::write(dir.join("metadata.json"), doc).unwrap();
        let project = crate::project::Project::open(&dir).expect("project");
        let mut renderer = Renderer::new(&project, 320, 320).expect("renderer");
        let lit = |frame: &[u8]| {
            frame
                .chunks(4)
                .filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 60)
                .count()
        };
        let a = renderer.frame_bgra(0.4).expect("frame");
        let b = renderer.frame_bgra(0.4).expect("frame");
        let c = renderer.frame_bgra(1.2).expect("frame");
        assert!(
            lit(&a) > 200,
            "confetti lights the canvas: {} pixels",
            lit(&a)
        );
        assert_eq!(a, b, "the same instant is the same picture");
        let differ = a
            .iter()
            .zip(&c)
            .filter(|(x, y)| (**x as i32 - **y as i32).abs() > 12)
            .count();
        assert!(differ > 200, "a later instant differs: {differ}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
