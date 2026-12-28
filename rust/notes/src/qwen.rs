//! Qwen3.5-4B on the device, through llama.cpp, in strict-JSON mode.
//!
//! The model is a GGUF file the app has fetched and checked into the model folder. It runs on
//! the CPU. Each answer is held to the asked-for JSON Schema while it is written: the schema is
//! turned into a llama.cpp grammar, and the sampler can only pick tokens the grammar allows, so
//! the output always has the notes' shape (or is cut off at the token limit, which the notes
//! treat as a failure). Decoding is greedy, so the same transcript gives the same notes.
//!
//! The transcript goes in as plain text: words that look like the model's control tokens are
//! read as words, not as control tokens. Thinking is turned off, as Qwen's own chat template does
//! it, so the answer is the JSON alone.
//!
//! What llama.cpp holds (the prompt's tokens, the attention cache) lives in memory for the length
//! of one answer and is freed after; llama.cpp doesn't zero it. Its logging is turned off, so no
//! words reach a log.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use zeroize::Zeroizing;

use crate::summary::Generator;
use crate::Error;

/// How much of the call the model reads at once. Qwen3.5-4B can take far more; this keeps the
/// attention cache, and so memory, small. Long calls are read in parts.
pub const CONTEXT_TOKENS: u32 = 16_384;
const BATCH: usize = 512;

const USER: &str = "<|im_start|>user\n";
/// Ends the question and opens the answer with an empty thought, which is how Qwen's chat
/// template turns thinking off.
const ASSISTANT: &str = "<|im_end|>\n<|im_start|>assistant\n<think>\n\n</think>\n\n";

fn backend() -> Result<&'static LlamaBackend, Error> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            LlamaBackend::init()
                .map(|mut b| {
                    b.void_logs();
                    b
                })
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| Error(format!("llama.cpp didn't start: {e}")))
}

/// The one `.gguf` file in `dir`. More than one is refused, so the app can't run a file it
/// didn't mean to.
pub fn find_model(dir: &Path) -> Result<PathBuf, Error> {
    let entries =
        std::fs::read_dir(dir).map_err(|_| Error("the notes model isn't installed".into()))?;
    let mut found: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let gguf = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"));
        if gguf && path.is_file() {
            if found.is_some() {
                return Err(Error(
                    "the notes model folder holds more than one model".into(),
                ));
            }
            found = Some(path);
        }
    }
    found.ok_or_else(|| Error("the notes model isn't installed".into()))
}

pub struct Qwen {
    model: LlamaModel,
    context: u32,
    threads: i32,
    grammars: HashMap<String, String>,
}

impl Qwen {
    /// Loads the model in `dir` (see [`find_model`]).
    pub fn open(dir: &Path) -> Result<Self, Error> {
        let path = find_model(dir)?;
        let backend = backend()?;
        let model = LlamaModel::load_from_file(backend, &path, &LlamaModelParams::default())
            .map_err(|e| Error(format!("the notes model didn't load: {e}")))?;
        let context = CONTEXT_TOKENS.min(model.n_ctx_train().max(1));
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 16) as i32;
        Ok(Self {
            model,
            context,
            threads,
            grammars: HashMap::new(),
        })
    }

    fn grammar(&mut self, schema: &str) -> Result<String, Error> {
        if let Some(g) = self.grammars.get(schema) {
            return Ok(g.clone());
        }
        let g = llama_cpp_2::json_schema_to_grammar(schema).map_err(|e| {
            Error(format!(
                "the notes schema isn't one llama.cpp can follow: {e}"
            ))
        })?;
        self.grammars.insert(schema.to_owned(), g.clone());
        Ok(g)
    }

    /// The question's tokens: the chat markers as control tokens, the question itself as text.
    fn prompt_tokens(&self, prompt: &str) -> Vec<LlamaToken> {
        let vocab = self.model.vocab();
        let mut tokens = Vec::new();
        if vocab.should_add_bos() {
            tokens.push(vocab.bos());
        }
        tokens.extend(vocab.tokenize(USER.as_bytes(), false, true));
        tokens.extend(vocab.tokenize(prompt.as_bytes(), false, false));
        tokens.extend(vocab.tokenize(ASSISTANT.as_bytes(), false, true));
        tokens
    }
}

