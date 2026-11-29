//! The core's own audio stages, after a resource's compressor and EQ: each
//! `deesser`, then `normalize`'s static gain, then a `limiter` last —
//! plain arithmetic on the samples, so the apps' stems and the headless
//! mix carry the same samples (the compressor and EQ are the host's,
//! ffmpeg or AVAudioEngine, within 1 LU of each other).
//!
//! Everything streams: a [`Finisher`] is fed the chain's output in pieces,
//! once per pass it asks for, and holds only filter state and a few
//! milliseconds of lookahead — an hour of narration is never in memory.
//! A normalize measures first (one pass), and with a limiter after its
//! gain measures again through the limiter and corrects once (issue #34:
//! the limiter is what lets a peaky take reach its target at all).

use crate::loudness::{self, LoudnessMeter, NormalizePlan, MAX_GAIN_DB};
use promo_model::{AudioEffect, AudioEffectKind};
use std::collections::VecDeque;

/// Does this chain have a stage the core runs?
pub fn has_core_stages(effects: &[AudioEffect]) -> bool {
    effects.iter().any(|e| {
        matches!(
            e.kind,
            AudioEffectKind::Normalize | AudioEffectKind::DeEsser | AudioEffectKind::Limiter
        )
    })
}

#[derive(Clone, Copy)]
struct Coefficients {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

#[derive(Clone, Copy, Default)]
struct State {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}

impl State {
    fn step(&mut self, c: &Coefficients, x: f64) -> f64 {
        let y = c.b0 * x + c.b1 * self.x1 + c.b2 * self.x2 - c.a1 * self.y1 - c.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// RBJ band-pass with 0 dB peak gain at `hz`, `octaves` wide.
fn band_pass(hz: f64, octaves: f64, rate: f64) -> Coefficients {
    let w0 = 2.0 * std::f64::consts::PI * hz / rate;
    let alpha = w0.sin() * ((2f64.ln() / 2.0) * octaves * w0 / w0.sin()).sinh();
    let a0 = 1.0 + alpha;
    Coefficients {
        b0: alpha / a0,
        b1: 0.0,
        b2: -alpha / a0,
        a1: -2.0 * w0.cos() / a0,
        a2: (1.0 - alpha) / a0,
    }
}

/// A one-pole smoothing factor for a time constant of `ms`.
fn coefficient(ms: f64, rate: f64) -> f64 {
    1.0 - (-1.0 / (ms.max(0.01) / 1000.0 * rate)).exp()
}

/// A dynamic de-esser: the band around `frequencyHz` is measured, and
/// only while it is over the threshold only that band is turned down —
/// `x − (1 − g)·band(x)`, which is `x` exactly when nothing is over. A
/// static EQ cut would dull every vowel; this touches the /s/ alone.
pub struct DeEsser {
    channels: usize,
    filter: Coefficients,
    states: Vec<State>,
    threshold_db: f64,
    slope: f64,
    attack: f64,
    release: f64,
    envelope: f64,
}

impl DeEsser {
    pub fn new(effect: &AudioEffect, channels: usize, rate: f64) -> Self {
        let nyquist = rate / 2.0 * 0.95;
        let hz = effect
            .frequency_hz
            .unwrap_or(6500.0)
            .clamp(1000.0, nyquist.max(1000.0));
        let octaves = effect.width_octaves.unwrap_or(1.0).clamp(0.1, 4.0);
        let ratio = effect.ratio.unwrap_or(4.0).clamp(1.0, 20.0);
        Self {
            channels,
            filter: band_pass(hz, octaves, rate),
            states: vec![State::default(); channels],
            threshold_db: effect.threshold_db.unwrap_or(-28.0).clamp(-60.0, 0.0),
            slope: 1.0 - 1.0 / ratio,
            attack: coefficient(effect.attack_ms.unwrap_or(2.0).clamp(0.1, 50.0), rate),
            release: coefficient(effect.release_ms.unwrap_or(60.0).clamp(5.0, 1000.0), rate),
            envelope: 0.0,
        }
    }

    /// Processes interleaved frames in place.
    pub fn process(&mut self, samples: &mut [f32]) {
        let mut band = vec![0.0f64; self.channels];
        for frame in samples.chunks_exact_mut(self.channels) {
            let mut power = 0.0;
            for (c, value) in frame.iter().enumerate() {
                band[c] = self.states[c].step(&self.filter, *value as f64);
                power += band[c] * band[c];
            }
            power /= self.channels as f64;
            // The band's mean square, attack rising and release falling;
            // ×2 reads a sine's peak level, as a meter shows it.
            let k = if power > self.envelope {
                self.attack
            } else {
                self.release
            };
            self.envelope += k * (power - self.envelope);
            let level_db = 10.0 * (2.0 * self.envelope + 1e-20).log10();
            let over = level_db - self.threshold_db;
            if over > 0.0 {
                let keep = 10f64.powf(-over * self.slope / 20.0);
                for (c, value) in frame.iter_mut().enumerate() {
                    *value = (*value as f64 - (1.0 - keep) * band[c]) as f32;
                }
            }
        }
    }
}

/// A lookahead peak limiter: no sample leaves above `ceilingDb`. The gain
/// a frame needs is held over the lookahead and averaged over it, so the
/// gain is already down when the peak arrives and never steps; it comes
/// back at `releaseMs`. The output lags the input by the lookahead, which
/// [`Limiter::flush`] gives back — the stream keeps its length and timing.
pub struct Limiter {
    channels: usize,
    ceiling: f64,
    lookahead: usize,
    release: f64,
    /// Input frames not yet out, `lookahead` of them once primed.
    delay: VecDeque<f32>,
    /// (frame index, gain needed), increasing gains: the window minimum.
    window: VecDeque<(usize, f64)>,
    /// The last `lookahead` held gains and their sum.
    held: VecDeque<f64>,
    held_sum: f64,
    gain: f64,
    index: usize,
}

impl Limiter {
    pub fn new(effect: &AudioEffect, channels: usize, rate: f64) -> Self {
        let ceiling_db = effect.ceiling_db.unwrap_or(-1.0).clamp(-24.0, 0.0);
        let lookahead_ms = effect.lookahead_ms.unwrap_or(5.0).clamp(0.5, 20.0);
        let lookahead = ((lookahead_ms / 1000.0 * rate).round() as usize).max(1);
        let mut held = VecDeque::with_capacity(lookahead);
        held.extend(std::iter::repeat_n(1.0, lookahead));
        Self {
            channels,
            ceiling: 10f64.powf(ceiling_db / 20.0),
            lookahead,
            release: coefficient(effect.release_ms.unwrap_or(50.0).clamp(1.0, 2000.0), rate),
            delay: VecDeque::with_capacity((lookahead + 1) * channels),
            window: VecDeque::new(),
            held,
            held_sum: lookahead as f64,
            gain: 1.0,
            index: 0,
        }
    }

    /// Feeds interleaved frames; appends what is ready to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        for frame in samples.chunks_exact(self.channels) {
            self.step(frame, out);
        }
    }

