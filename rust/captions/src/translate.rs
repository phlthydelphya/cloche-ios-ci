//! Translation of finished caption lines into the listener's own language, made on this device.
//!
//! Only final lines are translated, one at a time, as they settle. The translation sits next to
//! the line in the same in-memory [`crate::CaptionLog`] and is wiped with it.
//!
//! The models are Firefox Translations (Bergamot/Marian) pair models, read from a folder the app
//! manages: `<root>/<src>-<trg>/` holding `model.*`, `vocab.*` (or `srcvocab.*` and
//! `trgvocab.*`). Firefox's shortlist, `lex.*`, is left unread: it saves a little time, and the
//! engine misspells words with it ("Volvolvamos"). When there is no direct pair, two pairs are
//! chained through English, as Firefox does. Nothing here downloads.

use std::path::{Path, PathBuf};

use crate::Error;

/// Something that turns one finished line into the listener's language.
pub trait Translator: Send {
    fn translate(&mut self, text: &str) -> Result<String, Error>;
}

impl<T: Translator + ?Sized> Translator for Box<T> {
    fn translate(&mut self, text: &str) -> Result<String, Error> {
        (**self).translate(text)
    }
}

/// The language Firefox's models pivot through when a pair has no direct model.
pub const PIVOT: &str = "en";

/// A language code the model folders can be named by: two or three lowercase ASCII letters.
/// Anything else is refused, so a code can never walk out of the models folder.
pub fn valid_lang(code: &str) -> bool {
    (2..=3).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_lowercase())
}

/// The pairs that take `src` to `trg`, given which pairs are on the device: the direct pair if
/// there is one, else two pairs through [`PIVOT`]. `Some(vec![])` means no translation is
/// needed (same language); `None` means the device can't do it.
pub fn route(
    src: &str,
    trg: &str,
    has: impl Fn(&str, &str) -> bool,
) -> Option<Vec<(String, String)>> {
    if !valid_lang(src) || !valid_lang(trg) {
        return None;
    }
    if src == trg {
        return Some(Vec::new());
    }
    if has(src, trg) {
        return Some(vec![(src.to_owned(), trg.to_owned())]);
    }
    if src != PIVOT && trg != PIVOT && has(src, PIVOT) && has(PIVOT, trg) {
        return Some(vec![
            (src.to_owned(), PIVOT.to_owned()),
            (PIVOT.to_owned(), trg.to_owned()),
        ]);
    }
    None
}

/// Translators run one after another, each on the last one's output.
pub struct Chain<T: Translator>(pub Vec<T>);

impl<T: Translator> Translator for Chain<T> {
    fn translate(&mut self, text: &str) -> Result<String, Error> {
        let mut out = zeroize::Zeroizing::new(text.to_owned());
        for t in &mut self.0 {
            out = zeroize::Zeroizing::new(t.translate(&out)?);
        }
        Ok(std::mem::take(&mut *out))
    }
}

/// Puts back the letters the engine leaves spelled as bytes: a character its vocabulary lacks comes
/// out as `<0xC3><0x87>`, not `Ç`.
#[cfg_attr(not(feature = "bergamot"), allow(dead_code))]
fn join_bytes(text: &str) -> String {
    let piece = |s: &str| {
        let hex = s.strip_prefix("<0x")?.get(..3)?.strip_suffix('>')?;
        u8::from_str_radix(hex, 16).ok()
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        while let Some(b) = piece(rest) {
            bytes.push(b);
            rest = &rest[6..];
        }
        if bytes.is_empty() {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else {
            out.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    out
}

/// The folder for one pair under `root`. Refuses codes [`valid_lang`] refuses.
pub fn pair_dir(root: &Path, src: &str, trg: &str) -> Option<PathBuf> {
    (valid_lang(src) && valid_lang(trg)).then(|| root.join(format!("{src}-{trg}")))
}

/// The files of one pair folder, found by their Firefox names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairFiles {
    pub model: PathBuf,
    pub src_vocab: PathBuf,
    pub trg_vocab: PathBuf,
}

impl PairFiles {
    /// Looks in `dir` for `model.*`, `vocab.*` or `srcvocab.*` with `trgvocab.*`.
    /// Packed files (`.gz`, `.zst`) are refused: the app unpacks them when it installs a pair.
    pub fn find(dir: &Path) -> Result<PairFiles, Error> {
        let mut model = None;
        let mut vocab = None;
        let mut src_vocab = None;
        let mut trg_vocab = None;
        let entries =
            std::fs::read_dir(dir).map_err(|_| Error("no models for that language".into()))?;
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.ends_with(".gz") || name.ends_with(".zst") {
                return Err(Error("the translation model is still packed".into()));
            }
            let slot = if name.starts_with("model.") {
                &mut model
            } else if name.starts_with("srcvocab.") {
                &mut src_vocab
            } else if name.starts_with("trgvocab.") {
                &mut trg_vocab
            } else if name.starts_with("vocab.") {
                &mut vocab
            } else {
                continue;
            };
            if slot.is_some() {
                return Err(Error(
                    "the translation model folder has two of one file".into(),
                ));
            }
            *slot = Some(entry.path());
        }
        let model = model.ok_or_else(|| Error("the translation model is missing".into()))?;
        let (src_vocab, trg_vocab) = match (vocab, src_vocab, trg_vocab) {
            (Some(v), None, None) => (v.clone(), v),
            (None, Some(s), Some(t)) => (s, t),
            _ => return Err(Error("the translation vocabulary is missing".into())),
        };
        Ok(PairFiles {
            model,
            src_vocab,
            trg_vocab,
        })
    }
}

/// Whether `root` holds a usable folder for `src`→`trg`.
pub fn has_pair(root: &Path, src: &str, trg: &str) -> bool {
    pair_dir(root, src, trg).is_some_and(|d| PairFiles::find(&d).is_ok())
}

/// One Firefox Translations pair model, run by fxtranslate. The engine may not move between
/// threads, so it is built and used on the thread that [`Bergamot::open`] starts.
#[cfg(feature = "bergamot")]
struct Pair {
    engine: fxtranslate::engine::Engine,
}

#[cfg(feature = "bergamot")]
impl Pair {
    /// Loads the pair in `dir`. The model file is memory-mapped, read only.
    fn load(dir: &Path) -> Result<Self, Error> {
        let files = PairFiles::find(dir)?;
        let built = std::panic::catch_unwind(|| -> Result<_, String> {
            fxtranslate::engine::Engine::load_mmapped(
                &files.model,
                &files.src_vocab,
                &files.trg_vocab,
            )
        });
        match built {
            Ok(Ok(engine)) => Ok(Self { engine }),
            // The reason names a file, never words; it still isn't passed on.
            _ => Err(Error("the translation model could not be loaded".into())),
        }
    }

    fn translate(&self, text: &str) -> Result<String, Error> {
        let engine = &self.engine;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            join_bytes(&zeroize::Zeroizing::new(engine.translate(text)))
        }))
        .map_err(|_| Error("translation failed".into()))
    }
}