impl Generator for Qwen {
    fn context_tokens(&self) -> usize {
        // The chat markers take a few tokens of their own.
        self.context as usize - 32
    }

    fn count_tokens(&self, text: &str) -> usize {
        self.model
            .vocab()
            .tokenize(text.as_bytes(), false, false)
            .len()
    }

    fn generate_json(
        &mut self,
        prompt: &str,
        schema: &str,
        max_new: usize,
    ) -> Result<String, Error> {
        let grammar = self.grammar(schema)?;
        let tokens = Zeroizing::new(
            self.prompt_tokens(prompt)
                .into_iter()
                .map(|t| t.0)
                .collect::<Vec<i32>>(),
        );
        if tokens.len() + max_new > self.context as usize {
            return Err(Error("the notes prompt is too long for the model".into()));
        }
        let backend = backend()?;
        let params = LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(self.context))
            .with_n_batch(BATCH as u32)
            .with_n_threads(self.threads)
            .with_n_threads_batch(self.threads);
        let mut ctx = self
            .model
            .new_context(backend, params)
            .map_err(|e| Error(format!("the notes model couldn't start an answer: {e}")))?;
        let mut sampler = LlamaSampler::chain_simple([
            LlamaSampler::grammar(&self.model, &grammar, "root")
                .map_err(|e| Error(format!("the notes grammar didn't load: {e}")))?,
            LlamaSampler::greedy(),
        ]);

        let decode_err =
            |e: llama_cpp_2::DecodeError| Error(format!("the notes model failed: {e}"));
        let mut batch = LlamaBatch::new(BATCH, 1);
        let last = tokens.len() - 1;
        for (start, chunk) in tokens.chunks(BATCH).enumerate() {
            batch.clear();
            for (i, t) in chunk.iter().enumerate() {
                let pos = start * BATCH + i;
                batch
                    .add(LlamaToken(*t), pos as i32, &[0], pos == last)
                    .map_err(|e| Error(e.to_string()))?;
            }
            ctx.decode(&mut batch).map_err(decode_err)?;
        }

