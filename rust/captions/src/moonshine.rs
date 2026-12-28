//! Moonshine (Useful Sensors, MIT licence, English) over ONNX Runtime, run on the listener's
//! own device.
//!
//! The model is the plain encoder and decoder export: `encoder_model.onnx` (16 kHz sound to
//! hidden states), `decoder_model.onnx` (hidden states and the tokens so far to the next token's
//! logits) and `tokenizer.json`. The app fetches and checks those files; this module only reads
//! them from a folder. ONNX Runtime is loaded from a library path the app gives, with its
//! telemetry turned off.
//!
//! Decoding is greedy and re-runs the decoder over the whole prefix each step. Utterances are
//! cut at 12 s, so prefixes stay short and that is cheap enough, and it works with the simplest
//! export (no key/value cache inputs to wire up).

use std::path::Path;
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use zeroize::Zeroize;

use crate::captioner::Recognizer;
use crate::vocab::Vocab;
use crate::{Error, RATE};

/// Moonshine's start-of-transcript and end-of-transcript token ids.
const START: i64 = 1;
const EOS: i64 = 2;
/// Moonshine's own cap: about six tokens a second of sound.
const TOKENS_PER_SECOND: f32 = 6.0;
/// Shorter than this and there is nothing to read.
const MIN_SAMPLES: usize = RATE as usize / 4;

static ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

fn environment(runtime: &Path) -> Result<Environment, Error> {
    ENV.get_or_init(|| {
        ort::init_from(runtime)
            .map_err(|e| format!("load ONNX Runtime: {e}"))?
            .with_name("cloche-captions")
            .with_telemetry(false)
            .build()
            .map_err(|e| format!("start ONNX Runtime: {e}"))
    })
    .clone()
    .map_err(Error)
}

fn err(what: &str) -> impl Fn(ort::Error) -> Error + '_ {
    move |e| Error(format!("{what}: {e}"))
}

pub struct Moonshine {
    encoder: Session,
    decoder: Session,
    vocab: Vocab,
    enc_audio: String,
    enc_mask: Option<String>,
    dec_ids: String,
    dec_hidden: String,
    dec_mask: Option<String>,
}

impl Moonshine {
    /// Loads ONNX Runtime from `runtime` (the onnxruntime library) and the model from `dir`.
    pub fn load(runtime: &Path, dir: &Path) -> Result<Self, Error> {
        let env = environment(runtime)?;
        let tokenizer = std::fs::read_to_string(dir.join("tokenizer.json"))
            .map_err(|e| Error(format!("read tokenizer.json: {e}")))?;
        let vocab = Vocab::from_tokenizer_json(&tokenizer)?;
        let encoder = session(&env, &dir.join("encoder_model.onnx"))?;
        let decoder = session(&env, &dir.join("decoder_model.onnx"))?;
        Self::from_sessions(encoder, decoder, vocab)
    }

    fn from_sessions(encoder: Session, decoder: Session, vocab: Vocab) -> Result<Self, Error> {
        let names = |s: &Session| {
            s.inputs()
                .iter()
                .map(|i| i.name().to_owned())
                .collect::<Vec<_>>()
        };
        let enc = names(&encoder);
        let dec = names(&decoder);
        let pick = |list: &[String], want: &[&str]| {
            list.iter().find(|n| want.contains(&n.as_str())).cloned()
        };
        let enc_audio = pick(&enc, &["input_values", "args_0", "audio"])
            .ok_or_else(|| Error("encoder has no sound input".into()))?;
        let enc_mask = pick(&enc, &["attention_mask"]);
        let dec_ids =
            pick(&dec, &["input_ids"]).ok_or_else(|| Error("decoder has no input_ids".into()))?;
        let dec_hidden = pick(&dec, &["encoder_hidden_states"])
            .ok_or_else(|| Error("decoder has no encoder_hidden_states".into()))?;
        let dec_mask = pick(&dec, &["encoder_attention_mask"]);
        if dec.iter().any(|n| n.starts_with("past_key_values")) {
            return Err(Error(
                "this is the cached decoder export; use decoder_model.onnx without past_key_values"
                    .into(),
            ));
        }
        Ok(Self {
            encoder,
            decoder,
            vocab,
            enc_audio,
            enc_mask,
            dec_ids,
            dec_hidden,
            dec_mask,
        })
    }
}

fn session(env: &Environment, path: &Path) -> Result<Session, Error> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("model");
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 4);
    Session::builder(env)
        .map_err(err(name))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|e| Error(format!("{name}: {e}")))?
        .with_intra_threads(threads)
        .map_err(|e| Error(format!("{name}: {e}")))?
        .commit_from_file(path)
        .map_err(err(name))
}