#[cfg(feature = "bergamot")]
type Job = (
    zeroize::Zeroizing<String>,
    std::sync::mpsc::SyncSender<Result<String, Error>>,
);

/// Translation with Firefox Translations models on a thread of its own. Text goes over and the
/// translation comes back; nothing is queued beyond the one line being translated.
#[cfg(feature = "bergamot")]
pub struct Bergamot {
    jobs: Option<std::sync::mpsc::SyncSender<Job>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(feature = "bergamot")]
impl Bergamot {
    /// Loads what it takes to go from `src` to `trg` from the pairs under `root`, chaining two
    /// through English when there is no direct pair. `Ok(None)` means no translation is needed.
    pub fn open(root: &Path, src: &str, trg: &str) -> Result<Option<Bergamot>, Error> {
        let pairs = route(src, trg, |s, t| has_pair(root, s, t))
            .ok_or_else(|| Error("no models for that language".into()))?;
        if pairs.is_empty() {
            return Ok(None);
        }
        let dirs = pairs
            .iter()
            .map(|(s, t)| {
                pair_dir(root, s, t).ok_or_else(|| Error("no models for that language".into()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let (jobs, rx) = std::sync::mpsc::sync_channel::<Job>(1);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), Error>>(1);
        let thread = std::thread::Builder::new()
            .name("translation".into())
            .spawn(move || {
                let legs = match dirs
                    .iter()
                    .map(|d| Pair::load(d))
                    .collect::<Result<Vec<_>, _>>()
                {
                    Ok(legs) => {
                        let _ = ready_tx.send(Ok(()));
                        legs
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while let Ok((text, reply)) = rx.recv() {
                    let mut out = Ok(zeroize::Zeroizing::new(String::new()));
                    let mut cur = text;
                    for leg in &legs {
                        match leg.translate(&cur) {
                            Ok(next) => cur = zeroize::Zeroizing::new(next),
                            Err(e) => {
                                out = Err(e);
                                break;
                            }
                        }
                    }
                    let out = out.map(|_| std::mem::take(&mut *cur));
                    let _ = reply.send(out);
                }
            })
            .map_err(|_| Error("translation could not start".into()))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Some(Bergamot {
                jobs: Some(jobs),
                thread: Some(thread),
            })),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err(Error("the translation model could not be loaded".into()))
            }
        }
    }
}

#[cfg(feature = "bergamot")]
impl Translator for Bergamot {
    fn translate(&mut self, text: &str) -> Result<String, Error> {
        let jobs = self
            .jobs
            .as_ref()
            .ok_or_else(|| Error("translation stopped".into()))?;
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        jobs.send((zeroize::Zeroizing::new(text.to_owned()), reply))
            .map_err(|_| Error("translation stopped".into()))?;
        answer
            .recv()
            .map_err(|_| Error("translation stopped".into()))?
    }
}

#[cfg(feature = "bergamot")]
impl Drop for Bergamot {
    fn drop(&mut self) {
        self.jobs.take(); // ends the thread's loop
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Tags text with its pair, so a test can see the path it took.
    pub(crate) struct Tag(pub &'static str);

    impl Translator for Tag {
        fn translate(&mut self, text: &str) -> Result<String, Error> {
            if text.contains("boom") {
                return Err(Error("failed".into()));
            }
            Ok(format!("[{}] {}", self.0, text))
        }
    }

    #[test]
    fn byte_pieces_become_the_letters_they_spell() {
        assert_eq!(
            join_bytes("<0xC3><0x87>a me semble bien."),
            "Ça me semble bien."
        );
        assert_eq!(join_bytes("Oui <0xF0><0x9F><0x8E><0x89>!"), "Oui 🎉!");
        assert_eq!(
            join_bytes("2 <0 et <0xZZ> restent"),
            "2 <0 et <0xZZ> restent"
        );
        assert_eq!(join_bytes("<0xC3> seul"), "\u{fffd} seul");
    }

    #[test]
    fn language_codes_cannot_leave_the_folder() {
        for ok in ["en", "es", "fil"] {
            assert!(valid_lang(ok), "{ok}");
        }
        for bad in [
            "", "e", "engl", "EN", "../", "e/", "es-", "..", "e\\", "zh-Hans", "é",
        ] {
            assert!(!valid_lang(bad), "{bad}");
        }
        assert_eq!(pair_dir(Path::new("/m"), "en", "../x"), None);
        assert_eq!(
            pair_dir(Path::new("/m"), "en", "es"),
            Some(PathBuf::from("/m/en-es"))
        );
    }

    #[test]
    fn routes_direct_then_through_english() {
        let have = |s: &str, t: &str| matches!((s, t), ("en", "es") | ("fr", "en") | ("en", "de"));
        assert_eq!(route("en", "en", have), Some(vec![]));
        assert_eq!(
            route("en", "es", have),
            Some(vec![("en".into(), "es".into())])
        );
        assert_eq!(
            route("fr", "de", have),
            Some(vec![("fr".into(), "en".into()), ("en".into(), "de".into())])
        );
        assert_eq!(route("fr", "it", have), None);
        assert_eq!(route("es", "en", have), None);
        assert_eq!(route("en", "../es", have), None);
    }

    #[test]
    fn chains_run_in_order_and_stop_on_failure() {
        let mut c = Chain(vec![Tag("fr-en"), Tag("en-de")]);
        assert_eq!(c.translate("salut").unwrap(), "[en-de] [fr-en] salut");
        assert!(c.translate("boom").is_err());
        let mut empty: Chain<Tag> = Chain(vec![]);
        assert_eq!(empty.translate("same").unwrap(), "same");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cloche-captions-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_firefox_pair_files() {
        let root = scratch("find");
        let dir = root.join("en-es");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(PairFiles::find(&dir).is_err());
        for f in [
            "model.enes.intgemm.alphas.bin",
            "vocab.enes.spm",
            "lex.50.50.enes.s2t.bin",
            "README",
        ] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let files = PairFiles::find(&dir).unwrap();
        assert_eq!(files.src_vocab, files.trg_vocab);
        assert!(has_pair(&root, "en", "es"));
        assert!(!has_pair(&root, "en", "fr"));

        let cjk = root.join("en-ja");
        std::fs::create_dir_all(&cjk).unwrap();
        for f in [
            "model.enja.intgemm.alphas.bin",
            "srcvocab.enja.spm",
            "trgvocab.enja.spm",
        ] {
            std::fs::write(cjk.join(f), b"x").unwrap();
        }
        let files = PairFiles::find(&cjk).unwrap();
        assert_ne!(files.src_vocab, files.trg_vocab);

        std::fs::write(dir.join("model.enes.intgemm.alphas.bin.gz"), b"x").unwrap();
        assert!(PairFiles::find(&dir).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(feature = "bergamot")]
    #[test]
    fn a_broken_model_is_an_error_not_a_crash() {
        let root = scratch("broken");
        let dir = root.join("en-es");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.enes.bin"), b"not a model").unwrap();
        std::fs::write(dir.join("vocab.enes.spm"), b"not a vocab").unwrap();
        assert!(Bergamot::open(&root, "en", "es").is_err());
        assert!(matches!(Bergamot::open(&root, "en", "en"), Ok(None)));
        assert!(Bergamot::open(&root, "en", "fr").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Runs a real pair when one is on this machine:
    /// `CLOCHE_BERGAMOT_DIR=<root holding en-es> cargo test -p cloche-captions --features bergamot -- --ignored`
    #[cfg(feature = "bergamot")]
    #[test]
    #[ignore]
    fn translates_with_a_real_pair() {
        let root =
            PathBuf::from(std::env::var("CLOCHE_BERGAMOT_DIR").expect("CLOCHE_BERGAMOT_DIR"));
        let mut t = Bergamot::open(&root, "en", "es").unwrap().unwrap();
        let out = t.translate("The weather is nice today.").unwrap();
        assert!(!out.trim().is_empty());
        println!("{out}");
    }
}
