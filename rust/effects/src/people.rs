//! The person mask, smoothed from one model run to the next, and who is in it: the person
//! followed, the group, and Auto light's reading. A port of Auteura's `segmenter.js` (the
//! web's camera effects), which runs the same model.

/// The model's picture: 256 × 144.
pub const MASK_W: usize = 256;
pub const MASK_H: usize = 144;

/// How far the mask's top must dip between two heads, in frame heights.
const DIP: f32 = 0.12;
/// Each side of a dip holds at least this share of the mask (not an arm).
const MIN_PART: f32 = 0.2;
/// How far the person followed may move between masks, in frame widths.
const NEAR: f32 = 0.2;
/// Masks without them before following someone else.
const LOST: u32 = 15;
/// Masks someone is seen in (missing at most 2 in a row) before joining the group.
const ENTER: u32 = 20;
/// Masks without them before they leave it.
const LEAVE: u32 = 45;
/// Masks between Auto light's readings.
const MEASURE_EVERY: u32 = 4;

/// One person, or the group: where they are in the picture, 0 to 1 across and down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box {
    pub cx: f32,
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
    /// The share of the picture they cover.
    pub coverage: f32,
}

/// Auto light's reading of the picture, in linear light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// The face: the 70th percentile of the upper part of the person followed.
    pub face: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    /// The whole picture's average.
    pub all: f32,
}

/// One run's outcome.
#[derive(Clone, Debug)]
pub struct Mask {
    /// Person, 0 to 255, `MASK_W` × `MASK_H`.
    pub data: Vec<u8>,
    pub person: Option<Box>,
    pub group: Option<Box>,
    pub reading: Option<Reading>,
}

struct Tracked {
    person: Box,
    seen: u32,
    missed: u32,
}

/// The smoothing and the people, carried from one model run to the next.
pub struct People {
    acc: Vec<f32>,
    n: Vec<u16>,
    top: Vec<u16>,
    bottom: Vec<u16>,
    rmin: Vec<u16>,
    person: Option<Box>,
    lost: u32,
    crowd: Vec<Tracked>,
    measured: u32,
}

impl Default for People {
    fn default() -> Self {
        Self::new()
    }
}

/// sRGB byte to linear light, for Auto light's averages.
pub fn linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

impl People {
    pub fn new() -> Self {
        Self {
            acc: Vec::new(),
            n: vec![0; MASK_W],
            top: vec![0; MASK_W],
            bottom: vec![0; MASK_W],
            rmin: vec![0; MASK_W],
            person: None,
            lost: 0,
            crowd: Vec::new(),
            measured: 0,
        }
    }

