//! Whisper's encoder and decoder (Radford et al. 2022), the Hugging Face
//! weight layout of `openai/whisper-*`, written for one job: decode a
//! window greedily, then read the decoder's cross-attention back — the
//! weights of the alignment heads are what places each word in time
//! (`align.rs`). candle's own Whisper does not expose them.

use candle_core::{DType, Device, Module, Result, Tensor};
use candle_nn::{Conv1d, Conv1dConfig, Embedding, LayerNorm, Linear, VarBuilder};
use serde::Deserialize;

/// What the weights' `config.json` says of the shape.
#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub num_mel_bins: usize,
    pub max_source_positions: usize,
    pub d_model: usize,
    pub encoder_attention_heads: usize,
    pub encoder_layers: usize,
    pub vocab_size: usize,
    pub max_target_positions: usize,
    pub decoder_attention_heads: usize,
    pub decoder_layers: usize,
}

fn layer_norm(size: usize, vb: VarBuilder) -> Result<LayerNorm> {
    Ok(LayerNorm::new(
        vb.get(size, "weight")?,
        vb.get(size, "bias")?,
        1e-5,
    ))
}

fn conv1d(cin: usize, cout: usize, stride: usize, vb: VarBuilder) -> Result<Conv1d> {
    let config = Conv1dConfig {
        padding: 1,
        stride,
        dilation: 1,
        groups: 1,
        cudnn_fwd_algo: None,
    };
    Ok(Conv1d::new(
        vb.get((cout, cin, 3), "weight")?,
        Some(vb.get(cout, "bias")?),
        config,
    ))
}

struct Attention {
    query: Linear,
    key: Linear,
    value: Linear,
    out: Linear,
    heads: usize,
}

impl Attention {
    fn load(state: usize, heads: usize, vb: VarBuilder) -> Result<Self> {
        Ok(Attention {
            query: candle_nn::linear(state, state, vb.pp("q_proj"))?,
            key: candle_nn::linear_no_bias(state, state, vb.pp("k_proj"))?,
            value: candle_nn::linear(state, state, vb.pp("v_proj"))?,
            out: candle_nn::linear(state, state, vb.pp("out_proj"))?,
            heads,
        })
    }

    /// [1, n, state] → [1, heads, n, state / heads].
    fn split(&self, x: &Tensor) -> Result<Tensor> {
        let (b, n, state) = x.dims3()?;
        x.reshape((b, n, self.heads, state / self.heads))?
            .transpose(1, 2)?
            .contiguous()
    }

    /// Keys and values of `x`, split into heads.
    fn keys_values(&self, x: &Tensor) -> Result<(Tensor, Tensor)> {
        Ok((
            self.split(&self.key.forward(x)?)?,
            self.split(&self.value.forward(x)?)?,
        ))
    }

    /// The attention of `x` over `k`/`v`: the output, and the scaled logits
    /// before the softmax ([1, heads, n, keys]) — what the alignment reads.
    fn attend(
        &self,
        x: &Tensor,
        k: &Tensor,
        v: &Tensor,
        mask: Option<&Tensor>,
    ) -> Result<(Tensor, Tensor)> {
        let (_, _, state) = x.dims3()?;
        let scale = ((state / self.heads) as f64).powf(-0.25);
        let q = (self.split(&self.query.forward(x)?)? * scale)?;
        let kt = (k.transpose(2, 3)?.contiguous()? * scale)?;
        let mut qk = q.matmul(&kt)?;
        if let Some(mask) = mask {
            qk = qk.broadcast_add(mask)?;
        }
        let w = candle_nn::ops::softmax_last_dim(&qk)?;
        let out = w.matmul(v)?.transpose(1, 2)?.flatten_from(2)?;
        Ok((self.out.forward(&out)?, qk))
    }
}

struct Block {
    attn: Attention,
    attn_ln: LayerNorm,
    cross: Option<(Attention, LayerNorm)>,
    fc1: Linear,
    fc2: Linear,
    mlp_ln: LayerNorm,
}

impl Block {
    fn load(state: usize, heads: usize, cross: bool, vb: VarBuilder) -> Result<Self> {
        let cross = if cross {
            Some((
                Attention::load(state, heads, vb.pp("encoder_attn"))?,
                layer_norm(state, vb.pp("encoder_attn_layer_norm"))?,
            ))
        } else {
            None
        };
        Ok(Block {
            attn: Attention::load(state, heads, vb.pp("self_attn"))?,
            attn_ln: layer_norm(state, vb.pp("self_attn_layer_norm"))?,
            cross,
            fc1: candle_nn::linear(state, state * 4, vb.pp("fc1"))?,
            fc2: candle_nn::linear(state * 4, state, vb.pp("fc2"))?,
            mlp_ln: layer_norm(state, vb.pp("final_layer_norm"))?,
        })
    }

