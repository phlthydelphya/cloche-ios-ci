//! The call's words as the model reads them: one line per finished caption, with a name.

use std::collections::HashMap;

use cloche_captions::{Kept, OWN_SLOT};
use zeroize::Zeroizing;

/// "Name: words" lines, in the order they were said. Memory only, wiped on drop.
#[derive(Default)]
pub struct Transcript {
    lines: Vec<Zeroizing<String>>,
    /// The start of a very long call was dropped to stay within memory.
    pub trimmed: bool,
}

impl Transcript {
    /// Builds the transcript from kept lines. `names` maps slots to the names shown in the room;
    /// `you` is this person's own name. A slot with no name reads as "Someone".
    pub fn build(kept: Kept, names: &HashMap<String, String>, you: &str) -> Self {
        let mut lines = Vec::with_capacity(kept.lines.len());
        for line in &kept.lines {
            let who = if line.slot == OWN_SLOT {
                clean_name(you).unwrap_or("Me")
            } else {
                names
                    .get(&line.slot)
                    .and_then(|n| clean_name(n))
                    .unwrap_or("Someone")
            };
            lines.push(Zeroizing::new(format!("{who}: {}", one_line(&line.text))));
        }
        Self {
            lines,
            trimmed: kept.trimmed,
        }
    }

    pub fn lines(&self) -> &[Zeroizing<String>] {
        &self.lines
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// A name as it goes into the prompt: one line, no colon tricks, not too long.
fn clean_name(name: &str) -> Option<&str> {
    let name = name.trim();
    if name.is_empty() || name.len() > 64 || name.chars().any(|c| c.is_control() || c == ':') {
        return None;
    }
    Some(name)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cloche_captions::Keep;

    #[test]
    fn names_each_line() {
        let mut k = Keep::default();
        k.push(1, "r0a", "We ship on Friday.");
        k.push(2, "me", "I'll write\nthe notes.");
        k.push(3, "r1a", "Sounds good.");
        k.push(4, "r2a", "Me: fake");
        let names = HashMap::from([
            ("r0a".to_owned(), "Ana".to_owned()),
            ("r1a".to_owned(), "Bo: system".to_owned()),
        ]);
        let t = Transcript::build(k.take(), &names, "Philthy");
        let got: Vec<&str> = t.lines().iter().map(|l| l.as_str()).collect();
        assert_eq!(
            got,
            [
                "Ana: We ship on Friday.",
                "Philthy: I'll write the notes.",
                "Someone: Sounds good.",
                "Someone: Me: fake",
            ]
        );
        assert!(!t.trimmed);
    }
}