    /// The model's person confidences (`MASK_W` × `MASK_H`, 0 to 1) in; the smoothed mask and
    /// who is in it out. `rgb` is the picture the model was given (3 bytes a pixel), read when
    /// `measure` (Auto light is on).
    pub fn update(&mut self, conf: &[f32], rgb: &[u8], measure: bool) -> Mask {
        let (w, h) = (MASK_W, MASK_H);
        if self.acc.len() != w * h {
            self.acc = conf.to_vec();
        }
        let mut data = vec![0u8; w * h];
        self.n.fill(0);
        self.top.fill(h as u16);
        self.bottom.fill(0);
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let d = conf[i] - self.acc[i];
                // Small changes are flicker and get smoothed (rising faster than falling); big
                // ones are movement and are followed at once, so no sharp trail is left behind.
                let t = ((d.abs() - 0.15) / 0.45).clamp(0.0, 1.0);
                let lo = if d > 0.0 { 0.6 } else { 0.4 };
                let v = self.acc[i] + d * (lo + (0.95 - lo) * t * t * (3.0 - 2.0 * t));
                self.acc[i] = v;
                data[i] = (v.clamp(0.0, 1.0) * 255.0) as u8;
                if v > 0.5 {
                    if self.n[x] == 0 {
                        self.top[x] = y as u16;
                    }
                    self.n[x] += 1;
                    self.bottom[x] = y as u16 + 1;
                }
            }
        }
        let parts = self.people();
        self.person = self.follow(&parts);
        let group = self.group(&parts);
        let reading = if measure {
            self.measured = self.measured.wrapping_add(1);
            if (self.measured - 1).is_multiple_of(MEASURE_EVERY) {
                self.measure(&data, rgb)
            } else {
                None
            }
        } else {
            None
        };
        Mask {
            data,
            person: self.person,
            group,
            reading,
        }
    }

    /// The mask's columns, split into people: where no column has any of the mask, and where
    /// the mask's top dips between two heads. Tiny pieces are noise and are left out.
    fn people(&mut self) -> Vec<Box> {
        let mut parts = Vec::new();
        let mut x = 0;
        while x < MASK_W {
            if self.n[x] == 0 {
                x += 1;
                continue;
            }
            let a = x;
            while x < MASK_W && self.n[x] != 0 {
                x += 1;
            }
            self.split(a, x, &mut parts);
        }
        parts.retain(|p| p.coverage > 0.01);
        parts
    }

    /// Columns [a, b) without gaps: cut at the column whose top is furthest below the highest
    /// points on both sides, when that's at least DIP and leaves each side a fair share.
    fn split(&mut self, a: usize, b: usize, parts: &mut Vec<Box>) {
        let h = MASK_H as i32;
        let mut m = h;
        let mut total = 0f32;
        for x in (a..b).rev() {
            m = m.min(i32::from(self.top[x]));
            self.rmin[x] = m as u16;
            total += f32::from(self.n[x]);
        }
        let mut cut = None;
        let mut depth = DIP * h as f32;
        let mut lmin = h;
        let mut left = 0f32;
        for x in a + 1..b.saturating_sub(1) {
            lmin = lmin.min(i32::from(self.top[x - 1]));
            left += f32::from(self.n[x - 1]);
            let d = (i32::from(self.top[x]) - lmin.max(i32::from(self.rmin[x + 1]))) as f32;
            if d >= depth
                && left >= total * MIN_PART
                && total - left - f32::from(self.n[x]) >= total * MIN_PART
            {
                depth = d;
                cut = Some(x);
            }
        }
        match cut {
            None => parts.push(self.part(a, b)),
            Some(c) => {
                self.split(a, c, parts);
                self.split(c, b, parts);
            }
        }
    }

    fn part(&self, a: usize, b: usize) -> Box {
        let (w, h) = (MASK_W as f32, MASK_H as f32);
        let (mut mass, mut sx) = (0f32, 0f32);
        let (mut t, mut btm) = (MASK_H as u16, 0u16);
        for x in a..b {
            if self.n[x] == 0 {
                continue;
            }
            let n = f32::from(self.n[x]);
            mass += n;
            sx += x as f32 * n;
            t = t.min(self.top[x]);
            btm = btm.max(self.bottom[x]);
        }
        Box {
            cx: sx / mass / w,
            top: f32::from(t) / h,
            bottom: f32::from(btm) / h,
            left: a as f32 / w,
            right: b as f32 / w,
            coverage: mass / (w * h),
        }
    }

    /// The person followed: whoever is nearest the last one, so framing and light don't swing
    /// between two people. When nobody is near, the last box stands for LOST masks, then the
    /// largest person is followed.
    fn follow(&mut self, parts: &[Box]) -> Option<Box> {
        let mut pick: Option<Box> = None;
        if let Some(last) = self.person {
            for p in parts {
                let d = (p.cx - last.cx).abs();
                if d < NEAR && pick.is_none_or(|k| d < (k.cx - last.cx).abs()) {
                    pick = Some(*p);
                }
            }
            if pick.is_none() {
                self.lost += 1;
                if self.lost < LOST {
                    return Some(last);
                }
            }
        }
        if pick.is_none() {
            for p in parts {
                if pick.is_none_or(|k| p.coverage > k.coverage) {
                    pick = Some(*p);
                }
            }
        }
        self.lost = 0;
        pick
    }

    /// Everyone in the picture, for group framing: someone joins once seen in ENTER masks and
    /// leaves after LEAVE masks without them. Returns the box around the group.
    fn group(&mut self, parts: &[Box]) -> Option<Box> {
        let mut free: Vec<Box> = parts.to_vec();
        for t in &mut self.crowd {
            let near = free
                .iter()
                .enumerate()
                .filter(|(_, p)| (p.cx - t.person.cx).abs() < NEAR)
                .min_by(|a, b| {
                    (a.1.cx - t.person.cx)
                        .abs()
                        .total_cmp(&(b.1.cx - t.person.cx).abs())
                })
                .map(|(i, _)| i);
            match near {
                Some(i) => {
                    t.person = free.remove(i);
                    t.seen += 1;
                    t.missed = 0;
                }
                None => t.missed += 1,
            }
        }
        self.crowd
            .retain(|t| t.missed <= if t.seen >= ENTER { LEAVE } else { 2 });
        for p in free {
            self.crowd.push(Tracked {
                person: p,
                seen: 1,
                missed: 0,
            });
        }
        let group: Vec<&Box> = self
            .crowd
            .iter()
            .filter(|t| t.seen >= ENTER)
            .map(|t| &t.person)
            .collect();
        if group.is_empty() {
            return None;
        }
        let left = group.iter().map(|b| b.left).fold(f32::MAX, f32::min);
        let right = group.iter().map(|b| b.right).fold(f32::MIN, f32::max);
        Some(Box {
            cx: (left + right) / 2.0,
            left,
            right,
            top: group.iter().map(|b| b.top).fold(f32::MAX, f32::min),
            bottom: group.iter().map(|b| b.bottom).fold(f32::MIN, f32::max),
            coverage: group.iter().map(|b| b.coverage).sum(),
        })
    }

    /// Auto light's reading: the face's brightness and the whole picture's average colour and
    /// brightness, in linear light. The face is the 70th percentile of the upper part of the
    /// person followed, which lands on skin rather than hair, a beard or shadow.
    fn measure(&self, mask: &[u8], rgb: &[u8]) -> Option<Reading> {
        let b = self.person?;
        let (w, h) = (MASK_W, MASK_H);
        if rgb.len() < w * h * 3 {
            return None;
        }
        let (mut r, mut g, mut bl) = (0f32, 0f32, 0f32);
        for p in rgb[..w * h * 3].as_chunks::<3>().0 {
            r += linear(p[0]);
            g += linear(p[1]);
            bl += linear(p[2]);
        }
        let x0 = (b.left * w as f32).floor() as usize;
        let x1 = ((b.right * w as f32).ceil() as usize).min(w);
        let y0 = (b.top * h as f32).floor() as usize;
        let y1 = (((b.top + (b.bottom - b.top) * 0.45) * h as f32).ceil() as usize).min(h);
        let mut hist = [0u32; 256];
        let mut n = 0u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * w + x;
                if mask[i] < 128 {
                    continue;
                }
                let p = &rgb[i * 3..i * 3 + 3];
                let l = (u32::from(p[0]) * 54 + u32::from(p[1]) * 183 + u32::from(p[2]) * 19) >> 8;
                hist[l.min(255) as usize] += 1;
                n += 1;
            }
        }
        if n < 50 {
            return None;
        }
        let mut v = 0usize;
        let mut seen = 0u32;
        while v < 255 {
            seen += hist[v];
            if seen as f32 >= n as f32 * 0.7 {
                break;
            }
            v += 1;
        }
        let all = (w * h) as f32;
        let (r, g, bl) = (r / all, g / all, bl / all);
        Some(Reading {
            face: linear(v as u8),
            r,
            g,
            b: bl,
            all: 0.2126 * r + 0.7152 * g + 0.0722 * bl,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mask with a person (full confidence) in columns [a, b) from row `top` down.
    fn figure(people: &[(usize, usize, usize)]) -> Vec<f32> {
        let mut m = vec![0f32; MASK_W * MASK_H];
        for &(a, b, top) in people {
            for y in top..MASK_H {
                for x in a..b {
                    m[y * MASK_W + x] = 1.0;
                }
            }
        }
        m
    }

    #[test]
    fn one_person_is_followed_and_two_make_a_group_only_after_a_while() {
        let mut p = People::new();
        let rgb = vec![128u8; MASK_W * MASK_H * 3];
        let one = p.update(&figure(&[(100, 156, 30)]), &rgb, false);
        let b = one.person.expect("someone");
        assert!((b.cx - 0.5).abs() < 0.01 && (b.top - 30.0 / 144.0).abs() < 0.01);
        assert!(one.group.is_none(), "nobody joins the group at once");
        let two = figure(&[(20, 70, 40), (180, 230, 30)]);
        let mut last = None;
        for _ in 0..ENTER + 2 {
            last = Some(p.update(&two, &rgb, false));
        }
        let m = last.unwrap();
        let g = m.group.expect("both, after ENTER masks");
        assert!(g.left < 0.1 && g.right > 0.85);
        // The one followed stays the one nearest the last: neither is near the middle, so
        // the last box stands for a while, then the larger one is followed.
        assert!(m.person.is_some());
    }

    #[test]
    fn a_mask_rises_faster_than_it_falls_and_follows_big_moves_at_once() {
        let mut p = People::new();
        let rgb = vec![0u8; MASK_W * MASK_H * 3];
        let empty = vec![0f32; MASK_W * MASK_H];
        p.update(&empty, &rgb, false);
        let mut small = empty.clone();
        small[0] = 0.1;
        assert!(
            p.update(&small, &rgb, false).data[0] < 20,
            "flicker is smoothed"
        );
        let full = vec![1f32; MASK_W * MASK_H];
        assert!(
            p.update(&full, &rgb, false).data[1] > 230,
            "a big change at once"
        );
    }

    #[test]
    fn auto_light_reads_the_face_where_the_mask_is() {
        let mut p = People::new();
        let mut rgb = vec![30u8; MASK_W * MASK_H * 3];
        for y in 30..90 {
            for x in 100..156 {
                let i = (y * MASK_W + x) * 3;
                rgb[i..i + 3].copy_from_slice(&[180, 180, 180]);
            }
        }
        let m = p.update(&figure(&[(100, 156, 30)]), &rgb, true);
        let r = m.reading.expect("a reading");
        assert!((r.face - linear(180)).abs() < 0.02, "{r:?}");
        assert!(r.all < r.face);
    }
}
