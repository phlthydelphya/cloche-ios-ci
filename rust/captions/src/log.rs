//! The caption log: the scroll-back for one call, in memory only.

use serde::Serialize;
use zeroize::{Zeroize, Zeroizing};

/// The most lines the scroll-back keeps; older lines are wiped as new ones arrive.
pub const MAX_LINES: usize = 300;
/// The most text the scroll-back keeps, in bytes, across all lines.
pub const MAX_BYTES: usize = 64 * 1024;

/// One caption line. `slot` names where the sound came from (a receive slot such as `r0a`, or
/// `me` for your own words); the shell maps it to a name on screen and never stores it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CaptionLine {
    /// Rises by one for each new line, so the shell can tell new lines from redrawn ones.
    pub seq: u64,
    pub slot: String,
    #[serde(serialize_with = "ser_text")]
    pub text: Zeroizing<String>,
    /// False while the speaker is still talking: the line may still change.
    #[serde(rename = "final")]
    pub is_final: bool,
    /// The line in the listener's own language, made on this device, once the line is final.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "ser_opt_text"
    )]
    pub translated: Option<Zeroizing<String>>,
}

fn ser_opt_text<S: serde::Serializer>(
    t: &Option<Zeroizing<String>>,
    s: S,
) -> Result<S::Ok, S::Error> {
    match t {
        Some(t) => s.serialize_some(t.as_str()),
        None => s.serialize_none(),
    }
}

fn ser_text<S: serde::Serializer>(t: &Zeroizing<String>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(t.as_str())
}

impl CaptionLine {
    fn bytes(&self) -> usize {
        self.text.len() + self.translated.as_ref().map_or(0, |t| t.len())
    }
}

impl Drop for CaptionLine {
    fn drop(&mut self) {
        self.slot.zeroize();
    }
}

/// The scroll-back for one call. Capped by [`MAX_LINES`] and [`MAX_BYTES`]. Wiped on
/// [`CaptionLog::clear`] and on drop.
#[derive(Debug, Default)]
pub struct CaptionLog {
    lines: Vec<CaptionLine>,
    bytes: usize,
    next_seq: u64,
    /// Bumps on every change, so a shell polling the log can skip an unchanged one.
    version: u64,
}

impl CaptionLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows what `slot` is saying so far. Replaces that slot's open (not final) line, or starts
    /// one. Blank text removes the open line.
    pub fn set_partial(&mut self, slot: &str, text: &str) {
        let text = text.trim();
        if let Some(i) = self.open_line(slot) {
            if text.is_empty() {
                let gone = self.lines.remove(i);
                self.bytes -= gone.bytes();
            } else {
                self.bytes = self.bytes - self.lines[i].text.len() + text.len();
                self.lines[i].text = Zeroizing::new(text.to_owned());
            }
        } else if !text.is_empty() {
            self.push(slot, text, false);
        }
        self.trim();
        self.version += 1;
    }

    /// Settles what `slot` said. Turns its open line final, or adds a final line. Blank text
    /// just removes the open line. Returns the final line's `seq`, if there is one.
    pub fn set_final(&mut self, slot: &str, text: &str) -> Option<u64> {
        let text = text.trim();
        let seq = match self.open_line(slot) {
            Some(i) if text.is_empty() => {
                let gone = self.lines.remove(i);
                self.bytes -= gone.bytes();
                None
            }
            Some(i) => {
                self.bytes = self.bytes - self.lines[i].text.len() + text.len();
                self.lines[i].text = Zeroizing::new(text.to_owned());
                self.lines[i].is_final = true;
                Some(self.lines[i].seq)
            }
            None if text.is_empty() => None,
            None => {
                self.push(slot, text, true);
                Some(self.next_seq - 1)
            }
        };
        self.trim();
        self.version += 1;
        seq.filter(|s| self.lines.iter().any(|l| l.seq == *s))
    }

    /// Drops every translation, keeping the lines (translation was turned off or changed).
    pub fn clear_translations(&mut self) {
        let mut any = false;
        for line in &mut self.lines {
            if let Some(t) = line.translated.take() {
                self.bytes -= t.len();
                any = true;
            }
        }
        if any {
            self.version += 1;
        }
    }

    /// Adds the translation of final line `seq`. A line that has scrolled away is skipped.
    pub fn set_translation(&mut self, seq: u64, text: &str) {
        let text = text.trim();
        let Some(line) = self.lines.iter_mut().find(|l| l.seq == seq && l.is_final) else {
            return;
        };
        let old = line.translated.as_ref().map_or(0, |t| t.len());
        line.translated = (!text.is_empty()).then(|| Zeroizing::new(text.to_owned()));
        self.bytes = self.bytes - old + text.len();
        self.trim();
        self.version += 1;
    }

    /// The lines, oldest first.
    pub fn lines(&self) -> &[CaptionLine] {
        &self.lines
    }

    /// Lines whose `seq` is at least `from`, as JSON for the shell:
    /// `{"version":n,"lines":[{"seq","slot","text","final"}]}`.
    pub fn to_json(&self, from: u64) -> Zeroizing<String> {
        #[derive(Serialize)]
        struct Out<'a> {
            version: u64,
            lines: Vec<&'a CaptionLine>,
        }
        let out = Out {
            version: self.version,
            lines: self.lines.iter().filter(|l| l.seq >= from).collect(),
        };
        Zeroizing::new(serde_json::to_string(&out).unwrap_or_else(|_| "{}".to_owned()))
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Total bytes of caption text held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Wipes every line. Call when the person leaves or the call ends.
    pub fn clear(&mut self) {
        // Each line's text is Zeroizing, so dropping them wipes the words.
        self.lines.clear();
        self.lines.shrink_to_fit();
        self.bytes = 0;
        self.version += 1;
    }

    fn open_line(&self, slot: &str) -> Option<usize> {
        self.lines
            .iter()
            .rposition(|l| !l.is_final && l.slot == slot)
    }

    fn push(&mut self, slot: &str, text: &str, is_final: bool) {
        self.bytes += text.len();
        self.lines.push(CaptionLine {
            seq: self.next_seq,
            slot: slot.to_owned(),
            text: Zeroizing::new(text.to_owned()),
            is_final,
            translated: None,
        });
        self.next_seq += 1;
    }

    fn trim(&mut self) {
        while self.lines.len() > MAX_LINES || (self.bytes > MAX_BYTES && self.lines.len() > 1) {
            let gone = self.lines.remove(0);
            self.bytes -= gone.bytes();
        }
    }
}

