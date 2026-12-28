//! Finding 7 (the web's `receiveSsrcsOf` in `client/app.js` and `staleSsrc`
//! in `client/crypto-worker.js`). When an offer moves an SSRC onto a receive
//! mid, libwebrtc replaces that mid's receive stream but keeps its transform.
//! A frame still in flight from the SSRC the mid no longer carries would
//! become the new stream's decode history; when its timestamp and picture id
//! are ahead of the new source's, every later frame is refused, keyframes
//! included, and the picture freezes. So each mid's current SSRC is set from
//! every offer before it applies, and frames from any other SSRC are dropped.

use std::collections::HashMap;
use std::sync::Mutex;

/// The worker's `MAX_RECEIVE_MIDS`: mids past this many are not filtered.
const MAX_MIDS: usize = 512;
/// The web's `\S{1,64}` for a mid.
const MAX_MID: usize = 64;

/// Each receive mid's current SSRC, shared by the call and its transforms.
#[derive(Debug, Default)]
pub struct ReceiveSsrcs(Mutex<HashMap<String, u32>>);

impl ReceiveSsrcs {
    /// Takes `sdp`'s mids and SSRCs in place of the last offer's.
    pub fn set(&self, sdp: &str) {
        let current = receive_ssrcs_of(sdp)
            .into_iter()
            .filter_map(|(mid, ssrc)| Some((mid, ssrc?)))
            .collect();
        if let Ok(mut map) = self.0.lock() {
            *map = current;
        }
    }

    /// Whether a frame from `ssrc` on `mid` belongs to the mid's current
    /// stream. A mid the offer did not list, or listed without an SSRC, is
    /// not filtered.
    pub fn carries(&self, mid: &str, ssrc: u32) -> bool {
        self.0
            .lock()
            .map_or(true, |map| map.get(mid).is_none_or(|&s| s == ssrc))
    }
}

/// Each m-section's mid and the SSRC it signals: an FID group's media SSRC
/// first, `None` when it signals none. Sections without a mid are skipped.
pub fn receive_ssrcs_of(sdp: &str) -> Vec<(String, Option<u32>)> {
    // Sections start at each m= line after the first line; the session part
    // before them has no mid.
    let mut sections: Vec<Vec<&str>> = Vec::new();
    for (i, line) in sdp.lines().enumerate() {
        if i > 0 && line.starts_with("m=") {
            sections.push(Vec::new());
        }
        if let Some(section) = sections.last_mut() {
            section.push(line);
        }
    }
    let mut pairs = Vec::new();
    for section in sections {
        let Some(mid) = section.iter().find_map(|l| mid_of(l)) else {
            continue;
        };
        if pairs.len() == MAX_MIDS {
            continue;
        }
        let ssrc = section
            .iter()
            .find_map(|l| ssrc_after(l, "a=ssrc-group:FID "))
            .or_else(|| section.iter().find_map(|l| ssrc_after(l, "a=ssrc:")))
            .and_then(|n| u32::try_from(n).ok());
        pairs.push((mid.to_string(), ssrc));
    }
    pairs
}

/// `^a=mid:(\S{1,64})$`
fn mid_of(line: &str) -> Option<&str> {
    let mid = line.strip_prefix("a=mid:")?;
    let ok = (1..=MAX_MID).contains(&mid.len()) && !mid.chars().any(char::is_whitespace);
    ok.then_some(mid)
}

/// `^<prefix>(\d{1,10})\b`: the first such line's number.
fn ssrc_after(line: &str, prefix: &str) -> Option<u64> {
    let rest = line.strip_prefix(prefix)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let boundary = rest[digits..]
        .chars()
        .next()
        .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
    if !(1..=10).contains(&digits) || !boundary {
        return None;
    }
    rest[..digits].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The web's F7_OFFER (client/app.test.cjs).
    const F7_OFFER: &str = concat!(
        "v=0\r\no=- 1 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n",
        "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:r0a\r\na=ssrc:11 cname:p\r\na=ssrc:11 msid:p p-audio\r\n",
        "m=video 9 UDP/TLS/RTP/SAVPF 100 96\r\na=mid:r0v\r\na=ssrc-group:FID 23 22\r\na=ssrc:22 cname:p\r\na=ssrc:23 cname:p\r\n",
        "m=video 9 UDP/TLS/RTP/SAVPF 100\r\na=mid:r1v\r\na=sendonly\r\n",
        "m=application 9 UDP/DTLS/SCTP webrtc-datachannel\r\nc=IN IP4 0.0.0.0\r\n",
    );

    fn pairs(sdp: &str) -> Vec<(String, Option<u32>)> {
        receive_ssrcs_of(sdp)
    }

    fn want(list: &[(&str, Option<u32>)]) -> Vec<(String, Option<u32>)> {
        list.iter().map(|(m, s)| (m.to_string(), *s)).collect()
    }

    #[test]
    fn each_mid_maps_to_its_media_ssrc_as_the_web() {
        let all = want(&[("r0a", Some(11)), ("r0v", Some(23)), ("r1v", None)]);
        assert_eq!(pairs(F7_OFFER), all);
        assert_eq!(pairs(&F7_OFFER.replace("\r\n", "\n")), all);
        assert_eq!(pairs(""), want(&[]));
    }

    #[test]
    fn out_of_range_ssrcs_and_overlong_mids_as_the_web() {
        let odd = format!(
            "v=0\r\nm=video 9 X 100\r\na=mid:big\r\na=ssrc:4294967296 cname:x\r\nm=video 9 X 100\r\na=mid:{}\r\na=ssrc:5 cname:y\r\n",
            "y".repeat(65)
        );
        assert_eq!(pairs(&odd), want(&[("big", None)]));
        let long = "v=0\r\nm=audio 9 X 111\r\na=mid:a\r\na=ssrc:12345678901 cname:x\r\n";
        assert_eq!(pairs(long), want(&[("a", None)]));
    }

    #[test]
    fn frames_from_another_ssrc_than_the_offer_names_are_stale() {
        let s = ReceiveSsrcs::default();
        assert!(s.carries("r0v", 99), "nothing listed: nothing filtered");
        s.set(F7_OFFER);
        assert!(s.carries("r0v", 23));
        assert!(
            !s.carries("r0v", 22),
            "the FID group's retransmission SSRC is not the media"
        );
        assert!(!s.carries("r0a", 23));
        assert!(s.carries("r1v", 7), "a mid without an SSRC is not filtered");
        assert!(s.carries("sv", 7), "an unlisted mid is not filtered");
        s.set("v=0\r\nm=video 9 X 100\r\na=mid:r0v\r\na=ssrc:5 cname:q\r\n");
        assert!(s.carries("r0v", 5));
        assert!(s.carries("r0a", 11), "each offer replaces the whole list");
    }
}