impl Recognizer for Moonshine {
    fn transcribe(&mut self, pcm: &[f32]) -> Result<String, Error> {
        if pcm.len() < MIN_SAMPLES {
            return Ok(String::new());
        }
        let n = pcm.len();

        // Encoder.
        let mut audio = pcm.to_vec();
        let audio_tensor =
            Tensor::from_array(([1usize, n], audio.clone())).map_err(err("sound"))?;
        audio.zeroize();
        let mut enc_inputs = vec![(self.enc_audio.clone(), audio_tensor.upcast())];
        if let Some(mask) = &self.enc_mask {
            let ones = Tensor::from_array(([1usize, n], vec![1i64; n])).map_err(err("mask"))?;
            enc_inputs.push((mask.clone(), ones.upcast()));
        }
        let enc_out = self.encoder.run(enc_inputs).map_err(err("encoder"))?;
        let (shape, hidden) = enc_out[0]
            .try_extract_tensor::<f32>()
            .map_err(err("encoder output"))?;
        let dims: Vec<usize> = shape.iter().map(|&d| d.max(0) as usize).collect();
        if dims.len() != 3 || dims[0] != 1 {
            return Err(Error(format!("encoder output has shape {dims:?}")));
        }
        let mut hidden = hidden.to_vec();
        drop(enc_out);

        // Greedy decoder.
        let max_tokens = ((n as f32 / RATE as f32) * TOKENS_PER_SECOND).ceil() as usize + 2;
        let mut ids: Vec<i64> = vec![START];
        let result = (|| {
            for _ in 0..max_tokens {
                let t = ids.len();
                let ids_tensor =
                    Tensor::from_array(([1usize, t], ids.clone())).map_err(err("tokens"))?;
                let hid_tensor = Tensor::from_array(([1usize, dims[1], dims[2]], hidden.clone()))
                    .map_err(err("hidden states"))?;
                let mut inputs = vec![
                    (self.dec_ids.clone(), ids_tensor.upcast()),
                    (self.dec_hidden.clone(), hid_tensor.upcast()),
                ];
                if let Some(mask) = &self.dec_mask {
                    let ones = Tensor::from_array(([1usize, dims[1]], vec![1i64; dims[1]]))
                        .map_err(err("mask"))?;
                    inputs.push((mask.clone(), ones.upcast()));
                }
                let out = self.decoder.run(inputs).map_err(err("decoder"))?;
                let (lshape, logits) = out[0].try_extract_tensor::<f32>().map_err(err("logits"))?;
                let vocab = *lshape.last().unwrap_or(&0) as usize;
                if vocab == 0 || logits.len() < vocab {
                    return Err(Error("decoder returned no logits".into()));
                }
                let last = &logits[logits.len() - vocab..];
                let next = argmax(last) as i64;
                if next == EOS {
                    break;
                }
                ids.push(next);
            }
            Ok(())
        })();
        hidden.zeroize();
        result?;
        let text = self.vocab.decode(&ids);
        ids.zeroize();
        Ok(text.to_string())
    }
}

fn argmax(x: &[f32]) -> usize {
    let mut best = 0;
    for (i, v) in x.iter().enumerate() {
        if *v > x[best] {
            best = i;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argmax_picks_the_largest() {
        assert_eq!(argmax(&[0.1, 3.0, -2.0, 2.9]), 1);
        assert_eq!(argmax(&[5.0]), 0);
    }

    /// Runs only where the model and runtime are present:
    /// CLOCHE_ORT_LIB=/path/to/onnxruntime.dll CLOCHE_MOONSHINE_DIR=/path/to/moonshine-tiny
    /// CLOCHE_MOONSHINE_WAV=/path/to/16k-mono.wav cargo test -p cloche-captions --features moonshine -- --ignored
    #[test]
    #[ignore]
    fn transcribes_a_real_file() {
        let lib = std::env::var("CLOCHE_ORT_LIB").expect("CLOCHE_ORT_LIB");
        let dir = std::env::var("CLOCHE_MOONSHINE_DIR").expect("CLOCHE_MOONSHINE_DIR");
        let wav =
            std::fs::read(std::env::var("CLOCHE_MOONSHINE_WAV").expect("CLOCHE_MOONSHINE_WAV"))
                .unwrap();
        // A plain 16-bit PCM WAV: skip the 44-byte header.
        let pcm: Vec<f32> = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
            .collect();
        let mut m = Moonshine::load(Path::new(&lib), Path::new(&dir)).unwrap();
        let text = m.transcribe(&pcm[..pcm.len().min(8 * 16_000)]).unwrap();
        eprintln!("{text}");
        assert!(!text.is_empty());
    }
}