    fn mlp(&self, x: &Tensor) -> Result<Tensor> {
        let h = self
            .fc2
            .forward(&self.fc1.forward(&self.mlp_ln.forward(x)?)?.gelu_erf()?)?;
        x + h
    }
}

/// The decoder's memory of one window: each layer's self-attention keys
/// and values so far, and its cross-attention keys and values over the
/// window's audio (computed once).
pub struct State {
    past: Vec<Option<(Tensor, Tensor)>>,
    cross: Vec<(Tensor, Tensor)>,
    /// How many tokens the past holds.
    pub length: usize,
}

pub struct Whisper {
    conv1: Conv1d,
    conv2: Conv1d,
    encoder_positions: Tensor,
    encoder: Vec<Block>,
    encoder_ln: LayerNorm,
    embed: Embedding,
    decoder_positions: Tensor,
    decoder: Vec<Block>,
    decoder_ln: LayerNorm,
    pub config: Config,
    device: Device,
}

impl Whisper {
    pub fn load(vb: VarBuilder, config: Config) -> Result<Self> {
        let state = config.d_model;
        let enc = vb.pp("model.encoder");
        let dec = vb.pp("model.decoder");
        let encoder = (0..config.encoder_layers)
            .map(|i| {
                Block::load(
                    state,
                    config.encoder_attention_heads,
                    false,
                    enc.pp(format!("layers.{i}")),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        let decoder = (0..config.decoder_layers)
            .map(|i| {
                Block::load(
                    state,
                    config.decoder_attention_heads,
                    true,
                    dec.pp(format!("layers.{i}")),
                )
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Whisper {
            conv1: conv1d(config.num_mel_bins, state, 1, enc.pp("conv1"))?,
            conv2: conv1d(state, state, 2, enc.pp("conv2"))?,
            encoder_positions: enc.get(
                (config.max_source_positions, state),
                "embed_positions.weight",
            )?,
            encoder,
            encoder_ln: layer_norm(state, enc.pp("layer_norm"))?,
            embed: candle_nn::embedding(config.vocab_size, state, dec.pp("embed_tokens"))?,
            decoder_positions: dec.get(
                (config.max_target_positions, state),
                "embed_positions.weight",
            )?,
            decoder,
            decoder_ln: layer_norm(state, dec.pp("layer_norm"))?,
            device: vb.device().clone(),
            config,
        })
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    /// A log-mel window, [1, mels, 3000] → the audio features [1, 1500, state].
    pub fn encode(&self, mel: &Tensor) -> Result<Tensor> {
        let x = self.conv1.forward(mel)?.gelu_erf()?;
        let x = self.conv2.forward(&x)?.gelu_erf()?;
        let x = x.transpose(1, 2)?;
        let n = x.dim(1)?;
        let mut x = x.broadcast_add(&self.encoder_positions.narrow(0, 0, n)?)?;
        for block in &self.encoder {
            let h = block.attn_ln.forward(&x)?;
            let (k, v) = block.attn.keys_values(&h)?;
            let (a, _) = block.attn.attend(&h, &k, &v, None)?;
            x = block.mlp(&(x + a)?)?;
        }
        self.encoder_ln.forward(&x)
    }

    /// A fresh decoder memory over `audio` (the encoder's output).
    pub fn state(&self, audio: &Tensor) -> Result<State> {
        let cross = self
            .decoder
            .iter()
            .map(|b| {
                b.cross
                    .as_ref()
                    .expect("decoder blocks attend")
                    .0
                    .keys_values(audio)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(State {
            past: vec![None; self.decoder.len()],
            cross,
            length: 0,
        })
    }

    fn causal(&self, n: usize, offset: usize) -> Result<Tensor> {
        let keys = offset + n;
        let mask: Vec<f32> = (0..n)
            .flat_map(|i| {
                (0..keys).map(move |j| {
                    if j > offset + i {
                        f32::NEG_INFINITY
                    } else {
                        0.0
                    }
                })
            })
            .collect();
        Tensor::from_vec(mask, (n, keys), &self.device)
    }

    /// Feeds `tokens` after what `state` holds; answers the logits after
    /// the last of them ([vocab]).
    pub fn step(&self, tokens: &[u32], state: &mut State) -> Result<Tensor> {
        let n = tokens.len();
        let offset = state.length;
        let ids = Tensor::new(tokens, &self.device)?.unsqueeze(0)?;
        let mut x = self
            .embed
            .forward(&ids)?
            .broadcast_add(&self.decoder_positions.narrow(0, offset, n)?)?;
        let mask = if n > 1 {
            Some(self.causal(n, offset)?)
        } else {
            None
        };
        for (i, block) in self.decoder.iter().enumerate() {
            let h = block.attn_ln.forward(&x)?;
            let (k, v) = block.attn.keys_values(&h)?;
            let (k, v) = match &state.past[i] {
                Some((pk, pv)) => (Tensor::cat(&[pk, &k], 2)?, Tensor::cat(&[pv, &v], 2)?),
                None => (k, v),
            };
            let (a, _) = block.attn.attend(&h, &k, &v, mask.as_ref())?;
            state.past[i] = Some((k, v));
            x = (x + a)?;
            let (cross, ln) = block.cross.as_ref().expect("decoder blocks attend");
            let (ck, cv) = &state.cross[i];
            let (c, _) = cross.attend(&ln.forward(&x)?, ck, cv, None)?;
            x = block.mlp(&(x + c)?)?;
        }
        state.length += n;
        let last = self.decoder_ln.forward(&x.narrow(1, n - 1, 1)?)?;
        let logits = last
            .squeeze(0)?
            .matmul(&self.embed.embeddings().t()?)?
            .squeeze(0)?;
        logits.to_dtype(DType::F32)
    }

    /// The whole sequence `tokens` over the audio of `state`, from scratch:
    /// each alignment head's cross-attention logits, [tokens, frames] per
    /// head, in the order `heads` names them (layer, head).
    pub fn cross_logits(
        &self,
        tokens: &[u32],
        state: &State,
        heads: &[(usize, usize)],
    ) -> Result<Vec<Tensor>> {
        let n = tokens.len();
        let ids = Tensor::new(tokens, &self.device)?.unsqueeze(0)?;
        let mut x = self
            .embed
            .forward(&ids)?
            .broadcast_add(&self.decoder_positions.narrow(0, 0, n)?)?;
        let mask = self.causal(n, 0)?;
        let mut found: Vec<Option<Tensor>> = vec![None; heads.len()];
        for (i, block) in self.decoder.iter().enumerate() {
            let h = block.attn_ln.forward(&x)?;
            let (k, v) = block.attn.keys_values(&h)?;
            let (a, _) = block.attn.attend(&h, &k, &v, Some(&mask))?;
            x = (x + a)?;
            let (cross, ln) = block.cross.as_ref().expect("decoder blocks attend");
            let (ck, cv) = &state.cross[i];
            let (c, qk) = cross.attend(&ln.forward(&x)?, ck, cv, None)?;
            for (slot, &(layer, head)) in heads.iter().enumerate() {
                if layer == i {
                    found[slot] = Some(qk.squeeze(0)?.narrow(0, head, 1)?.squeeze(0)?);
                }
            }
            if heads.iter().all(|&(layer, _)| layer <= i) {
                break;
            }
            x = block.mlp(&(x + c)?)?;
        }
        found
            .into_iter()
            .map(|t| {
                t.ok_or_else(|| {
                    candle_core::Error::Msg("an alignment head past the last layer".into())
                })
                .and_then(|t| t.to_dtype(DType::F32))
            })
            .collect()
    }
}

/// The index of the largest of `logits` where `allowed`, and its
/// probability under the softmax of all of them.
pub fn pick(logits: &[f32], allowed: &dyn Fn(usize) -> bool) -> (usize, f64) {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let total: f64 = logits.iter().map(|&l| f64::from(l - max).exp()).sum();
    let mut best = (0usize, f32::NEG_INFINITY);
    for (i, &l) in logits.iter().enumerate() {
        if allowed(i) && l > best.1 {
            best = (i, l);
        }
    }
    (best.0, f64::from(best.1 - max).exp() / total)
}

/// The probability of `id` under the softmax of `logits`.
pub fn probability(logits: &[f32], id: usize) -> f64 {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let total: f64 = logits.iter().map(|&l| f64::from(l - max).exp()).sum();
    logits
        .get(id)
        .map_or(0.0, |&l| f64::from(l - max).exp() / total)
}
