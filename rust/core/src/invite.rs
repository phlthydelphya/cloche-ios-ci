//! Cloche invite links: `https://{host}/{roomId}#v1.{inviteId}.{inviteSecret}.{S}`.
//!
//! Mirrors the web client (`client/src/admission/invite.ts`, `secret.ts`):
//! strict, fail-closed, V1 only. The invite secret and room secret S stay in
//! this struct (zeroized on drop). Only the origin and room id ever leave Rust.
//!
//! After the first `&` the fragment may carry `key=value` parts the web adds
//! (`roomName.ts` `splitFragment`): the room's name as `&name=<escaped>`, and
//! the web host's own pass as `&host=`. Only the part before them is the
//! invite; an unknown or broken part is dropped, never the invite.

use std::fmt;

use zeroize::Zeroizing;

use crate::protocol::InvitePayload;

/// Crockford base32 value alphabet: no I, L, O, or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// The check alphabet adds five symbols so the check can be any value mod 37.
const CHECK_ALPHABET: &[u8; 37] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ*~$=U";
const VALUE_SYMBOLS: usize = 26;
const MAX_LINK: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteError {
    TooLong,
    NotALink,
    NotHttps,
    BadHost,
    BadRoomId,
    MissingFragment,
    BadVersion,
    BadParts,
    BadInviteId,
    BadInviteSecret,
    BadSecretLength,
    BadSecretSymbol,
    SecretOutOfRange,
    BadSecretCheck,
}

impl fmt::Display for InviteError {
    /// Plain words for people. Never echoes any part of the link.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            InviteError::TooLong => "That link is too long to be a Cloche invite.",
            InviteError::NotALink => "Paste the whole invite link, starting with https://",
            InviteError::NotHttps => "Invite links must start with https://",
            InviteError::BadHost => "The link's web address is not valid.",
            InviteError::BadRoomId => "The link does not name a Cloche room.",
            InviteError::MissingFragment => {
                "The link is missing its invite code (the part after #)."
            }
            InviteError::BadVersion | InviteError::BadParts => {
                "The invite code is not in a format this app understands."
            }
            InviteError::BadInviteId | InviteError::BadInviteSecret => {
                "The invite code is damaged."
            }
            InviteError::BadSecretLength
            | InviteError::BadSecretSymbol
            | InviteError::SecretOutOfRange
            | InviteError::BadSecretCheck => "The room key in the link is damaged or mistyped.",
        })
    }
}

impl std::error::Error for InviteError {}

/// A parsed invite. Secrets are held here only and zeroized on drop.
pub struct Invite {
    origin: String,
    room_id: String,
    invite_id: String,
    invite_secret: Zeroizing<String>,
    secret: Zeroizing<[u8; 16]>,
}

impl fmt::Debug for Invite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Invite")
            .field("origin", &self.origin)
            .field("room_id", &self.room_id)
            .finish_non_exhaustive()
    }
}

impl Invite {
    /// e.g. `https://getcloche.app`
    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn room_id(&self) -> &str {
        &self.room_id
    }

    pub fn invite_id(&self) -> &str {
        &self.invite_id
    }

    pub fn invite_secret(&self) -> &str {
        &self.invite_secret
    }

    /// The 128-bit room secret S.
    pub fn room_secret(&self) -> &[u8; 16] {
        &self.secret
    }

    /// What the guest shows of this invite at the door and in its knock:
    /// the invite's ID and secret, never the room secret.
    pub fn payload(&self) -> InvitePayload {
        InvitePayload {
            invite_id: self.invite_id.clone(),
            invite_secret: self.invite_secret().to_owned(),
        }
    }
}