    /// The last `lookahead` frames, so the output is as long as the input.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        let silence = vec![0.0f32; self.channels];
        let pending = self.delay.len() / self.channels;
        let mut tail = Vec::new();
        for _ in 0..self.lookahead {
            self.step(&silence, &mut tail);
        }
        out.extend_from_slice(&tail[..pending.min(tail.len() / self.channels) * self.channels]);
    }

    fn step(&mut self, frame: &[f32], out: &mut Vec<f32>) {
        let peak = frame.iter().fold(0.0f64, |p, v| p.max((*v as f64).abs()));
        let need = if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        };
        let n = self.index;
        self.index += 1;
        while self.window.back().is_some_and(|(_, g)| *g >= need) {
            self.window.pop_back();
        }
        self.window.push_back((n, need));
        // The frame `lookahead` back is now covered by its whole window.
        let Some(k) = n.checked_sub(self.lookahead) else {
            self.delay.extend(frame);
            return;
        };
        while self.window.front().is_some_and(|(i, _)| *i < k) {
            self.window.pop_front();
        }
        let held = self.window.front().map_or(1.0, |(_, g)| *g);
        self.held_sum += held - self.held.pop_front().unwrap_or(1.0);
        self.held.push_back(held);
        let average = (self.held_sum / self.lookahead as f64).min(1.0);
        self.gain = if average < self.gain {
            average
        } else {
            self.gain + (average - self.gain) * self.release
        };
        self.delay.extend(frame);
        let ceiling = self.ceiling as f32;
        for _ in 0..self.channels {
            let x = self.delay.pop_front().unwrap_or(0.0) as f64 * self.gain;
            out.push((x as f32).clamp(-ceiling, ceiling));
        }
    }
}

