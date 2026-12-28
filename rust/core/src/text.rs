//! Text a member wrote, made safe to show on one line.

fn name_bad(c: char) -> bool {
    matches!(c,
        '\u{0000}'..='\u{001F}' | '\u{007F}'..='\u{009F}' | '\u{061C}' | '\u{200B}'
        | '\u{200D}' | '\u{200E}' | '\u{200F}' | '\u{2028}' | '\u{2029}'
        | '\u{202A}'..='\u{202E}' | '\u{2060}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// Controls, bidi overrides, line breaks, joiners and invisible characters
/// become U+FFFD (chatEnvelope.ts `neutraliseName`).
pub fn neutralise_name(s: &str) -> String {
    s.chars()
        .map(|c| if name_bad(c) { '\u{FFFD}' } else { c })
        .collect()
}
