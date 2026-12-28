//! Turns Moonshine's token ids back into words, from the `tokenizer.json` that ships with the
//! model (a SentencePiece-style BPE vocabulary in the Hugging Face tokenizers format).

use serde::Deserialize;
use std::collections::HashMap;
use zeroize::Zeroizing;

use crate::Error;

/// The id-to-piece table. Holds no words from a call, only the model's vocabulary.
pub struct Vocab {
    pieces: Vec<Option<Piece>>,
}

#[derive(Clone)]
enum Piece {
    Text(String),
    Byte(u8),
    Special,
}

#[derive(Deserialize)]
struct TokenizerFile {
    model: Model,
    #[serde(default)]
    added_tokens: Vec<Added>,
}

#[derive(Deserialize)]
struct Model {
    vocab: HashMap<String, u32>,
}

#[derive(Deserialize)]
struct Added {
    id: u32,
    content: String,
    #[serde(default)]
    special: bool,
}

impl Vocab {
    /// Reads a `tokenizer.json`.
    pub fn from_tokenizer_json(json: &str) -> Result<Self, Error> {
        let file: TokenizerFile =
            serde_json::from_str(json).map_err(|e| Error(format!("tokenizer.json: {e}")))?;
        let max = file
            .model
            .vocab
            .values()
            .copied()
            .chain(file.added_tokens.iter().map(|a| a.id))
            .max()
            .ok_or_else(|| Error("tokenizer.json has an empty vocabulary".into()))?;
        if max > 1_000_000 {
            return Err(Error(
                "tokenizer.json vocabulary is implausibly large".into(),
            ));
        }
        let mut pieces = vec![None; max as usize + 1];
        for (text, id) in file.model.vocab {
            pieces[id as usize] = Some(classify(&text, false));
        }
        for added in file.added_tokens {
            pieces[added.id as usize] = Some(classify(&added.content, added.special));
        }
        Ok(Self { pieces })
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The text for `ids`, with special tokens skipped, byte tokens joined into UTF-8, and the
    /// word marker turned into spaces. Trimmed.
    pub fn decode(&self, ids: &[i64]) -> Zeroizing<String> {
        let mut bytes = Zeroizing::new(Vec::new());
        for &id in ids {
            let piece = usize::try_from(id)
                .ok()
                .and_then(|i| self.pieces.get(i))
                .and_then(|p| p.as_ref());
            match piece {
                Some(Piece::Text(t)) => {
                    bytes.extend_from_slice(t.replace('\u{2581}', " ").as_bytes())
                }
                Some(Piece::Byte(b)) => bytes.push(*b),
                Some(Piece::Special) | None => {}
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        Zeroizing::new(text.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}

fn classify(text: &str, special: bool) -> Piece {
    if special {
        return Piece::Special;
    }
    if let Some(hex) = text.strip_prefix("<0x").and_then(|t| t.strip_suffix('>')) {
        if let Ok(b) = u8::from_str_radix(hex, 16) {
            return Piece::Byte(b);
        }
    }
    if text.starts_with('<') && text.ends_with('>') && text.len() > 2 && !text.contains(' ') {
        // <s>, </s>, <unk>, <pad> and the like.
        return Piece::Special;
    }
    Piece::Text(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
        "model": {"type": "BPE", "vocab": {
            "<unk>": 0, "<s>": 1, "</s>": 2, "▁Hello": 3, ",": 4, "▁wor": 5, "ld": 6,
            "<0xC3>": 7, "<0xA9>": 8, "▁caf": 9
        }},
        "added_tokens": [{"id": 10, "content": "<|startoftranscript|>", "special": true}]
    }"#;

    #[test]
    fn decodes_words_and_spaces() {
        let v = Vocab::from_tokenizer_json(JSON).unwrap();
        assert_eq!(v.len(), 11);
        assert_eq!(&*v.decode(&[1, 3, 4, 5, 6, 2]), "Hello, world");
    }

    #[test]
    fn joins_byte_tokens_into_utf8() {
        let v = Vocab::from_tokenizer_json(JSON).unwrap();
        assert_eq!(&*v.decode(&[9, 7, 8]), "café");
    }

    #[test]
    fn skips_specials_and_unknown_ids() {
        let v = Vocab::from_tokenizer_json(JSON).unwrap();
        assert_eq!(&*v.decode(&[10, 0, 3, 99, -1]), "Hello");
    }

    #[test]
    fn rejects_bad_files() {
        assert!(Vocab::from_tokenizer_json("{}").is_err());
        assert!(Vocab::from_tokenizer_json(r#"{"model":{"vocab":{}}}"#).is_err());
    }
}
