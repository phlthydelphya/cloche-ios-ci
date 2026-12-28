//! A member's seat picture (Together): what it sends and what it accepts.
//!
//! The picture travels MLS-sealed in a `seat-image` frame, so the server
//! never sees it, and only in a paid room. The shell re-encodes a picture
//! before it gives it here, which drops its metadata (GPS, camera, dates).
//! This module never decodes pixels. It reads headers only, so that a
//! crafted file can't be the one that runs a decoder out of memory: one
//! format of three, a byte cap, a side cap, a frame cap and a pixel budget,
//! the same for what is sent and what is received. The shell then decodes
//! what passes with its platform's own decoder, sandboxed where it can.

use std::sync::Arc;

/// The largest picture, in bytes. Sealed and in base64 it stays under
/// meet-signal's `maxSeatData` (128 KiB of base64).
pub const MAX_SEAT_BYTES: usize = 88 * 1024;
/// The longest side, in pixels. A seat shows the picture at most a few
/// hundred pixels across.
pub const MAX_SIDE: u32 = 512;
/// The most frames an animation may have.
pub const MAX_FRAMES: u32 = 100;
/// Width × height × frames: what a decoder may hold, about 32 MB as RGBA.
pub const MAX_PIXELS: u64 = 8_000_000;
/// Starts every sealed seat envelope; an envelope that is only this takes
/// the sender's picture away.
const MAGIC: &[u8] = b"cloche-seat/1\n";

/// The formats a seat picture may be in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    /// The only animated one.
    Gif,
}

impl ImageKind {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
        }
    }
}

/// A seat picture that passed every check. `bytes` is the file as sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatImage {
    pub kind: ImageKind,
    pub width: u32,
    pub height: u32,
    pub frames: u32,
    pub bytes: Arc<[u8]>,
}

/// Why a picture can't be a seat picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// Over [`MAX_SEAT_BYTES`].
    TooLarge,
    /// Not a PNG, JPEG or GIF, an animated PNG, or a file cut short or
    /// malformed.
    NotAnImage,
    /// A side over [`MAX_SIDE`], or a side of zero.
    TooBig,
    /// Over [`MAX_FRAMES`], or over [`MAX_PIXELS`] in all.
    TooManyFrames,
}

/// Checks a picture against every cap, reading its headers only.
pub fn check(bytes: &[u8]) -> Result<SeatImage, Unfit> {
    if bytes.len() > MAX_SEAT_BYTES {
        return Err(Unfit::TooLarge);
    }
    let (kind, width, height, frames) = if bytes.starts_with(PNG_SIG) {
        let (w, h) = png(bytes).ok_or(Unfit::NotAnImage)?;
        (ImageKind::Png, w, h, 1)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        let (w, h) = jpeg(bytes).ok_or(Unfit::NotAnImage)?;
        (ImageKind::Jpeg, w, h, 1)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        let (w, h, n) = gif(bytes).ok_or(Unfit::NotAnImage)?;
        (ImageKind::Gif, w, h, n)
    } else {
        return Err(Unfit::NotAnImage);
    };
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(Unfit::TooBig);
    }
    if frames == 0 {
        return Err(Unfit::NotAnImage);
    }
    if frames > MAX_FRAMES || u64::from(width) * u64::from(height) * u64::from(frames) > MAX_PIXELS
    {
        return Err(Unfit::TooManyFrames);
    }
    Ok(SeatImage {
        kind,
        width,
        height,
        frames,
        bytes: bytes.into(),
    })
}

/// The plaintext to seal: the picture, or none to take it away.
pub(crate) fn envelope(image: Option<&SeatImage>) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    if let Some(image) = image {
        out.extend_from_slice(&image.bytes);
    }
    out
}

/// Reads an opened envelope: `Some(None)` takes the sender's picture away,
/// `Some(Some(_))` is a picture that passed [`check`], None is dropped.
pub(crate) fn open(data: &[u8]) -> Option<Option<SeatImage>> {
    let rest = data.strip_prefix(MAGIC)?;
    if rest.is_empty() {
        return Some(None);
    }
    check(rest).ok().map(Some)
}

const PNG_SIG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn le16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}