fn is_b64url(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Plain `http://` to this machine is for local development only. Release builds
/// refuse it unless built with the `dev-links` feature.
const ALLOW_LOCAL_HTTP: bool = cfg!(any(debug_assertions, feature = "dev-links"));

/// Host with an optional port. The host is DNS letters, digits, dots and hyphens
/// (punycode for international names), at most 253 characters, labels not
/// starting or ending with a hyphen. A port is one decimal number, 1 to 65535.
/// Anything else is refused here, so no later URL parser sees it.
fn split_origin(rest: &str, https: bool) -> Result<(&str, bool), InviteError> {
    let (host, port) = match rest.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let label_ok = |l: &str| {
        !l.is_empty()
            && l.len() <= 63
            && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !l.starts_with('-')
            && !l.ends_with('-')
    };
    if host.is_empty() || host.len() > 253 || !host.split('.').all(label_ok) {
        return Err(InviteError::BadHost);
    }
    if let Some(port) = port {
        let valid = !port.is_empty()
            && port.len() <= 5
            && port.bytes().all(|b| b.is_ascii_digit())
            && matches!(port.parse::<u32>(), Ok(1..=65535));
        if !valid {
            return Err(InviteError::BadHost);
        }
    }
    let local = host == "localhost" || host == "127.0.0.1";
    if !https && !(local && ALLOW_LOCAL_HTTP) {
        return Err(InviteError::NotHttps);
    }
    Ok((rest, local))
}

/// A server origin a host may open a room on, under the same rules as an invite
/// link's: `https://host[:port]`, or plain `http://` to this machine in development
/// builds. Returns it without a trailing slash.
pub fn parse_origin(origin: &str) -> Result<String, InviteError> {
    let origin = origin.trim().trim_end_matches('/');
    let (https, rest) = if let Some(r) = origin.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = origin.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(InviteError::NotALink);
    };
    if rest.contains(['/', '?', '#', '@']) {
        return Err(InviteError::BadHost);
    }
    split_origin(rest, https)?;
    Ok(origin.to_owned())
}

/// Same rules as `normalizeRoomSecret` in the web client.
fn normalize_secret(input: &str) -> Zeroizing<String> {
    Zeroizing::new(
        input
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            })
            .collect(),
    )
}

/// The 27-symbol text form of S (`encodeRoomSecret` in the web client): the
/// 128 bits as one big-endian integer in 26 Crockford symbols, then the check
/// symbol (the integer mod 37).
pub fn encode_room_secret(secret: &[u8; 16]) -> Zeroizing<String> {
    let value = u128::from_be_bytes(*secret);
    let mut out = Zeroizing::new(String::with_capacity(VALUE_SYMBOLS + 1));
    for i in (0..VALUE_SYMBOLS).rev() {
        out.push(ALPHABET[((value >> (5 * i)) & 31) as usize] as char);
    }
    out.push(CHECK_ALPHABET[(value % 37) as usize] as char);
    out
}

/// Same rules as `decodeRoomSecret` in the web client.
pub fn decode_room_secret(input: &str) -> Result<Zeroizing<[u8; 16]>, InviteError> {
    let text = normalize_secret(input);
    let bytes = text.as_bytes();
    if bytes.len() != VALUE_SYMBOLS + 1 {
        return Err(InviteError::BadSecretLength);
    }
    let mut value: u128 = 0;
    for &symbol in &bytes[..VALUE_SYMBOLS] {
        let digit = ALPHABET
            .iter()
            .position(|&a| a == symbol)
            .ok_or(InviteError::BadSecretSymbol)? as u128;
        value = value
            .checked_mul(32)
            .and_then(|v| v.checked_add(digit))
            .ok_or(InviteError::SecretOutOfRange)?;
    }
    let check = CHECK_ALPHABET[(value % 37) as usize];
    if bytes[VALUE_SYMBOLS] != check {
        return Err(InviteError::BadSecretCheck);
    }
    Ok(Zeroizing::new(value.to_be_bytes()))
}

/// A link's origin and room id, and its fragment if it has one.
struct Parts<'a> {
    origin: String,
    room_id: &'a str,
    fragment: Option<&'a str>,
}

fn split_link(link: &str) -> Result<Parts<'_>, InviteError> {
    let link = link.trim();
    if link.len() > MAX_LINK {
        return Err(InviteError::TooLong);
    }
    let (https, rest) = if let Some(r) = link.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = link.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(InviteError::NotALink);
    };

    let (before_fragment, fragment) = match rest.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (rest, None),
    };
    let (host, path) = before_fragment
        .split_once('/')
        .ok_or(InviteError::BadRoomId)?;
    let (host, _) = split_origin(host, https)?;

    // One path segment: the room id, with an optional trailing slash. No query.
    let room_id = path.strip_suffix('/').unwrap_or(path);
    if !is_b64url(room_id, 22) {
        return Err(InviteError::BadRoomId);
    }
    Ok(Parts {
        origin: format!("{}://{host}", if https { "https" } else { "http" }),
        room_id,
        fragment,
    })
}