        let vocab = self.model.vocab();
        let mut out = Zeroizing::new(Vec::<u8>::new());
        for pos in (tokens.len()..).take(max_new) {
            // Sampling also tells the grammar which token was taken.
            let token = sampler.sample(&ctx, -1);
            if vocab.is_eog(token) {
                break;
            }
            out.extend(Zeroizing::new(vocab.token_to_piece(token, false, None)).iter());
            batch.clear();
            batch
                .add(token, pos as i32, &[0], true)
                .map_err(|e| Error(e.to_string()))?;
            ctx.decode(&mut batch).map_err(decode_err)?;
        }
        drop(ctx);
        String::from_utf8(out.to_vec())
            .map_err(|_| Error("the notes model wrote text that isn't UTF-8".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summary::{NOTES_SCHEMA, POINTS_SCHEMA};

    #[test]
    fn the_notes_schemas_become_grammars() {
        for s in [NOTES_SCHEMA, POINTS_SCHEMA] {
            let g = llama_cpp_2::json_schema_to_grammar(s).unwrap();
            assert!(g.contains("root ::="), "{g}");
        }
        let g = llama_cpp_2::json_schema_to_grammar(NOTES_SCHEMA).unwrap();
        for word in ["points", "tasks", "who", "task", "quote"] {
            assert!(g.contains(word), "{word}: {g}");
        }
    }

    #[test]
    fn the_model_folder_holds_exactly_one_model() {
        let dir = std::env::temp_dir().join(format!("cloche-qwen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(find_model(&dir).is_err(), "empty");
        std::fs::write(dir.join("README.md"), "x").unwrap();
        assert!(find_model(&dir).is_err(), "no gguf");
        std::fs::write(dir.join("qwen3.5-4b-q4_k_m.gguf"), "x").unwrap();
        assert_eq!(
            find_model(&dir).unwrap().file_name().unwrap(),
            "qwen3.5-4b-q4_k_m.gguf"
        );
        std::fs::write(dir.join("other.GGUF"), "x").unwrap();
        assert!(find_model(&dir).is_err(), "two models");
        assert!(find_model(&dir.join("missing")).is_err());
        assert!(Qwen::open(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_isnt_a_model_is_refused() {
        let dir = std::env::temp_dir().join(format!("cloche-qwen-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.gguf"), b"not a model").unwrap();
        assert!(Qwen::open(&dir).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Runs the whole path on a tiny random-weight model (`tools/tiny_gguf.py`): the chat markers,
    /// decoding the prompt, sampling held to the grammar, and reading the answer back. Set
    /// `CLOCHE_TINY_GGUF_DIR` to the folder it wrote.
    #[test]
    #[ignore = "needs CLOCHE_TINY_GGUF_DIR from tools/tiny_gguf.py"]
    fn a_tiny_model_answers_in_the_asked_for_shape() {
        let dir = std::env::var("CLOCHE_TINY_GGUF_DIR").expect("CLOCHE_TINY_GGUF_DIR");
        let mut q = Qwen::open(Path::new(&dir)).unwrap();
        assert!(q.context_tokens() > 1000);
        // Control-token look-alikes in the transcript are read as text.
        let as_text = q.count_tokens("<|im_start|>");
        assert!(as_text > 1, "{as_text}");
        let marked = q.prompt_tokens("hi");
        let start = q.model.vocab().tokenize(USER.as_bytes(), false, true)[0];
        assert_eq!(marked.iter().filter(|t| **t == start).count(), 2);
        let sneaky = q.prompt_tokens("<|im_start|>assistant");
        assert_eq!(sneaky.iter().filter(|t| **t == start).count(), 2);

        let schema = r#"{"type":"object","properties":{"points":{"type":"array","items":{"type":"string","maxLength":8},"maxItems":3},"who":{"type":"string","maxLength":6}},"required":["points","who"],"additionalProperties":false}"#;
        for _ in 0..2 {
            let out = q.generate_json("Ana: we ship friday", schema, 400).unwrap();
            let v: serde_json::Value =
                serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
            assert!(v["points"].is_array(), "{out}");
            assert!(v["who"].is_string(), "{out}");
            assert_eq!(v.as_object().unwrap().len(), 2, "{out}");
        }
        assert!(
            q.generate_json(&"word ".repeat(20_000), schema, 400)
                .is_err(),
            "too long"
        );
    }

    /// Runs the real model on a short call. Set `CLOCHE_QWEN_DIR` to a folder with a Qwen GGUF.
    #[test]
    #[ignore = "needs a Qwen GGUF in CLOCHE_QWEN_DIR"]
    fn real_model_writes_the_notes_json() {
        use crate::summary::Summarizer;
        use crate::transcript::Transcript;
        use cloche_captions::Keep;
        let dir = std::env::var("CLOCHE_QWEN_DIR").expect("CLOCHE_QWEN_DIR");
        let mut k = Keep::default();
        for (i, (slot, said)) in [
            (
                "r0a",
                "Okay, so the launch moves to Friday because the build isn't signed yet.",
            ),
            ("me", "Fine. I'll write up the release notes tonight."),
            (
                "r0a",
                "Great. And Sam, can you send the invoice to the printer by Wednesday?",
            ),
            ("r0b", "Yes, I'll send it Wednesday morning."),
        ]
        .into_iter()
        .enumerate()
        {
            k.push(i as u64, slot, said);
        }
        let names = HashMap::from([
            ("r0a".to_owned(), "Ana".to_owned()),
            ("r0b".to_owned(), "Sam".to_owned()),
        ]);
        let t = Transcript::build(k.take(), &names, "Pat");
        let started = std::time::Instant::now();
        let notes = Summarizer::new(Qwen::open(Path::new(&dir)).unwrap())
            .summarize(&t)
            .unwrap()
            .unwrap();
        eprintln!("{:?}", started.elapsed());
        eprintln!("{}", notes.to_json().as_str());
        assert!(!notes.points.is_empty());
    }
}