/// A PNG's size, walking every chunk to IEND. An animated PNG (`acTL`) is
/// refused: animations come as GIF, whose frames are counted.
fn png(b: &[u8]) -> Option<(u32, u32)> {
    let mut at = PNG_SIG.len();
    let mut size = None;
    loop {
        let len = usize::try_from(be32(b, at)?).ok()?;
        let kind = b.get(at + 4..at + 8)?;
        let end = at.checked_add(12)?.checked_add(len)?;
        if end > b.len() {
            return None;
        }
        match kind {
            b"IHDR" if size.is_none() && len == 13 => {
                size = Some((be32(b, at + 8)?, be32(b, at + 12)?));
            }
            // IHDR comes first, once.
            _ if size.is_none() => return None,
            b"IHDR" | b"acTL" | b"fcTL" | b"fdAT" => return None,
            b"IEND" => return size,
            _ => {}
        }
        at = end;
    }
}

/// A JPEG's size, from its first frame header (SOFn) before the scan. The
/// file must end as a JPEG does (EOI), so one cut short is refused.
fn jpeg(b: &[u8]) -> Option<(u32, u32)> {
    if !b.ends_with(&[0xFF, 0xD9]) {
        return None;
    }
    let mut at = 2;
    loop {
        if *b.get(at)? != 0xFF {
            return None;
        }
        let marker = *b.get(at + 1)?;
        match marker {
            // Fill bytes before a marker.
            0xFF => {
                at += 1;
                continue;
            }
            // Markers with no length.
            0x01 | 0xD0..=0xD7 => {
                at += 2;
                continue;
            }
            // A scan or the end before any frame header.
            0xDA | 0xD9 => return None,
            _ => {}
        }
        let len = usize::try_from(be16(b, at + 2)?).ok()?;
        if len < 2 || at + 2 + len > b.len() {
            return None;
        }
        // SOF0-SOF15, less DHT (C4), JPG (C8) and DAC (CC).
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            if len < 7 {
                return None;
            }
            return Some((be16(b, at + 7)?, be16(b, at + 5)?));
        }
        at += 2 + len;
    }
}

/// Skips a GIF colour table of `flags`' size, if it has one.
fn gif_table(flags: u8) -> usize {
    if flags & 0x80 == 0 {
        0
    } else {
        3 << ((flags & 0x07) + 1)
    }
}

/// Skips data sub-blocks to their terminator, the index just past it.
fn gif_blocks(b: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let n = usize::from(*b.get(at)?);
        at += 1;
        if n == 0 {
            return Some(at);
        }
        at = at.checked_add(n)?;
        if at > b.len() {
            return None;
        }
    }
}