impl Drop for CaptionLog {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_then_final_is_one_line() {
        let mut log = CaptionLog::new();
        log.set_partial("r0a", "hello");
        log.set_partial("r0a", "hello there");
        assert_eq!(log.lines().len(), 1);
        assert!(!log.lines()[0].is_final);
        log.set_final("r0a", "Hello there.");
        assert_eq!(log.lines().len(), 1);
        assert!(log.lines()[0].is_final);
        assert_eq!(log.lines()[0].text.as_str(), "Hello there.");
        assert_eq!(log.bytes(), "Hello there.".len());
    }

    #[test]
    fn two_speakers_keep_their_own_open_lines() {
        let mut log = CaptionLog::new();
        log.set_partial("r0a", "one");
        log.set_partial("r1a", "two");
        log.set_final("r0a", "One.");
        assert_eq!(log.lines().len(), 2);
        assert!(log.lines()[0].is_final);
        assert!(!log.lines()[1].is_final);
    }

    #[test]
    fn blank_final_removes_the_open_line() {
        let mut log = CaptionLog::new();
        log.set_partial("r0a", "uh");
        log.set_final("r0a", "  ");
        assert!(log.lines().is_empty());
        assert_eq!(log.bytes(), 0);
    }

    #[test]
    fn caps_lines_and_bytes() {
        let mut log = CaptionLog::new();
        for i in 0..(MAX_LINES + 50) {
            log.set_final("r0a", &format!("line {i}"));
        }
        assert_eq!(log.lines().len(), MAX_LINES);
        assert_eq!(log.lines()[0].text.as_str(), "line 50");
        let big = "x".repeat(MAX_BYTES / 4);
        for _ in 0..8 {
            log.set_final("r0a", &big);
        }
        assert!(log.bytes() <= MAX_BYTES);
    }

    #[test]
    fn clear_wipes_everything() {
        let mut log = CaptionLog::new();
        log.set_final("r0a", "secret plans");
        let v = log.version();
        log.clear();
        assert!(log.lines().is_empty());
        assert_eq!(log.bytes(), 0);
        assert!(log.version() > v);
        assert!(!log.to_json(0).contains("secret"));
    }

    #[test]
    fn translations_attach_to_final_lines() {
        let mut log = CaptionLog::new();
        log.set_partial("r0a", "good");
        let seq = log.set_final("r0a", "Good morning.").unwrap();
        log.set_translation(seq, "Buenos días.");
        assert_eq!(
            log.lines()[0].translated.as_deref().map(String::as_str),
            Some("Buenos días.")
        );
        assert_eq!(log.bytes(), "Good morning.".len() + "Buenos días.".len());
        let json = log.to_json(0);
        assert!(
            json.contains("\"translated\":\"Buenos días.\""),
            "{}",
            &*json
        );
        // An open line takes no translation; a missing one is skipped.
        log.set_partial("r1a", "hel");
        let open = log.lines()[1].seq;
        log.set_translation(open, "hola");
        log.set_translation(999, "nada");
        assert!(log.lines()[1].translated.is_none());
        assert!(!log.to_json(0).contains("hola"));
        log.clear();
        assert_eq!(log.bytes(), 0);
    }

    #[test]
    fn untranslated_lines_have_no_translated_key() {
        let mut log = CaptionLog::new();
        log.set_final("r0a", "a");
        assert!(!log.to_json(0).contains("translated"));
    }

    #[test]
    fn json_from_seq() {
        let mut log = CaptionLog::new();
        log.set_final("r0a", "a");
        log.set_final("r0a", "b");
        let json = log.to_json(1);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let lines = v["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0]["text"], "b");
        assert_eq!(lines[0]["final"], true);
        assert_eq!(lines[0]["slot"], "r0a");
    }
}