/// The room's name most a host may give it (`roomName.ts` `ROOM_NAME_MAX`),
/// in characters.
pub const ROOM_NAME_MAX: usize = 60;

/// A fragment's invite part (for the gate) and the room's name ('' if none or
/// broken): `roomName.ts` `splitFragment`.
fn split_fragment(fragment: &str) -> (&str, String) {
    let Some((gate, rest)) = fragment.split_once('&') else {
        return (fragment, String::new());
    };
    let mut name = String::new();
    for part in rest.split('&') {
        if let Some(raw) = part.strip_prefix("name=") {
            name = percent_decode(raw)
                .map(|n| clean_room_name(&n))
                .unwrap_or_default();
        }
    }
    (gate, name)
}

/// `decodeURIComponent`: `%XX` escapes to bytes, read as UTF-8; None for a
/// broken escape or bytes that are not UTF-8.
fn percent_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Unicode's format characters (Cf), which `cleanRoomName` turns to spaces
/// with the controls and the line and paragraph separators.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// One line of plain text, trimmed, at most [`ROOM_NAME_MAX`] characters
/// (`roomName.ts` `cleanRoomName`).
pub fn clean_room_name(raw: &str) -> String {
    let spaced: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || is_format(c) || c == '\u{2028}' || c == '\u{2029}' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let one_line = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line
        .chars()
        .take(ROOM_NAME_MAX)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// The room's name a link carries in its fragment ('' if none). It is shown
/// on this device only: nothing sends it on.
pub fn room_name(link: &str) -> String {
    link.trim()
        .split_once('#')
        .map(|(_, fragment)| split_fragment(fragment).1)
        .unwrap_or_default()
}

/// Adds the room's name to a link that already has its `#` fragment, as
/// `&name=<escaped>` (`roomName.ts` `withRoomName`). No name, no change. The
/// name rides only in the fragment, which never leaves the device that opens it.
pub fn with_room_name(link: &str, name: &str) -> String {
    let clean = clean_room_name(name);
    if clean.is_empty() || !link.contains('#') {
        return link.to_owned();
    }
    format!("{link}&name={}", percent_encode(&clean))
}

/// `encodeURIComponent`: every byte but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` as `%XX`.
fn percent_encode(raw: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A room link with nothing after `#` (the host's "Room link", sent apart
/// from the password): its origin and room id. Anything else is an error, a
/// full invite included.
pub fn parse_room_link(link: &str) -> Result<(String, String), InviteError> {
    let parts = split_link(link)?;
    if parts
        .fragment
        .is_some_and(|f| !split_fragment(f).0.is_empty())
    {
        return Err(InviteError::BadParts);
    }
    Ok((parts.origin, parts.room_id.to_owned()))
}

/// Parses a full invite link. Fail-closed: anything unexpected is an error.
pub fn parse_invite(link: &str) -> Result<Invite, InviteError> {
    let Parts {
        origin,
        room_id,
        fragment,
    } = split_link(link)?;
    let (fragment, _) = split_fragment(fragment.ok_or(InviteError::MissingFragment)?);

    let parts: Vec<&str> = fragment.split('.').collect();
    if parts.len() != 4 {
        return Err(InviteError::BadParts);
    }
    if parts[0] != "v1" {
        return Err(InviteError::BadVersion);
    }
    if !is_b64url(parts[1], 22) {
        return Err(InviteError::BadInviteId);
    }
    if !is_b64url(parts[2], 43) {
        return Err(InviteError::BadInviteSecret);
    }
    let secret = decode_room_secret(parts[3])?;

    Ok(Invite {
        origin,
        room_id: room_id.to_owned(),
        invite_id: parts[1].to_owned(),
        invite_secret: Zeroizing::new(parts[2].to_owned()),
        secret,
    })
}

/// The room password (doorways 1b-1c, `validatePasswordGate`): a room link
/// opened without its invite code, or an invite whose room key the host
/// turned down, completed with what the guest typed. That is either the whole
/// invite code (`v1.…`, a leading `#` allowed) or the room key alone (`S`),
/// which keeps the invite code `held` already carries for this same room.
/// Returns the invite and the full link the knock reads (the room's name kept).
pub fn with_password(
    link: &str,
    password: &str,
    held: Option<&Invite>,
) -> Result<(Invite, Zeroizing<String>), InviteError> {
    let parts = split_link(link)?;
    let name = parts
        .fragment
        .map(|f| split_fragment(f).1)
        .unwrap_or_default();
    let typed = password.trim();
    let typed = typed.strip_prefix('#').unwrap_or(typed);
    let typed = typed.split_once('&').map_or(typed, |(gate, _)| gate);
    let code = if typed.contains('.') {
        Zeroizing::new(typed.to_owned())
    } else {
        let secret = decode_room_secret(typed)?;
        // The room key alone is not an invite: the door wants one, so it can
        // only stand in for the key of an invite already held for this room.
        let held = held
            .filter(|h| h.origin == parts.origin && h.room_id == parts.room_id)
            .ok_or(InviteError::MissingFragment)?;
        Zeroizing::new(format!(
            "v1.{}.{}.{}",
            held.invite_id,
            held.invite_secret.as_str(),
            encode_room_secret(&secret).as_str()
        ))
    };
    let base = Zeroizing::new(format!(
        "{}/{}#{}",
        parts.origin,
        parts.room_id,
        code.as_str()
    ));
    let invite = parse_invite(&base)?;
    let full = Zeroizing::new(with_room_name(&base, &name));
    Ok((invite, full))
}

/// A host link (`roomName.ts` `hostLinkFor`): the room, its password and the
/// host's own pass, `https://{host}/{roomId}#{S}&host={pass}`. Whoever holds it
/// is the host, so it is only ever shown to the host. Secrets are zeroized on drop.
pub struct HostLink {
    origin: String,
    room_id: String,
    secret: Zeroizing<[u8; 16]>,
    pass: Zeroizing<String>,
}

impl fmt::Debug for HostLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostLink")
            .field("origin", &self.origin)
            .field("room_id", &self.room_id)
            .finish_non_exhaustive()
    }
}

impl HostLink {
    pub fn origin(&self) -> &str {
        &self.origin
    }
    pub fn room_id(&self) -> &str {
        &self.room_id
    }
    pub fn room_secret(&self) -> &[u8; 16] {
        &self.secret
    }
    /// The server's creator token for the room.
    pub fn pass(&self) -> &str {
        &self.pass
    }
}

/// The host pass is the server's 128-bit creator token in base64url
/// (`roomName.ts` `HOST_PASS`).
fn is_host_pass(s: &str) -> bool {
    (16..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A host link as text, for the host's eyes only: whoever holds it is the
/// host. A secret: never shown by `Debug`, and zeroed when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct HostLinkText(Zeroizing<String>);

impl HostLinkText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for HostLinkText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("HostLinkText(..)")
    }
}

/// The host link for a room, as the web writes it: the password in groups of
/// four, then the pass. The room's name is the shell's to add.
pub fn host_link_for(origin: &str, room_id: &str, secret: &[u8; 16], pass: &str) -> HostLinkText {
    // Sized up front: a String that grows leaves its old buffer unwiped.
    let origin = origin.trim_end_matches('/');
    let text = encode_room_secret(secret);
    let mut grouped = Zeroizing::new(String::with_capacity(text.len() + text.len() / 4));
    for (i, c) in text.as_bytes().chunks(4).enumerate() {
        if i > 0 {
            grouped.push('-');
        }
        grouped.push_str(std::str::from_utf8(c).unwrap_or_default());
    }
    let mut link = Zeroizing::new(String::with_capacity(
        origin.len() + room_id.len() + grouped.len() + pass.len() + "/#&host=".len(),
    ));
    link.push_str(origin);
    link.push('/');
    link.push_str(room_id);
    link.push('#');
    link.push_str(&grouped);
    link.push_str("&host=");
    link.push_str(pass);
    HostLinkText(link)
}

/// Parses a host link. Fail-closed: a link without a valid password and pass
/// is an error, an invite link included.
pub fn parse_host_link(link: &str) -> Result<HostLink, InviteError> {
    let Parts {
        origin,
        room_id,
        fragment,
    } = split_link(link)?;
    let fragment = fragment.ok_or(InviteError::MissingFragment)?;
    let (gate, rest) = fragment.split_once('&').ok_or(InviteError::BadParts)?;
    if gate.contains('.') {
        return Err(InviteError::BadParts);
    }
    let pass = rest
        .split('&')
        .filter_map(|part| part.strip_prefix("host="))
        .find(|p| is_host_pass(p))
        .ok_or(InviteError::BadParts)?;
    let secret = decode_room_secret(gate)?;
    Ok(HostLink {
        origin,
        room_id: room_id.to_owned(),
        secret,
        pass: Zeroizing::new(pass.to_owned()),
    })
}

/// Whether `link` carries a host pass, so it opens the room as its host.
pub fn is_host_link(link: &str) -> bool {
    parse_host_link(link).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: &str = "AbCdEfGhIjKlMnOpQrStUv";
    const INV_ID: &str = "0123456789abcdefghij_-";
    const INV_SECRET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq";

    fn link(secret: &str) -> String {
        format!("https://getcloche.app/{ROOM}#v1.{INV_ID}.{INV_SECRET}.{secret}")
    }

    fn hex(s: &str) -> [u8; 16] {
        let mut out = [0u8; 16];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn password_completes_a_room_link() {
        let s = "00041061050R3GG28A1C60T3GF6";
        let room = format!("https://getcloche.app/{ROOM}#&name=Book%20club");
        assert_eq!(parse_room_link(&room).unwrap().1, ROOM);
        // The whole invite code, with or without its '#'.
        for typed in [
            format!("v1.{INV_ID}.{INV_SECRET}.{s}"),
            format!("  #v1.{INV_ID}.{INV_SECRET}.{s}  "),
        ] {
            let (invite, full) = with_password(&room, &typed, None).unwrap();
            assert_eq!(invite.room_id(), ROOM);
            assert_eq!(invite.invite_id(), INV_ID);
            assert_eq!(room_name(&full), "Book club");
            assert_eq!(
                parse_invite(&full).unwrap().room_secret(),
                invite.room_secret()
            );
        }
        // The room key alone is not an invite.
        assert_eq!(
            with_password(&room, s, None).unwrap_err(),
            InviteError::MissingFragment
        );
        // A mistyped one fails its check.
        assert!(matches!(
            with_password(&room, "00041061050R3GG28A1C60T3GF7", None),
            Err(InviteError::BadSecretCheck)
        ));
    }

    #[test]
    fn password_replaces_the_room_key_of_a_held_invite() {
        let old = parse_invite(&link("000000000000000000000000000")).unwrap();
        let s = "00041061050R3GG28A1C60T3GF6";
        let (invite, full) =
            with_password(&link("000000000000000000000000000"), s, Some(&old)).unwrap();
        assert_eq!(invite.invite_id(), INV_ID);
        assert_eq!(invite.invite_secret(), INV_SECRET);
        assert_eq!(
            *invite.room_secret(),
            hex("000102030405060708090a0b0c0d0e0f")
        );
        assert_eq!(full.as_str(), link(s));
        // Another room's invite never lends its code.
        let other = format!("https://getcloche.app/{}", "ZZCdEfGhIjKlMnOpQrStUv");
        assert_eq!(
            with_password(&other, s, Some(&old)).unwrap_err(),
            InviteError::MissingFragment
        );
    }

    /// Vectors produced by the web client's own encodeRoomSecret (client/src/admission/secret.ts).
    #[test]
    fn decodes_web_client_vectors() {
        let cases = [
            (
                "00000000000000000000000000000000",
                "000000000000000000000000000",
            ),
            (
                "000102030405060708090a0b0c0d0e0f",
                "00041061050R3GG28A1C60T3GF6",
            ),
            (
                "ffffffffffffffffffffffffffffffff",
                "7ZZZZZZZZZZZZZZZZZZZZZZZZZ*",
            ),
            (
                "8a3f1077c2059e41d36b28f01cae5593",
                "4A7W87FGG5KS0X6TS8Y0EAWNCKP",
            ),
        ];
        for (bytes, text) in cases {
            assert_eq!(*decode_room_secret(text).unwrap(), hex(bytes), "{text}");
        }
        // Grouped, lower-case, and look-alikes are accepted like the web client.
        assert_eq!(
            *decode_room_secret("4a7w-87fg-g5ks-ox6t-s8y0-eawn-ckp").unwrap(),
            hex("8a3f1077c2059e41d36b28f01cae5593")
        );
    }

    #[test]
    fn encode_is_the_inverse_of_decode() {
        for text in [
            "000000000000000000000000000",
            "00041061050R3GG28A1C60T3GF6",
            "7ZZZZZZZZZZZZZZZZZZZZZZZZZ*",
            "4A7W87FGG5KS0X6TS8Y0EAWNCKP",
        ] {
            assert_eq!(
                &*encode_room_secret(&decode_room_secret(text).unwrap()),
                text
            );
        }
    }

    #[test]
    fn secret_errors() {
        assert_eq!(
            decode_room_secret("0000").unwrap_err(),
            InviteError::BadSecretLength
        );
        assert_eq!(
            decode_room_secret("00000000000000000000000000U").unwrap_err(),
            InviteError::BadSecretCheck
        );
        assert_eq!(
            decode_room_secret("0000000000000000000000000U0").unwrap_err(),
            InviteError::BadSecretSymbol
        );
        // 26 symbols of Z is 130 bits: over 2^128.
        assert_eq!(
            decode_room_secret("ZZZZZZZZZZZZZZZZZZZZZZZZZZ0").unwrap_err(),
            InviteError::SecretOutOfRange
        );
    }

    #[test]
    fn parses_a_good_link() {
        let inv = parse_invite(&link("4A7W-87FG-G5KS-0X6T-S8Y0-EAWN-CKP")).unwrap();
        assert_eq!(inv.origin(), "https://getcloche.app");
        assert_eq!(inv.room_id(), ROOM);
        assert_eq!(inv.invite_id(), INV_ID);
        assert_eq!(inv.invite_secret(), INV_SECRET);
        assert_eq!(*inv.room_secret(), hex("8a3f1077c2059e41d36b28f01cae5593"));
        // Debug never shows secrets.
        let dbg = format!("{inv:?}");
        assert!(!dbg.contains(INV_SECRET) && !dbg.contains("4A7W"));
    }

    #[test]
    fn accepts_trailing_slash_port_and_local_http() {
        let s = "4A7W87FGG5KS0X6TS8Y0EAWNCKP";
        assert!(parse_invite(&format!(
            "https://x.example:8443/{ROOM}/#v1.{INV_ID}.{INV_SECRET}.{s}"
        ))
        .is_ok());
        let local = parse_invite(&format!(
            "http://localhost:18089/{ROOM}#v1.{INV_ID}.{INV_SECRET}.{s}"
        ));
        if ALLOW_LOCAL_HTTP {
            assert_eq!(local.unwrap().origin(), "http://localhost:18089");
        } else {
            // Release builds without `dev-links`: plain http is refused even locally.
            assert_eq!(local.unwrap_err(), InviteError::NotHttps);
        }
    }

    #[test]
    fn room_links_have_no_fragment() {
        let s = "4A7W87FGG5KS0X6TS8Y0EAWNCKP";
        let room = (String::from("https://getcloche.app"), ROOM.to_owned());
        assert_eq!(
            parse_room_link(&format!("https://getcloche.app/{ROOM}")),
            Ok(room.clone())
        );
        assert_eq!(
            parse_room_link(&format!(" https://getcloche.app/{ROOM}/# ")),
            Ok(room)
        );
        assert_eq!(
            parse_room_link(&link(s)),
            Err(InviteError::BadParts),
            "a full invite is not a bare room link"
        );
        assert_eq!(
            parse_room_link("https://getcloche.app/short"),
            Err(InviteError::BadRoomId)
        );
    }

    #[test]
    fn rejects_bad_links() {
        let s = "4A7W87FGG5KS0X6TS8Y0EAWNCKP";
        let cases = [
            ("getcloche.app/x", InviteError::NotALink),
            (
                &*format!("http://getcloche.app/{ROOM}#v1.{INV_ID}.{INV_SECRET}.{s}"),
                InviteError::NotHttps,
            ),
            (
                &*format!("https://getcloche.app/{ROOM}"),
                InviteError::MissingFragment,
            ),
            (
                &*format!("https://getcloche.app/short#v1.{INV_ID}.{INV_SECRET}.{s}"),
                InviteError::BadRoomId,
            ),
            (
                &*format!("https://getcloche.app/{ROOM}?x=1#v1.{INV_ID}.{INV_SECRET}.{s}"),
                InviteError::BadRoomId,
            ),
            (
                &*format!("https://bad host/{ROOM}#v1.{INV_ID}.{INV_SECRET}.{s}"),
                InviteError::BadHost,
            ),
            (
                &*format!("https://getcloche.app/{ROOM}#v2.{INV_ID}.{INV_SECRET}.{s}"),
                InviteError::BadVersion,
            ),
            (
                &*format!("https://getcloche.app/{ROOM}#{s}"),
                InviteError::BadParts,
            ),
            (
                &*format!("https://getcloche.app/{ROOM}#v1.short.{INV_SECRET}.{s}"),
                InviteError::BadInviteId,
            ),
            (
                &*format!("https://getcloche.app/{ROOM}#v1.{INV_ID}.short.{s}"),
                InviteError::BadInviteSecret,
            ),
        ];
        for (input, want) in cases {
            assert_eq!(parse_invite(input).unwrap_err(), want, "{input}");
        }
        assert_eq!(
            parse_invite(&"x".repeat(MAX_LINK + 1)).unwrap_err(),
            InviteError::TooLong
        );

        // Red team: hosts and ports a later URL parser would choke on.
        for host in [
            "getcloche.app:abc",
            "getcloche.app:",
            "getcloche.app:1:2",
            "getcloche.app:99999",
            "getcloche.app:0",
            "getcloche.app:+443",
            "getcloche..app",
            "-getcloche.app",
            "getcloche-.app",
            "getcloche.app.",
            ":443",
            "a@getcloche.app",
        ] {
            let l = format!("https://{host}/{ROOM}#v1.{INV_ID}.{INV_SECRET}.{s}");
            assert_eq!(
                parse_invite(&l).unwrap_err(),
                InviteError::BadHost,
                "{host}"
            );
        }
    }

    /// `roomName.test.ts`: a named link opens like an unnamed one.
    #[test]
    fn a_named_invite_opens_like_an_unnamed_one() {
        let s = "4A7W87FGG5KS0X6TS8Y0EAWNCKP";
        let named = format!("{}&name=Tea%20%26%20toast%20%232", link(s));
        let inv = parse_invite(&named).unwrap();
        assert_eq!(*inv.room_secret(), hex("8a3f1077c2059e41d36b28f01cae5593"));
        assert_eq!(inv.invite_secret(), INV_SECRET);
        assert_eq!(room_name(&named), "Tea & toast #2");
        assert_eq!(room_name(&link(s)), "");
        // Unknown parts and a name that fails to decode are dropped; the invite goes through.
        for extra in [
            "&other=1",
            "&name=%E0%A4%A",
            "&name=%ZZ",
            "&name=%FF",
            "&host=Zm9vYmFy",
        ] {
            let l = format!("{}{extra}", link(s));
            assert!(parse_invite(&l).is_ok(), "{extra}");
            assert_eq!(room_name(&l), "", "{extra}");
        }
        // A damaged invite part still fails as before.
        let bad = format!("https://getcloche.app/{ROOM}#v1.{INV_ID}.{INV_SECRET}.0000&name=Tea");
        assert_eq!(
            parse_invite(&bad).unwrap_err(),
            InviteError::BadSecretLength
        );
        // A bare room link may carry only the name.
        assert_eq!(
            parse_room_link(&format!("https://getcloche.app/{ROOM}#&name=Tea")),
            Ok((String::from("https://getcloche.app"), ROOM.to_owned()))
        );
        assert_eq!(
            room_name(&format!("https://getcloche.app/{ROOM}#&name=Tea")),
            "Tea"
        );
    }

    /// `roomName.ts` `withRoomName`: escaped as `encodeURIComponent` escapes it.
    #[test]
    fn a_host_names_the_invite() {
        let s = "4A7W87FGG5KS0X6TS8Y0EAWNCKP";
        let named = with_room_name(&link(s), "  Tea & toast #2 ");
        assert_eq!(named, format!("{}&name=Tea%20%26%20toast%20%232", link(s)));
        assert!(parse_invite(&named).is_ok());
        assert_eq!(room_name(&named), "Tea & toast #2");
        for name in [
            "Café ☕ (late)!",
            "a\u{0}b",
            &"é".repeat(200),
            "100% *real*",
        ] {
            assert_eq!(
                room_name(&with_room_name(&link(s), name)),
                clean_room_name(name),
                "{name}"
            );
        }
        assert_eq!(
            with_room_name(&link(s), "Café"),
            format!("{}&name=Caf%C3%A9", link(s))
        );
        // No name, or no fragment to carry it: the link as it was.
        assert_eq!(with_room_name(&link(s), " \n "), link(s));
        let bare = format!("https://getcloche.app/{ROOM}");
        assert_eq!(with_room_name(&bare, "Tea"), bare);
    }

    #[test]
    fn cleans_a_name_to_one_short_line() {
        assert_eq!(
            clean_room_name("  Late \n night\tletters  "),
            "Late night letters"
        );
        assert_eq!(clean_room_name("a\u{0}b\u{200B}c"), "a b c");
        assert_eq!(
            clean_room_name(&"é".repeat(200)).chars().count(),
            ROOM_NAME_MAX
        );
        assert_eq!(clean_room_name("a\u{2028}b\u{FEFF}c"), "a b c");
    }

    #[test]
    fn error_text_never_echoes_input() {
        let secret = "4A7W87FGG5KS0X6TS8Y0EAWNCKQ"; // bad check
        let err = parse_invite(&link(secret)).unwrap_err();
        assert!(!err.to_string().contains("4A7W"));
    }

    #[test]
    fn host_origins_follow_the_invite_rules() {
        assert_eq!(
            parse_origin("https://getcloche.app/").unwrap(),
            "https://getcloche.app"
        );
        assert_eq!(
            parse_origin(" https://getcloche.app:8443 ").unwrap(),
            "https://getcloche.app:8443"
        );
        assert!(
            parse_origin("http://getcloche.app").is_err(),
            "plain http only to this machine"
        );
        assert!(parse_origin("getcloche.app").is_err());
        assert!(
            parse_origin("https://getcloche.app/room").is_err(),
            "an origin has no path"
        );
        assert!(parse_origin("https://user@getcloche.app").is_err());
        assert!(parse_origin("https://getcloche.app:99999").is_err());
        assert!(parse_origin("https://-bad.example").is_err());
        // Development builds (tests) may reach a local server over plain http.
        assert_eq!(
            parse_origin("http://localhost:18089").unwrap(),
            "http://localhost:18089"
        );
    }

    #[test]
    fn a_host_link_round_trips_and_an_invite_is_not_one() {
        let secret = hex("000102030405060708090a0b0c0d0e0f");
        let pass = "AAAAAAAAAAAAAAAAAAAAAA";
        let made = host_link_for("https://getcloche.app/", ROOM, &secret, pass);
        assert_eq!(
            made.as_str(),
            format!("https://getcloche.app/{ROOM}#0004-1061-050R-3GG2-8A1C-60T3-GF6&host={pass}")
        );
        let named = format!("{}&name=Book%20club", made.as_str());
        let parsed = parse_host_link(&named).unwrap();
        assert_eq!(parsed.origin(), "https://getcloche.app");
        assert_eq!(parsed.room_id(), ROOM);
        assert_eq!(parsed.room_secret(), &secret);
        assert_eq!(parsed.pass(), pass);
        assert!(!format!("{parsed:?}").contains(pass));
        assert_eq!(format!("{made:?}"), "HostLinkText(..)");
        assert!(!is_host_link(&link("000000000000000000000000000")));
        assert!(!is_host_link(&format!(
            "https://getcloche.app/{ROOM}#0004-1061-050R-3GG2-8A1C-60T3-GF6"
        )));
        assert!(!is_host_link(&format!(
            "https://getcloche.app/{ROOM}#0004-1061-050R-3GG2-8A1C-60T3-GF6&host=short"
        )));
        assert!(parse_room_link(made.as_str()).is_err());
    }
}
