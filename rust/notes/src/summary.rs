//! Turning the transcript into short notes with a small local model.
//!
//! The model answers in strict JSON: the runner holds its output to [`NOTES_SCHEMA`] (or
//! [`POINTS_SCHEMA`]) while it writes, so the answer always has the same shape. Notes are a few
//! points on what was discussed and decided, and the tasks people took on, each with who will do
//! it and the words where it was said, so the person reading can see where it came from.
//!
//! A long call doesn't fit in the model's context, so the transcript is cut into parts that do.
//! Each part gives its points and tasks. The tasks are put together as they are, and the points
//! are put together by the model (again in rounds, if they're still too long). After the model
//! answers, exact duplicates are removed. A task whose quote isn't found word for word in the
//! transcript is kept and marked, never dropped. Every prompt says to use only what was said.

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::transcript::Transcript;
use crate::Error;

/// A small instruction-tuned model that runs on the device.
pub trait Generator: Send {
    /// How many tokens the model reads and writes at once.
    fn context_tokens(&self) -> usize;
    /// How many tokens `text` takes.
    fn count_tokens(&self, text: &str) -> usize;
    /// Answers `prompt` (an instruction and the text it is about) in at most `max_new` tokens,
    /// with JSON that matches `schema`, a JSON Schema. The runner must hold the output to the
    /// schema while it decodes (strict-JSON mode), not only ask for it in the prompt.
    fn generate_json(
        &mut self,
        prompt: &str,
        schema: &str,
        max_new: usize,
    ) -> Result<String, Error>;
}

impl<G: Generator + ?Sized> Generator for Box<G> {
    fn context_tokens(&self) -> usize {
        (**self).context_tokens()
    }
    fn count_tokens(&self, text: &str) -> usize {
        (**self).count_tokens(text)
    }
    fn generate_json(
        &mut self,
        prompt: &str,
        schema: &str,
        max_new: usize,
    ) -> Result<String, Error> {
        (**self).generate_json(prompt, schema, max_new)
    }
}

/// The shape of the notes on a transcript or part of one.
pub const NOTES_SCHEMA: &str = r#"{"type":"object","properties":{"points":{"type":"array","items":{"type":"string"},"maxItems":12},"tasks":{"type":"array","items":{"type":"object","properties":{"who":{"type":"string"},"task":{"type":"string"},"quote":{"type":"string"}},"required":["who","task","quote"],"additionalProperties":false},"maxItems":40}},"required":["points","tasks"],"additionalProperties":false}"#;
/// The shape of points put together from several parts.
pub const POINTS_SCHEMA: &str = r#"{"type":"object","properties":{"points":{"type":"array","items":{"type":"string"},"maxItems":12}},"required":["points"],"additionalProperties":false}"#;

const ASK: &str = "Each line starts with the name of who spoke. Answer in JSON with two lists. \"points\": short notes on what was discussed and what was decided. \"tasks\": each thing someone said they or someone else would do, with \"who\" (the name of the person who will do it, as written in the transcript, or \"Someone\" if that isn't clear), \"task\" (what they will do, in a few words) and \"quote\" (the words in the transcript where it was said, copied exactly). Use only what was said. Don't add anything, don't guess, and leave out small talk.\n\nTranscript:\n";
const PART: &str = "Below is part of a meeting transcript. ";
const WHOLE: &str = "Below is a meeting transcript. ";
const JOIN: &str = "Below are notes on the parts of one meeting, in order, one to a line. Put them together into one short list in JSON: \"points\". Use only what the notes say. Don't add anything and don't repeat yourself.\n\nNotes:\n";
const END: &str = "\n\nJSON:\n";

/// How long each answer may be, in tokens. JSON with quotes takes more room than plain notes.
const NOTES_TOKENS: usize = 1024;
/// Never more rounds than this; a transcript that needs more is cut short, and the notes say so.
const MAX_ROUNDS: usize = 4;