/// The stages in the order they run: de-essers, the gain, the limiter.
struct Stages {
    de_essers: Vec<DeEsser>,
    gain: f32,
    limiter: Option<Limiter>,
}

impl Stages {
    fn new(effects: &[AudioEffect], channels: usize, rate: f64, gain_db: f64, limit: bool) -> Self {
        Self {
            de_essers: effects
                .iter()
                .filter(|e| e.kind == AudioEffectKind::DeEsser)
                .map(|e| DeEsser::new(e, channels, rate))
                .collect(),
            gain: 10f32.powf(gain_db as f32 / 20.0),
            limiter: limit
                .then(|| effects.iter().rfind(|e| e.kind == AudioEffectKind::Limiter))
                .flatten()
                .map(|e| Limiter::new(e, channels, rate)),
        }
    }

    fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        let mut work = samples.to_vec();
        for de_esser in &mut self.de_essers {
            de_esser.process(&mut work);
        }
        if self.gain != 1.0 {
            for v in &mut work {
                *v *= self.gain;
            }
        }
        match &mut self.limiter {
            Some(limiter) => limiter.push(&work, out),
            None => out.extend_from_slice(&work),
        }
    }

    fn flush(&mut self, out: &mut Vec<f32>) {
        if let Some(limiter) = &mut self.limiter {
            limiter.flush(out);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Measuring for the normalize, before its gain.
    Dry,
    /// Measuring through the limiter, with the gain.
    Limited,
    /// Writing.
    Render,
    Done,
}

/// The core stages of one resource, run in passes over the chain's
/// output. While [`Self::measuring`], feed the whole take through
/// [`Self::push`] and close the pass with [`Self::end_pass`] (nothing
/// comes out); then once more, keeping what comes out — as long as the
/// input, frame for frame.
pub struct Finisher {
    effects: Vec<AudioEffect>,
    channels: usize,
    rate: f64,
    spans: Option<Vec<(usize, usize)>>,
    target: Option<f64>,
    limit: bool,
    phase: Phase,
    stages: Stages,
    meter: Option<LoudnessMeter>,
    frame: usize,
    gain_db: f64,
    plan: Option<NormalizePlan>,
    limited_passes: usize,
}

/// How many times a normalize measures through its limiter at most.
const MAX_LIMITED_PASSES: usize = 4;

impl Finisher {
    /// None when the chain has no core stage. `spans` are the frames a
    /// normalize measures (what the layer plays); None measures all.
    pub fn new(
        effects: &[AudioEffect],
        channels: usize,
        rate: f64,
        spans: Option<Vec<(usize, usize)>>,
    ) -> Option<Self> {
        if channels == 0 || !has_core_stages(effects) || !(rate.is_finite() && rate >= 1000.0) {
            return None;
        }
        let target = loudness::normalize_target(effects);
        let limit = effects.iter().any(|e| e.kind == AudioEffectKind::Limiter);
        let phase = if target.is_some() {
            Phase::Dry
        } else {
            Phase::Render
        };
        Some(Self {
            effects: effects.to_vec(),
            channels,
            rate,
            spans,
            target,
            limit,
            phase,
            stages: Stages::new(effects, channels, rate, 0.0, phase == Phase::Render),
            meter: (phase == Phase::Dry)
                .then(|| LoudnessMeter::new(channels, rate))
                .flatten(),
            frame: 0,
            gain_db: 0.0,
            plan: None,
            limited_passes: 0,
        })
    }

    /// Is this pass a measuring one (its output is not kept)?
    pub fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Dry | Phase::Limited)
    }

    /// The normalize's plan, once it is made (after the first pass).
    pub fn plan(&self) -> Option<NormalizePlan> {
        self.plan
    }

    /// Feeds interleaved samples of this pass; a rendering pass appends
    /// its output to `out`, a measuring one appends nothing.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        if self.phase == Phase::Done {
            return;
        }
        if self.measuring() {
            let mut produced = Vec::with_capacity(samples.len());
            self.stages.push(samples, &mut produced);
            self.measure(&produced);
        } else {
            self.stages.push(samples, out);
        }
    }

    /// Closes this pass: a rendering pass appends its last frames; a
    /// measuring one plans the next.
    pub fn end_pass(&mut self, out: &mut Vec<f32>) {
        match self.phase {
            Phase::Done => {}
            Phase::Render => {
                self.stages.flush(out);
                self.phase = Phase::Done;
            }
            Phase::Dry | Phase::Limited => {
                let mut produced = Vec::new();
                self.stages.flush(&mut produced);
                self.measure(&produced);
                let meter = self.meter.take();
                let target = self.target.unwrap_or(loudness::DEFAULT_TARGET_LUFS);
                if self.phase == Phase::Dry {
                    let mut plan = meter.map(|m| m.plan(target));
                    if self.limit {
                        // The limiter holds the peaks: the gain is what
                        // the loudness asks, not what the peaks allow.
                        if let Some(p) = plan.as_mut() {
                            if let Some(measured) = p.measured_lufs {
                                p.gain_db = (target - measured).clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
                                p.held_by_peaks = false;
                            }
                        }
                    }
                    self.gain_db = plan.map_or(0.0, |p| p.gain_db);
                    self.plan = plan;
                    let measure_again =
                        self.limit && self.plan.is_some_and(|p| p.measured_lufs.is_some());
                    self.next(if measure_again {
                        Phase::Limited
                    } else {
                        Phase::Render
                    });
                } else {
                    // Through the limiter: what it shaved is made up and
                    // measured again, until the take lands within 0.3 LU
                    // (a limiter's loss grows with the push, so one
                    // correction is not enough on a peaky take).
                    let limited = meter.and_then(|m| m.integrated_lufs());
                    self.limited_passes += 1;
                    let mut again = false;
                    if let (Some(plan), Some(limited)) = (self.plan.as_mut(), limited) {
                        plan.limited_lufs = Some(limited);
                        let short = target - limited;
                        let room = MAX_GAIN_DB - self.gain_db;
                        if short.abs() > 0.3
                            && self.limited_passes < MAX_LIMITED_PASSES
                            && room > 0.05
                        {
                            self.gain_db += short.clamp(-6.0, 6.0).min(room);
                            plan.gain_db = self.gain_db;
                            again = true;
                        }
                    }
                    self.next(if again { Phase::Limited } else { Phase::Render });
                }
            }
        }
    }

    fn next(&mut self, phase: Phase) {
        self.phase = phase;
        self.frame = 0;
        self.stages = Stages::new(
            &self.effects,
            self.channels,
            self.rate,
            self.gain_db,
            phase != Phase::Dry,
        );
        self.meter = (phase == Phase::Limited)
            .then(|| LoudnessMeter::new(self.channels, self.rate))
            .flatten();
    }

    /// Feeds the meter the frames of `produced` that fall in the spans.
    fn measure(&mut self, produced: &[f32]) {
        let frames = produced.len() / self.channels;
        let first = self.frame;
        self.frame += frames;
        let Some(meter) = self.meter.as_mut() else {
            return;
        };
        match &self.spans {
            None => meter.push(produced),
            Some(spans) => {
                for &(from, to) in spans {
                    let a = from.max(first).min(first + frames) - first;
                    let b = to.max(first).min(first + frames) - first;
                    if b > a {
                        meter.push(&produced[a * self.channels..b * self.channels]);
                    }
                }
            }
        }
    }

    /// Every pass over one in-memory take: what the stages make of it.
    pub fn run(mut self, samples: &[f32]) -> (Vec<f32>, Option<NormalizePlan>) {
        let mut sink = Vec::new();
        while self.measuring() {
            self.push(samples, &mut sink);
            self.end_pass(&mut sink);
        }
        let mut out = Vec::with_capacity(samples.len());
        self.push(samples, &mut out);
        self.end_pass(&mut out);
        (out, self.plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 48_000.0;

    fn sine(hz: f64, amplitude: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE) as usize)
            .flat_map(|i| {
                let v =
                    (amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / RATE).sin()) as f32;
                [v, v]
            })
            .collect()
    }

    fn peak(samples: &[f32]) -> f64 {
        samples.iter().fold(0.0f64, |p, v| p.max((*v as f64).abs()))
    }

    fn rms_db(samples: &[f32]) -> f64 {
        let e: f64 =
            samples.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / samples.len() as f64;
        10.0 * e.log10()
    }

    fn effect(kind: AudioEffectKind, edit: impl FnOnce(&mut AudioEffect)) -> AudioEffect {
        let mut e = AudioEffect::of(kind);
        edit(&mut e);
        e
    }

    /// Nothing comes out above the ceiling, the output is as long as the
    /// input and in time with it, and a signal under the ceiling passes
    /// untouched.
    #[test]
    fn the_limiter_holds_its_ceiling_and_keeps_time() {
        let limiter = effect(AudioEffectKind::Limiter, |e| e.ceiling_db = Some(-6.0));
        let mut take = sine(220.0, 0.2, 1.0);
        // A burst at 0.5 s, well over the ceiling.
        for v in &mut take[48_000..48_000 + 2 * 480] {
            *v *= 4.5;
        }
        let (out, _) = Finisher::new(std::slice::from_ref(&limiter), 2, RATE, None)
            .unwrap()
            .run(&take);
        assert_eq!(out.len(), take.len());
        assert!(
            peak(&out) <= 10f64.powf(-6.0 / 20.0) + 1e-6,
            "{}",
            peak(&out)
        );
        // Far from the burst: unchanged, sample for sample, in time.
        for i in (2000..20_000).step_by(997) {
            assert!(
                (out[i] - take[i]).abs() < 1e-6,
                "frame {i}: {} vs {}",
                out[i],
                take[i]
            );
        }
        // Fed in odd pieces it is the same stream.
        let mut f = Finisher::new(&[limiter], 2, RATE, None).unwrap();
        let mut pieces = Vec::new();
        for chunk in take.chunks(2 * 777) {
            f.push(chunk, &mut pieces);
        }
        f.end_pass(&mut pieces);
        assert_eq!(pieces, out);
    }

    /// The de-esser turns down a loud band at its frequency and leaves a
    /// tone far below it alone.
    #[test]
    fn the_de_esser_touches_only_its_band() {
        let de_esser = effect(AudioEffectKind::DeEsser, |e| {
            e.frequency_hz = Some(6500.0);
            e.threshold_db = Some(-30.0);
            e.ratio = Some(6.0);
        });
        let hiss = sine(6500.0, 0.5, 0.5);
        let (out, _) = Finisher::new(std::slice::from_ref(&de_esser), 2, RATE, None)
            .unwrap()
            .run(&hiss);
        let cut = rms_db(&hiss[4800..]) - rms_db(&out[4800..]);
        assert!(cut > 10.0, "the sibilant band came down {cut:.1} dB");
        let vowel = sine(300.0, 0.5, 0.5);
        let (out, _) = Finisher::new(&[de_esser], 2, RATE, None)
            .unwrap()
            .run(&vowel);
        let cut = rms_db(&vowel[4800..]) - rms_db(&out[4800..]);
        assert!(cut.abs() < 0.3, "a vowel moved {cut:.2} dB");
    }

    /// Issue #34: a peaky take normalize alone leaves short reaches its
    /// target with a limiter after it, and stays under the ceiling.
    #[test]
    fn a_limiter_lets_normalize_reach_a_peaky_take() {
        // Quiet speech-like tone with sharp clicks to 0.9.
        let mut take = sine(200.0, 0.02, 4.0);
        for k in 0..40 {
            let at = 2 * (k * 4_800 + 100);
            take[at] = 0.9;
            take[at + 1] = 0.9;
        }
        let normalize = effect(AudioEffectKind::Normalize, |e| e.target_lufs = Some(-16.0));
        let alone = Finisher::new(std::slice::from_ref(&normalize), 2, RATE, None).unwrap();
        let (_, plan) = alone.run(&take);
        let plan = plan.unwrap();
        assert!(plan.held_by_peaks && plan.short_by().is_some(), "{plan:?}");

        let limiter = effect(AudioEffectKind::Limiter, |e| e.ceiling_db = Some(-1.0));
        let both = Finisher::new(&[normalize, limiter], 2, RATE, None).unwrap();
        let (out, plan) = both.run(&take);
        let plan = plan.unwrap();
        let reached = loudness::integrated_lufs(&out, 2, RATE).unwrap();
        assert!(
            (reached - -16.0).abs() < 1.0,
            "reached {reached:.2}: {plan:?}"
        );
        assert!(plan.short_by().is_none(), "{plan:?}");
        assert!(peak(&out) <= 10f64.powf(-1.0 / 20.0) + 1e-6);
    }

    #[test]
    fn a_chain_without_core_stages_has_no_finisher() {
        let eq = effect(AudioEffectKind::Eq, |e| e.frequency_hz = Some(1000.0));
        assert!(Finisher::new(&[eq], 2, RATE, None).is_none());
        assert!(Finisher::new(&[], 2, RATE, None).is_none());
    }
}
