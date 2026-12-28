//! The beta gate in front of a Cloche server (deploy/beta-gate in the cloche repo): opening a
//! room needs a beta pass, which a browser holds as the gate's cookie after following the pass
//! link the gate's bot sends (`<origin>/?beta_pass=<pass>`). The native app holds the same pass
//! and sends it as that cookie. Visiting a room needs none.

use std::fmt;

use zeroize::Zeroizing;

/// The gate's cookie, whose value is the pass itself.
pub const COOKIE: &str = "cloche_beta_session";
/// The header the gate marks its refusals with, and the value it gives.
pub const DENY_HEADER: &str = "Cloche-Beta-Gate";
pub const PASS_REQUIRED: &str = "pass-required";

/// A pass: 32 bytes, base64url without padding. A secret: never shown by `Debug`, and
/// zeroed when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct BetaPass(Zeroizing<String>);

impl BetaPass {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for BetaPass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("BetaPass(..)")
    }
}

fn is_pass(t: &str) -> bool {
    t.len() == 43
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The pass in `text`: the bot's link for this `origin` (as `invite::parse_origin` gives it),
/// or the bare pass. `None` for anything else, a link for another server included.
pub fn parse_beta_pass(text: &str, origin: &str) -> Option<BetaPass> {
    let t = text.trim();
    if is_pass(t) {
        return Some(BetaPass(Zeroizing::new(t.to_owned())));
    }
    let rest = t.strip_prefix(origin)?;
    let query = rest.strip_prefix("/?").or_else(|| rest.strip_prefix('?'))?;
    let query = query.split('#').next().unwrap_or_default();
    let mut found = None;
    for pair in query.split('&') {
        if let Some(v) = pair.strip_prefix("beta_pass=") {
            if found.replace(v).is_some() {
                return None; // two passes: neither is trusted
            }
        }
    }
    let v = found?;
    is_pass(v).then(|| BetaPass(Zeroizing::new(v.to_owned())))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASS: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_abcde";
    const ORIGIN: &str = "https://getcloche.app";

    #[test]
    fn reads_the_bots_link_and_a_bare_pass() {
        assert_eq!(PASS.len(), 43);
        let link = format!("{ORIGIN}/?beta_pass={PASS}");
        assert_eq!(parse_beta_pass(&link, ORIGIN).unwrap().as_str(), PASS);
        assert_eq!(
            parse_beta_pass(&format!("  {PASS}\n"), ORIGIN)
                .unwrap()
                .as_str(),
            PASS
        );
        let other = format!("{ORIGIN}/?x=1&beta_pass={PASS}#top");
        assert_eq!(parse_beta_pass(&other, ORIGIN).unwrap().as_str(), PASS);
    }

    #[test]
    fn refuses_anything_else() {
        for bad in [
            String::new(),
            "not a pass".to_owned(),
            PASS[..42].to_owned(),
            format!("{PASS}x"),
            format!("https://evil.example/?beta_pass={PASS}"),
            format!("{ORIGIN}.evil.example/?beta_pass={PASS}"),
            format!("{ORIGIN}/room?beta_pass={PASS}"),
            format!("{ORIGIN}/?beta_pass={PASS}&beta_pass={PASS}"),
            format!("{ORIGIN}/?beta_pass=a+b"),
        ] {
            assert!(parse_beta_pass(&bad, ORIGIN).is_none(), "{bad}");
        }
    }

    #[test]
    fn never_printed() {
        let p = parse_beta_pass(PASS, ORIGIN).unwrap();
        assert!(!format!("{p:?}").contains("AbCd"));
    }
}