/// Something someone said they or someone else would do.
pub struct Task {
    /// Who will do it, as the model read it from the transcript ("Someone" when unclear).
    pub who: Zeroizing<String>,
    pub task: Zeroizing<String>,
    /// The words where it was said, as the model gave them.
    pub quote: Zeroizing<String>,
    /// The quote is in the transcript word for word. A task whose quote isn't is still kept.
    pub quote_found: bool,
}

/// The notes and whether they cover the whole call.
pub struct Notes {
    pub points: Vec<Zeroizing<String>>,
    pub tasks: Vec<Task>,
    /// Part of the call isn't covered: its start was dropped to stay within memory, or it was
    /// too long to put together in time.
    pub partial: bool,
}

impl Notes {
    /// `{"points":["…"],"tasks":[{"who":"…","task":"…","quote":"…","quote_found":true}]}`
    pub fn to_json(&self) -> Zeroizing<String> {
        let tasks: Vec<serde_json::Value> = self
            .tasks
            .iter()
            .map(|t| {
                serde_json::json!({
                    "who": t.who.as_str(),
                    "task": t.task.as_str(),
                    "quote": t.quote.as_str(),
                    "quote_found": t.quote_found,
                })
            })
            .collect();
        let points: Vec<&str> = self.points.iter().map(|p| p.as_str()).collect();
        Zeroizing::new(serde_json::json!({ "points": points, "tasks": tasks }).to_string())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTask {
    who: String,
    task: String,
    quote: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNotes {
    points: Vec<String>,
    #[serde(default)]
    tasks: Vec<RawTask>,
}

pub struct Summarizer<G: Generator> {
    model: G,
}

impl<G: Generator> Summarizer<G> {
    pub fn new(model: G) -> Self {
        Self { model }
    }

    /// Writes notes on the whole transcript. An empty transcript gives no notes (`Ok(None)`).
    pub fn summarize(&mut self, transcript: &Transcript) -> Result<Option<Notes>, Error> {
        if transcript.is_empty() {
            return Ok(None);
        }
        let budget = self.budget()?;
        let mut partial = transcript.trimmed;
        let said = joined(transcript.lines().iter().map(|l| l.as_str()));
        let parts = self.pack(transcript.lines().iter().map(|l| l.as_str()), budget);
        let whole = parts.len() == 1;
        let mut points: Vec<Zeroizing<String>> = Vec::new();
        let mut tasks: Vec<Task> = Vec::new();
        for part in &parts {
            let lead = if whole { WHOLE } else { PART };
            let raw = self.ask(&[lead, ASK], part, NOTES_SCHEMA)?;
            points.extend(raw.points.into_iter().map(Zeroizing::new));
            tasks.extend(raw.tasks.into_iter().map(|t| task(t, &said)));
        }
        if !whole {
            let mut rounds = 1;
            loop {
                let groups = self.pack(points.iter().map(|p| p.as_str()), budget);
                if groups.len() > 1 && rounds < MAX_ROUNDS {
                    let mut next = Vec::new();
                    for g in &groups {
                        let raw = self.ask(&[JOIN], g, POINTS_SCHEMA)?;
                        next.extend(raw.points.into_iter().map(Zeroizing::new));
                    }
                    points = next;
                    rounds += 1;
                    continue;
                }
                if groups.len() > 1 {
                    // Keep what fits; say the notes don't cover everything.
                    partial = true;
                }
                points = match groups.first() {
                    Some(g) => self
                        .ask(&[JOIN], g, POINTS_SCHEMA)?
                        .points
                        .into_iter()
                        .map(Zeroizing::new)
                        .collect(),
                    None => Vec::new(),
                };
                break;
            }
        }
        Ok(Some(Notes {
            points: tidy_points(points),
            tasks: tidy_tasks(tasks),
            partial,
        }))
    }

    /// Tokens left for the text in one prompt.
    fn budget(&self) -> Result<usize, Error> {
        let instruction = [
            self.model.count_tokens(PART) + self.model.count_tokens(ASK),
            self.model.count_tokens(WHOLE) + self.model.count_tokens(ASK),
            self.model.count_tokens(JOIN),
        ]
        .into_iter()
        .max()
        .unwrap_or(0);
        // A little slack: tokens of joined text can run past the sum of their parts.
        let fixed = instruction + self.model.count_tokens(END) + 16;
        self.model
            .context_tokens()
            .checked_sub(fixed + NOTES_TOKENS)
            .filter(|b| *b >= 64)
            .ok_or_else(|| Error("the notes model's context is too small".into()))
    }

    /// Packs pieces, in order, into texts of at most `budget` tokens each. A piece too long on
    /// its own is cut at a word boundary.
    fn pack<'a>(
        &self,
        pieces: impl Iterator<Item = &'a str>,
        budget: usize,
    ) -> Vec<Zeroizing<String>> {
        let mut out = Vec::new();
        let mut cur = Zeroizing::new(String::new());
        let mut used = 0;
        for piece in pieces {
            for chunk in self.split(piece, budget) {
                let n = self.model.count_tokens(&chunk) + 1;
                if used + n > budget && !cur.is_empty() {
                    out.push(std::mem::replace(&mut cur, Zeroizing::new(String::new())));
                    used = 0;
                }
                if !cur.is_empty() {
                    cur.push('\n');
                }
                cur.push_str(&chunk);
                used += n;
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    fn split(&self, piece: &str, budget: usize) -> Vec<Zeroizing<String>> {
        if self.model.count_tokens(piece) < budget {
            return vec![Zeroizing::new(piece.to_owned())];
        }
        let mut out = Vec::new();
        let mut cur = Zeroizing::new(String::new());
        for word in piece.split_whitespace() {
            let mut next = Zeroizing::new(String::with_capacity(cur.len() + word.len() + 1));
            next.push_str(&cur);
            if !next.is_empty() {
                next.push(' ');
            }
            next.push_str(word);
            if self.model.count_tokens(&next) >= budget && !cur.is_empty() {
                out.push(std::mem::replace(&mut cur, Zeroizing::new(word.to_owned())));
            } else {
                cur = next;
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    fn ask(&mut self, instruction: &[&str], text: &str, schema: &str) -> Result<RawNotes, Error> {
        let mut prompt = Zeroizing::new(String::with_capacity(
            instruction.iter().map(|i| i.len()).sum::<usize>() + text.len() + END.len(),
        ));
        for i in instruction {
            prompt.push_str(i);
        }
        prompt.push_str(text);
        prompt.push_str(END);
        let out = Zeroizing::new(self.model.generate_json(&prompt, schema, NOTES_TOKENS)?);
        // Strict JSON keeps the shape; an answer cut off at the token limit still won't parse.
        serde_json::from_str(out.trim())
            .map_err(|_| Error("the notes model's answer wasn't the notes' JSON".into()))
    }
}

fn joined<'a>(lines: impl Iterator<Item = &'a str>) -> Zeroizing<String> {
    let mut s = Zeroizing::new(String::new());
    for l in lines {
        if !s.is_empty() {
            s.push('\n');
        }
        s.push_str(l);
    }
    s
}

fn task(raw: RawTask, said: &str) -> Task {
    let who = Zeroizing::new(raw.who);
    let what = Zeroizing::new(raw.task);
    let quote = Zeroizing::new(raw.quote);
    let q = quote.trim();
    Task {
        quote_found: !q.is_empty() && said.contains(q),
        who: Zeroizing::new(who.trim().to_owned()),
        task: Zeroizing::new(what.trim().to_owned()),
        quote: Zeroizing::new(q.to_owned()),
    }
}

/// Trims points, drops empty ones and exact repeats, keeping the first.
fn tidy_points(points: Vec<Zeroizing<String>>) -> Vec<Zeroizing<String>> {
    let mut out: Vec<Zeroizing<String>> = Vec::with_capacity(points.len());
    for p in points {
        let t = p.trim();
        if !t.is_empty() && !out.iter().any(|o| o.as_str() == t) {
            out.push(Zeroizing::new(t.to_owned()));
        }
    }
    out
}

/// Drops tasks with nothing to do, and exact repeats (same person, task and quote), keeping the
/// first. A task whose quote wasn't found stays.
fn tidy_tasks(tasks: Vec<Task>) -> Vec<Task> {
    let mut out: Vec<Task> = Vec::with_capacity(tasks.len());
    for t in tasks {
        if t.task.is_empty() {
            continue;
        }
        if out
            .iter()
            .any(|o| o.who == t.who && o.task == t.task && o.quote == t.quote)
        {
            continue;
        }
        out.push(t);
    }
    out
}

/// The summary, handed over once and then gone.
#[derive(Default)]
pub struct Once(Option<Notes>);

impl Once {
    pub fn new(notes: Option<Notes>) -> Self {
        Self(notes)
    }

    pub fn is_waiting(&self) -> bool {
        self.0.is_some()
    }

    /// The notes, once. Every later call gets nothing.
    pub fn take(&mut self) -> Option<Notes> {
        self.0.take()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cloche_captions::Keep;
    use std::collections::HashMap;

    /// Counts a token per word and answers in the notes' JSON with a tag, so tests can follow
    /// the rounds. `answer`, when set, is what it says to the transcript prompts instead.
    pub(crate) struct Words {
        pub ctx: usize,
        pub prompts: Vec<String>,
        pub fail: bool,
        pub answer: Option<String>,
    }

    pub(crate) fn words(ctx: usize) -> Words {
        Words {
            ctx,
            prompts: vec![],
            fail: false,
            answer: None,
        }
    }

    impl Generator for Words {
        fn context_tokens(&self) -> usize {
            self.ctx
        }
        fn count_tokens(&self, text: &str) -> usize {
            text.split_whitespace().count().max(text.len() / 8)
        }
        fn generate_json(
            &mut self,
            prompt: &str,
            schema: &str,
            max_new: usize,
        ) -> Result<String, Error> {
            assert_eq!(max_new, NOTES_TOKENS);
            assert!(
                self.count_tokens(prompt) + max_new <= self.ctx,
                "prompt too long"
            );
            if self.fail {
                return Err(Error("model failed".into()));
            }
            self.prompts.push(prompt.to_owned());
            let n = self.prompts.len();
            if prompt.starts_with(JOIN) {
                assert_eq!(schema, POINTS_SCHEMA);
                return Ok(format!(r#"{{"points":["joined {n}"]}}"#));
            }
            assert_eq!(schema, NOTES_SCHEMA);
            if let Some(a) = &self.answer {
                return Ok(a.clone());
            }
            let kind = if prompt.starts_with(WHOLE) {
                "whole"
            } else {
                "part"
            };
            Ok(format!(
                r#"{{"points":["{kind} {n}"],"tasks":[{{"who":"Ana","task":"plan next week","quote":"line 0 about the plan"}}]}}"#
            ))
        }
    }

    pub(crate) fn transcript(lines: usize) -> Transcript {
        let mut k = Keep::default();
        for i in 0..lines {
            k.push(
                i as u64,
                "r0a",
                &format!("line {i} about the plan for next week"),
            );
        }
        Transcript::build(
            k.take(),
            &HashMap::from([("r0a".into(), "Ana".into())]),
            "Me",
        )
    }

    #[test]
    fn a_short_call_is_one_prompt_in_strict_json() {
        let mut s = Summarizer::new(words(4096));
        let notes = s.summarize(&transcript(10)).unwrap().unwrap();
        assert_eq!(notes.points.len(), 1);
        assert_eq!(notes.points[0].as_str(), "whole 1");
        assert_eq!(notes.tasks.len(), 1);
        assert_eq!(notes.tasks[0].who.as_str(), "Ana");
        assert!(notes.tasks[0].quote_found);
        assert!(!notes.partial);
        assert!(s.model.prompts[0].contains("Ana: line 9 about the plan"));
        assert!(s.model.prompts[0].contains("Use only what was said."));
        assert!(s.model.prompts[0].contains("copied exactly"));
    }

    #[test]
    fn a_long_call_is_read_in_parts_then_its_points_put_together() {
        let mut s = Summarizer::new(words(1536));
        let notes = s.summarize(&transcript(400)).unwrap().unwrap();
        let parts = s
            .model
            .prompts
            .iter()
            .filter(|p| p.starts_with(PART))
            .count();
        assert!(parts > 1, "{parts}");
        assert_eq!(notes.points.len(), 1);
        assert!(notes.points[0].starts_with("joined"));
        // Every part named the same task with the same quote: one is left.
        assert_eq!(notes.tasks.len(), 1);
        assert!(!notes.partial);
        // Every line reached the model exactly once.
        let all: String = s
            .model
            .prompts
            .iter()
            .filter(|p| p.starts_with(PART))
            .cloned()
            .collect();
        for i in 0..400 {
            assert_eq!(
                all.matches(&format!("Ana: line {i} about")).count(),
                1,
                "line {i}"
            );
        }
    }

    #[test]
    fn a_task_whose_quote_isnt_found_is_kept_and_marked() {
        let mut m = words(4096);
        m.answer = Some(
            r#"{"points":[" We plan next week. ","We plan next week."],"tasks":[
                {"who":"Ana","task":"plan next week","quote":"line 2 about the plan"},
                {"who":"Ana","task":"plan next week","quote":"line 2 about the plan"},
                {"who":"Ana","task":"plan next week","quote":"Ana said she'd plan it"},
                {"who":"Someone","task":"  ","quote":""}
            ]}"#
            .into(),
        );
        let mut s = Summarizer::new(m);
        let notes = s.summarize(&transcript(5)).unwrap().unwrap();
        assert_eq!(notes.points.len(), 1, "exact repeats go");
        assert_eq!(notes.points[0].as_str(), "We plan next week.");
        assert_eq!(notes.tasks.len(), 2, "one repeat and one empty task go");
        assert!(notes.tasks[0].quote_found);
        assert!(!notes.tasks[1].quote_found, "kept though not word for word");
        let json = notes.to_json();
        assert!(json.contains(r#""quote_found":false"#), "{}", json.as_str());
    }

    #[test]
    fn an_answer_that_isnt_the_notes_json_is_an_error() {
        for bad in [
            "We plan next week.",
            r#"{"points":["a"],"tasks":[{"who":"Ana","task":"x"}]}"#,
            r#"{"points":["a"],"tasks":[],"extra":1}"#,
            r#"{"points":["a"],"tasks":[{"who":"Ana","task":"x","quote":"y"}"#,
        ] {
            let mut m = words(4096);
            m.answer = Some(bad.into());
            assert!(
                Summarizer::new(m).summarize(&transcript(3)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn nothing_said_means_no_notes_and_failures_say_so() {
        let mut s = Summarizer::new(words(4096));
        assert!(s.summarize(&Transcript::default()).unwrap().is_none());
        let mut m = words(4096);
        m.fail = true;
        assert!(Summarizer::new(m).summarize(&transcript(3)).is_err());
        assert!(
            Summarizer::new(words(1100))
                .summarize(&transcript(3))
                .is_err(),
            "context too small for notes"
        );
    }

    #[test]
    fn one_enormous_line_is_cut_to_fit() {
        let mut k = Keep::default();
        k.push(1, "r0a", &"word ".repeat(5_000));
        let t = Transcript::build(k.take(), &HashMap::new(), "Me");
        assert!(Summarizer::new(words(2048))
            .summarize(&t)
            .unwrap()
            .is_some());
    }

    #[test]
    fn a_trimmed_call_gives_partial_notes() {
        let mut t = transcript(3);
        t.trimmed = true;
        let mut s = Summarizer::new(words(4096));
        assert!(s.summarize(&t).unwrap().unwrap().partial);
    }

    #[test]
    fn the_schemas_are_json() {
        for s in [NOTES_SCHEMA, POINTS_SCHEMA] {
            let v: serde_json::Value = serde_json::from_str(s).unwrap();
            assert_eq!(v["additionalProperties"], false);
        }
    }

    #[test]
    fn the_summary_is_handed_over_once() {
        let mut once = Once::new(Some(Notes {
            points: vec![Zeroizing::new("n".into())],
            tasks: vec![],
            partial: false,
        }));
        assert!(once.is_waiting());
        assert!(once.take().is_some());
        assert!(once.take().is_none());
        assert!(!once.is_waiting());
    }
}