/// A GIF's logical screen and its frame count, walking every block to the
/// trailer. A frame outside the screen is refused: decoders differ on it.
fn gif(b: &[u8]) -> Option<(u32, u32, u32)> {
    let (w, h) = (le16(b, 6)?, le16(b, 8)?);
    let mut at = 13 + gif_table(*b.get(10)?);
    let mut frames = 0u32;
    loop {
        match *b.get(at)? {
            0x2C => {
                let (left, top) = (le16(b, at + 1)?, le16(b, at + 3)?);
                let (fw, fh) = (le16(b, at + 5)?, le16(b, at + 7)?);
                if left + fw > w || top + fh > h {
                    return None;
                }
                let flags = *b.get(at + 9)?;
                // The descriptor, its table, the LZW code size, the data.
                at = gif_blocks(b, at + 10 + gif_table(flags) + 1)?;
                frames += 1;
                if frames > MAX_FRAMES {
                    return Some((w, h, frames));
                }
            }
            0x21 => {
                b.get(at + 1)?;
                at = gif_blocks(b, at + 2)?;
            }
            0x3B => return Some((w, h, frames)),
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(data.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0; 4]);
        out
    }

    fn png_of(w: u32, h: u32, extra: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut out = PNG_SIG.to_vec();
        out.extend(chunk(b"IHDR", &ihdr));
        for (kind, data) in extra {
            out.extend(chunk(kind, data));
        }
        out.extend(chunk(b"IDAT", &[0; 8]));
        out.extend(chunk(b"IEND", &[]));
        out
    }

    fn jpeg_of(w: u16, h: u16) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8];
        // An APP0 to skip, then the frame header.
        out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00]);
        out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]);
        out
    }

    fn gif_of(w: u16, h: u16, frames: usize, frame_w: u16) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&h.to_le_bytes());
        // A two-colour global table.
        out.extend_from_slice(&[0x80, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xFF]);
        // A looping extension.
        out.extend_from_slice(&[0x21, 0xFF, 0x0B]);
        out.extend_from_slice(b"NETSCAPE2.0");
        out.extend_from_slice(&[0x03, 0x01, 0x00, 0x00, 0x00]);
        for _ in 0..frames {
            out.extend_from_slice(&[0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00]);
            out.push(0x2C);
            out.extend_from_slice(&[0, 0, 0, 0]);
            out.extend_from_slice(&frame_w.to_le_bytes());
            out.extend_from_slice(&h.to_le_bytes());
            out.extend_from_slice(&[0x00, 0x02, 0x02, 0x44, 0x01, 0x00]);
        }
        out.push(0x3B);
        out
    }

    #[test]
    fn a_png_jpeg_or_gif_within_the_caps_passes_with_its_size() {
        let p = check(&png_of(256, 200, &[(b"tEXt", b"k\0v")])).unwrap();
        assert_eq!(
            (p.kind, p.width, p.height, p.frames),
            (ImageKind::Png, 256, 200, 1)
        );
        let j = check(&jpeg_of(320, 240)).unwrap();
        assert_eq!((j.kind, j.width, j.height), (ImageKind::Jpeg, 320, 240));
        let g = check(&gif_of(128, 128, 12, 128)).unwrap();
        assert_eq!(
            (g.kind, g.width, g.height, g.frames),
            (ImageKind::Gif, 128, 128, 12)
        );
        assert_eq!(g.kind.mime(), "image/gif");
    }

    #[test]
    fn anything_else_is_not_an_image() {
        for bad in [
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
            b"RIFF\0\0\0\0WEBPVP8 ".to_vec(),
            Vec::new(),
            PNG_SIG.to_vec(),
        ] {
            assert_eq!(check(&bad), Err(Unfit::NotAnImage));
        }
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused_never_read_past() {
        for whole in [png_of(64, 64, &[]), jpeg_of(64, 64), gif_of(64, 64, 3, 64)] {
            for n in 0..whole.len() {
                assert!(check(&whole[..n]).is_err(), "cut at {n} of {}", whole.len());
            }
        }
    }

    #[test]
    fn an_animated_png_is_refused() {
        let apng = png_of(64, 64, &[(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0])]);
        assert_eq!(check(&apng), Err(Unfit::NotAnImage));
    }

    #[test]
    fn the_side_frame_pixel_and_byte_caps_hold() {
        assert_eq!(check(&png_of(513, 10, &[])), Err(Unfit::TooBig));
        assert_eq!(check(&png_of(0, 10, &[])), Err(Unfit::TooBig));
        assert_eq!(check(&jpeg_of(10, 600)), Err(Unfit::TooBig));
        assert_eq!(check(&gif_of(16, 16, 101, 16)), Err(Unfit::TooManyFrames));
        // 512 × 512 × 31 frames is over the pixel budget.
        assert_eq!(check(&gif_of(512, 512, 31, 512)), Err(Unfit::TooManyFrames));
        assert!(check(&gif_of(512, 512, 30, 512)).is_ok());
        let mut big = png_of(64, 64, &[]);
        big.resize(MAX_SEAT_BYTES + 1, 0);
        assert_eq!(check(&big), Err(Unfit::TooLarge));
    }

    #[test]
    fn a_gif_frame_outside_its_screen_is_refused() {
        assert_eq!(check(&gif_of(64, 64, 1, 65)), Err(Unfit::NotAnImage));
    }

    #[test]
    fn an_envelope_carries_a_picture_or_takes_it_away() {
        let image = check(&jpeg_of(32, 32)).unwrap();
        assert_eq!(open(&envelope(Some(&image))), Some(Some(image)));
        assert_eq!(open(&envelope(None)), Some(None));
        assert_eq!(open(b"not a seat"), None);
        let mut bad = MAGIC.to_vec();
        bad.extend_from_slice(b"<svg/>");
        assert_eq!(open(&bad), None);
    }
}
