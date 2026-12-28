//! The effects on one NV12 frame, on the CPU: what Auteura's `renderer.js` does in WebGL for
//! the web. The camera's NV12 is taken as BT.601, limited range, as libwebrtc sends it.

use std::sync::OnceLock;

use crate::people::{MASK_H, MASK_W};

/// An NV12 frame with tight rows: `width` × `height` luma, then `height / 2` rows of
/// interleaved U and V, `width` bytes each. Width and height are even.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub uv: Vec<u8>,
}

impl Frame {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            y: vec![16; width * height],
            uv: vec![128; width * height / 2],
        }
    }
}

fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// BT.601 limited range to RGB, 0 to 255.
fn to_rgb(y: f32, u: f32, v: f32) -> [f32; 3] {
    let c = 1.164 * (y - 16.0);
    let (d, e) = (u - 128.0, v - 128.0);
    [c + 1.596 * e, c - 0.392 * d - 0.813 * e, c + 2.017 * d]
}

fn to_yuv(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        16.0 + 0.257 * r + 0.504 * g + 0.098 * b,
        128.0 - 0.148 * r - 0.291 * g + 0.439 * b,
        128.0 + 0.439 * r - 0.368 * g - 0.071 * b,
    ]
}

/// Rounded to the nearest byte. (`f32::round` is a library call on the baseline x86-64.)
fn byte(v: f32) -> u8 {
    (v.max(0.0) + 0.5) as u8
}

/// The frame shrunk to the model's picture, RGB bytes: the input of the person mask and of
/// Auto light's reading.
pub fn shrink_rgb(f: &Frame) -> Vec<u8> {
    let mut out = vec![0u8; MASK_W * MASK_H * 3];
    let (sw, sh) = (
        f.width as f32 / MASK_W as f32,
        f.height as f32 / MASK_H as f32,
    );
    for oy in 0..MASK_H {
        for ox in 0..MASK_W {
            // Four samples inside the pixel's area.
            let mut acc = [0f32; 3];
            for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let x = (((ox as f32 + dx) * sw) as usize).min(f.width - 1);
                let y = (((oy as f32 + dy) * sh) as usize).min(f.height - 1);
                let c = (y / 2) * f.width + (x & !1);
                let rgb = to_rgb(
                    f32::from(f.y[y * f.width + x]),
                    f32::from(f.uv[c]),
                    f32::from(f.uv[c + 1]),
                );
                for k in 0..3 {
                    acc[k] += rgb[k];
                }
            }
            let i = (oy * MASK_W + ox) * 3;
            for k in 0..3 {
                out[i + k] = byte(acc[k] / 4.0);
            }
        }
    }
    out
}

/// The person mask, 0 to 1, read anywhere in the frame (0 to 1 across and down), bilinear.
pub struct MaskView<'a> {
    pub data: &'a [u8],
}

impl MaskView<'_> {
    pub fn at(&self, u: f32, v: f32) -> f32 {
        let x = (u * MASK_W as f32 - 0.5).clamp(0.0, (MASK_W - 1) as f32);
        let y = (v * MASK_H as f32 - 0.5).clamp(0.0, (MASK_H - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(MASK_W - 1), (y0 + 1).min(MASK_H - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let p = |x: usize, y: usize| f32::from(self.data[y * MASK_W + x]);
        let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * fx;
        let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * fx;
        (top + (bottom - top) * fy) / 255.0
    }

    /// The mask at every point of a `w` × `h` grid over the frame.
    fn grid(&self, w: usize, h: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let v = (y as f32 + 0.5) / h as f32;
            for x in 0..w {
                out.push(self.at((x as f32 + 0.5) / w as f32, v));
            }
        }
        out
    }
}

/// How many threads the effects split a frame's rows across.
fn threads() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .clamp(1, 8)
    })
}

/// Rows of a band: an even number, so a band holds whole 2 × 2 blocks.
fn band_rows(rows: usize) -> usize {
    (rows.div_ceil(threads()).max(1) + 1) & !1
}

/// Runs `work(first_row, rows)` over bands of `out`'s rows (`row` elements each) on several
/// threads.
fn bands<A: Send>(out: &mut [A], row: usize, work: impl Fn(usize, &mut [A]) + Sync) {
    if row == 0 || out.is_empty() {
        return;
    }
    let per = band_rows(out.len() / row);
    std::thread::scope(|s| {
        for (k, a) in out.chunks_mut(per * row).enumerate() {
            let work = &work;
            s.spawn(move || work(k * per, a));
        }
    });
}

/// As [`bands`], over two planes with the same number of rows.
fn bands2<A: Send, B: Send>(
    a: &mut [A],
    row_a: usize,
    b: &mut [B],
    row_b: usize,
    work: impl Fn(usize, &mut [A], &mut [B]) + Sync,
) {
    if row_a == 0 || row_b == 0 || a.is_empty() {
        return;
    }
    let per = band_rows(a.len() / row_a);
    std::thread::scope(|s| {
        for (k, (a, b)) in a
            .chunks_mut(per * row_a)
            .zip(b.chunks_mut(per * row_b))
            .enumerate()
        {
            let work = &work;
            s.spawn(move || work(k * per, a, b));
        }
    });
}

/// The person mask at the centre of each 2 × 2 block of a frame (`width / 2` × `height / 2`,
/// 0 to 1), read once a frame and shared by the effects.
pub struct HalfMask {
    w: usize,
    data: Vec<f32>,
}

impl HalfMask {
    pub fn new(mask: &MaskView<'_>, width: usize, height: usize) -> Self {
        let (w, h) = (width / 2, height / 2);
        let mut data = vec![0f32; w * h];
        bands(&mut data, w, |y0, rows| {
            for (r, row) in rows.chunks_mut(w).enumerate() {
                let v = ((y0 + r) as f32 + 0.5) / h as f32;
                for (x, m) in row.iter_mut().enumerate() {
                    *m = mask.at((x as f32 + 0.5) / w as f32, v);
                }
            }
        });
        Self { w, data }
    }

    /// The mask at block (`bx`, `by`).
    fn at(&self, bx: usize, by: usize) -> f32 {
        self.data[by * self.w + bx]
    }
}

/// Grain reduction over time. Each pixel goes part of the way to the last denoised frame's,
/// further on the background than on the person. Motion is judged on 3 × 3 averages of both,
/// so grain alone doesn't read as change, and the old pixel is first held within the new
/// neighbourhood's range (plus a little), so a moving edge can't leave a trail. The history
/// keeps 8 bits below the byte, so a slow change still comes through.
#[derive(Default)]
pub struct Denoise {
    width: usize,
    height: usize,
    y: Vec<u16>,
    uv: Vec<u16>,
}

impl Denoise {
    /// Forgets the history: the next frame starts it again.
    pub fn reset(&mut self) {
        self.width = 0;
    }

    pub fn apply(&mut self, f: &mut Frame, mask: Option<&HalfMask>) {
        let (w, h) = (f.width, f.height);
        if self.width != w || self.height != h {
            self.width = w;
            self.height = h;
            self.y = f.y.iter().map(|&v| u16::from(v) << 8).collect();
            self.uv = f.uv.iter().map(|&v| u16::from(v) << 8).collect();
            return;
        }
        let now = f.y.clone();
        let cur = box3(&now, w, h, u16::from);
        let old = box3(&self.y, w, h, |v| v >> 8);
        // How much of the old pixel each 2 × 2 block keeps: the least of its four, so motion
        // anywhere in the block comes through.
        let (bw, bh) = (w / 2, h / 2);
        let mut keep = vec![0f32; bw * bh];
        bands(&mut keep, bw, |y0, rows| {
            for (r, row) in rows.chunks_mut(bw).enumerate() {
                let by = y0 + r;
                for (bx, k) in row.iter_mut().enumerate() {
                    let mut moved = 0u16;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let i = (by * 2 + dy) * w + bx * 2 + dx;
                        moved = moved.max(cur[i].abs_diff(old[i]));
                    }
                    // The 3 × 3 sums are nine times the averages.
                    let still = 1.0 - smoothstep(9.0, 28.0, f32::from(moved) / 9.0);
                    let m = mask.map_or(0.0, |m| m.at(bx, by));
                    *k = (0.8 + (0.55 - 0.8) * m) * still;
                }
            }
        });
        bands2(&mut f.y, w, &mut self.y, w, |y0, fy, hy| {
            for (r, (frow, hrow)) in fy.chunks_mut(w).zip(hy.chunks_mut(w)).enumerate() {
                let y = y0 + r;
                for x in 0..w {
                    let k = keep[(y / 2) * bw + x / 2];
                    let c = f32::from(now[y * w + x]);
                    let (lo, hi) = range(&now, w, h, x, y);
                    let hist = (f32::from(hrow[x]) / 256.0).clamp(lo - 8.0, hi + 8.0);
                    let out = c + (hist - c) * k;
                    hrow[x] = (out.max(0.0) * 256.0 + 0.5) as u16;
                    frow[x] = byte(out);
                }
            }
        });
        bands2(&mut f.uv, w, &mut self.uv, w, |y0, fuv, huv| {
            for (r, (frow, hrow)) in fuv.chunks_mut(w).zip(huv.chunks_mut(w)).enumerate() {
                let by = y0 + r;
                for x in 0..w {
                    let k = keep[by * bw + x / 2];
                    let now = f32::from(frow[x]);
                    let hist = (f32::from(hrow[x]) / 256.0).clamp(now - 8.0, now + 8.0);
                    let out = now + (hist - now) * k;
                    hrow[x] = (out.max(0.0) * 256.0 + 0.5) as u16;
                    frow[x] = byte(out);
                }
            }
        });
    }
}

/// The plane's 3 × 3 sums (edges clamped), nine times the averages, on the byte scale.
fn box3<T: Copy + Sync>(p: &[T], w: usize, h: usize, at: impl Fn(T) -> u16 + Sync) -> Vec<u16> {
    let mut rows = vec![0u16; w * h];
    bands(&mut rows, w, |y0, band| {
        for (r, row) in band.chunks_mut(w).enumerate() {
            let src = &p[(y0 + r) * w..][..w];
            for x in 0..w {
                row[x] = at(src[x.saturating_sub(1)]) + at(src[x]) + at(src[(x + 1).min(w - 1)]);
            }
        }
    });
    let mut out = vec![0u16; w * h];
    bands(&mut out, w, |y0, band| {
        for (r, row) in band.chunks_mut(w).enumerate() {
            let y = y0 + r;
            let (up, mid, down) = (
                &rows[y.saturating_sub(1) * w..][..w],
                &rows[y * w..][..w],
                &rows[(y + 1).min(h - 1) * w..][..w],
            );
            for x in 0..w {
                row[x] = up[x] + mid[x] + down[x];
            }
        }
    });
    out
}

/// The lowest and highest of a pixel and its four diagonal neighbours.
fn range(p: &[u8], w: usize, h: usize, x: usize, y: usize) -> (f32, f32) {
    let (xl, xr) = (x.saturating_sub(1), (x + 1).min(w - 1));
    let (yu, yd) = (y.saturating_sub(1), (y + 1).min(h - 1));
    let v = [
        p[y * w + x],
        p[yu * w + xl],
        p[yu * w + xr],
        p[yd * w + xl],
        p[yd * w + xr],
    ];
    let lo = v.iter().copied().min().unwrap_or(0);
    let hi = v.iter().copied().max().unwrap_or(255);
    (f32::from(lo), f32::from(hi))
}

/// Strength 0 to 1 as the blur's σ, a share of the frame's height (the web's `blurSigma`): a
/// light lens softness at 0, an eighth of the frame at 1.
fn blur_sigma(strength: f32, height: usize) -> f32 {
    height as f32 * 0.0028 * 45f32.powf(strength)
}

/// The background's blur strength and its edge's softness (the web's defaults).
pub const BLUR_STRENGTH: f32 = 0.6;
pub const BLUR_EDGE: f32 = 0.45;

/// Blurs the background behind the person. Without a mask the whole frame is blurred, hard:
/// a camera with blur on never shows the background sharp. Weighting the blur by the
/// background and dividing afterwards keeps the person's colour from bleeding into it.
pub fn blur_background(f: &mut Frame, mask: Option<(&MaskView<'_>, &HalfMask)>) {
    let (w, h) = (f.width, f.height);
    let (qw, qh) = (w / 4, h / 4);
    if qw < 2 || qh < 2 {
        return;
    }
    let soft = 0.04 + BLUR_EDGE * 0.3;
    let (edge_lo, edge_hi) = ((0.5 - soft).max(0.0), (0.5 + soft).min(1.0));
    let qmask = mask.map(|(m, _)| m.grid(qw, qh));
    // Quarter size: luma 4 × 4, chroma 2 × 2, each with its background weight.
    let mut cells = vec![[0f32; 4]; qw * qh];
    {
        let src = &*f;
        bands(&mut cells, qw, |y0, rows| {
            for (r, row) in rows.chunks_mut(qw).enumerate() {
                let qy = y0 + r;
                for (qx, cell) in row.iter_mut().enumerate() {
                    let mut s = 0u32;
                    for dy in 0..4 {
                        let line = &src.y[(qy * 4 + dy) * w + qx * 4..][..4];
                        s += line.iter().map(|&v| u32::from(v)).sum::<u32>();
                    }
                    let (mut su, mut sv) = (0u32, 0u32);
                    for dy in 0..2 {
                        let c = (qy * 2 + dy) * w + qx * 4;
                        su += u32::from(src.uv[c]) + u32::from(src.uv[c + 2]);
                        sv += u32::from(src.uv[c + 1]) + u32::from(src.uv[c + 3]);
                    }
                    let wt = qmask.as_ref().map_or(1.0, |m| {
                        1.0 - smoothstep(
                            (edge_lo - 0.25).max(0.0),
                            edge_lo.max(0.05),
                            m[qy * qw + qx],
                        )
                    });
                    *cell = [
                        s as f32 / 16.0 * wt,
                        su as f32 / 4.0 * wt,
                        sv as f32 / 4.0 * wt,
                        wt,
                    ];
                }
            }
        });
    }
    let mut planes: [Vec<f32>; 4] = std::array::from_fn(|k| cells.iter().map(|c| c[k]).collect());
    let sigma = blur_sigma(if mask.is_some() { BLUR_STRENGTH } else { 1.0 }, h) / 4.0;
    // Three box passes each way: variance r (r + 1) for a radius r.
    let r = (((1.0 + 4.0 * sigma * sigma).sqrt() - 1.0) / 2.0)
        .round()
        .max(1.0) as usize;
    std::thread::scope(|s| {
        for p in &mut planes {
            s.spawn(move || {
                let mut scratch = vec![0f32; qw * qh];
                for _ in 0..3 {
                    box_rows(p, &mut scratch, qw, qh, r);
                    box_cols(&scratch, p, qw, qh, r);
                }
            });
        }
    });
    // Each quarter point's background colour where it has weight, else the pixel's own:
    // own (1 - s) + b s, kept as s and b s so it interpolates exactly.
    let mut share = vec![0f32; qw * qh];
    let mut part = [
        vec![0f32; qw * qh],
        vec![0f32; qw * qh],
        vec![0f32; qw * qh],
    ];
    for i in 0..qw * qh {
        let a = planes[3][i];
        let s = smoothstep(0.01, 0.06, a);
        share[i] = s;
        for c in 0..3 {
            part[c][i] = planes[c][i] / a.max(1e-4) * s;
        }
    }
    // Where each column and row falls among the quarter points, at full and at half size.
    let taps = |n: usize, scale: f32, q: usize| -> Vec<(usize, usize, f32)> {
        (0..n)
            .map(|i| {
                let t = ((i as f32 + 0.5) / scale - 0.5).clamp(0.0, (q - 1) as f32);
                let i0 = t as usize;
                (i0, (i0 + 1).min(q - 1), t - i0 as f32)
            })
            .collect()
    };
    // A row's background between its two quarter rows: `share` then the planes' parts.
    let between = |planes: &[&[f32]], (y0, y1, fy): (usize, usize, f32), out: &mut Vec<f32>| {
        out.clear();
        for p in planes {
            let (a, b) = (&p[y0 * qw..][..qw], &p[y1 * qw..][..qw]);
            out.extend(a.iter().zip(b).map(|(a, b)| a + (b - a) * fy));
        }
    };
    let across = |row: &[f32], plane: usize, (x0, x1, fx): (usize, usize, f32)| {
        let p = &row[plane * qw..][..qw];
        p[x0] + (p[x1] - p[x0]) * fx
    };
    let edges = |by: usize, out: &mut Vec<f32>| {
        out.clear();
        if let Some((_, half)) = mask {
            out.extend((0..w / 2).map(|bx| smoothstep(edge_lo, edge_hi, half.at(bx, by))));
        }
    };
    let (xs, ys) = (taps(w, 4.0, qw), taps(h, 4.0, qh));
    bands(&mut f.y, w, |y0, rows| {
        let (mut bg, mut m) = (Vec::new(), Vec::new());
        for (r, row) in rows.chunks_mut(w).enumerate() {
            let y = y0 + r;
            between(&[&share, &part[0]], ys[y], &mut bg);
            if r % 2 == 0 {
                edges(y / 2, &mut m);
            }
            for (x, px) in row.iter_mut().enumerate() {
                let m = m.get(x / 2).copied().unwrap_or(0.0);
                if m >= 1.0 {
                    continue;
                }
                let own = f32::from(*px);
                let b = own * (1.0 - across(&bg, 0, xs[x])) + across(&bg, 1, xs[x]);
                *px = byte(b + (own - b) * m);
            }
        }
    });
    let (cxs, cys) = (taps(w / 2, 2.0, qw), taps(h / 2, 2.0, qh));
    bands(&mut f.uv, w, |y0, rows| {
        let (mut bg, mut m) = (Vec::new(), Vec::new());
        for (r, row) in rows.chunks_mut(w).enumerate() {
            let y = y0 + r;
            between(&[&share, &part[1], &part[2]], cys[y], &mut bg);
            edges(y, &mut m);
            for x in 0..w / 2 {
                let m = m.get(x).copied().unwrap_or(0.0);
                if m >= 1.0 {
                    continue;
                }
                let s = across(&bg, 0, cxs[x]);
                for c in 0..2 {
                    let own = f32::from(row[x * 2 + c]);
                    let b = own * (1.0 - s) + across(&bg, 1 + c, cxs[x]);
                    row[x * 2 + c] = byte(b + (own - b) * m);
                }
            }
        }
    });
}

fn box_rows(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as f32;
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let at = |x: isize| row[x.clamp(0, w as isize - 1) as usize];
        let mut s: f32 = (-(r as isize)..=r as isize).map(at).sum();
        for x in 0..w {
            dst[y * w + x] = s / n;
            s += at(x as isize + r as isize + 1) - at(x as isize - r as isize);
        }
    }
}

fn box_cols(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as f32;
    let row = |y: isize| &src[y.clamp(0, h as isize - 1) as usize * w..][..w];
    // Running sums down every column at once, a row at a time.
    let mut sum = vec![0f32; w];
    for y in -(r as isize)..=r as isize {
        for (s, v) in sum.iter_mut().zip(row(y)) {
            *s += v;
        }
    }
    for y in 0..h {
        for (d, s) in dst[y * w..][..w].iter_mut().zip(&sum) {
            *d = s / n;
        }
        let (add, sub) = (
            row(y as isize + r as isize + 1),
            row(y as isize - r as isize),
        );
        for ((s, a), b) in sum.iter_mut().zip(add).zip(sub) {
            *s += a - b;
        }
    }
}

/// A soft gain on the person around a point near the face (the portrait light, and Auto
/// light's lift): centre and radius in the frame's heights, 0 to 1 across and down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub intensity: f32,
}

/// Exposure (stops), white balance and spots of light, in (approximately) linear light.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grade {
    pub exposure: f32,
    pub temperature: f32,
    pub tint: f32,
    pub spots: Vec<Spot>,
}

impl Grade {
    pub fn is_none(&self) -> bool {
        self.exposure.abs() < 1e-3
            && self.temperature.abs() < 1e-3
            && self.tint.abs() < 1e-3
            && self.spots.is_empty()
    }
}

/// x^(1 / 2.2) for x from 0 to 1, in 65536 steps: back from linear light to bytes.
fn ungamma() -> &'static [f32] {
    static T: OnceLock<Vec<f32>> = OnceLock::new();
    T.get_or_init(|| {
        (0..=65535)
            .map(|i| (i as f32 / 65535.0).powf(1.0 / 2.2) * 255.0)
            .collect()
    })
}

/// Applies the grade. Spots light only the person: without a mask they are left out.
pub fn grade(f: &mut Frame, g: &Grade, mask: Option<&HalfMask>) {
    if g.is_none() {
        return;
    }
    let (w, h) = (f.width, f.height);
    let aspect = w as f32 / h as f32;
    let gain = 2f32.powf(g.exposure);
    let mut wb = [
        1.0 + 0.44 * g.temperature + 0.08 * g.tint,
        1.0 - 0.36 * g.tint,
        1.0 - 0.44 * g.temperature + 0.08 * g.tint,
    ];
    let l = 0.2126 * wb[0] + 0.7152 * wb[1] + 0.0722 * wb[2];
    for c in &mut wb {
        *c /= l;
    }
    let lin: Vec<f32> = (0..256).map(|i| (i as f32 / 255.0).powf(2.2)).collect();
    let back = ungamma();
    let spots = if mask.is_some() {
        g.spots.as_slice()
    } else {
        &[]
    };
    // One 2 × 2 block a step: two luma rows and their chroma row.
    bands2(&mut f.y, w * 2, &mut f.uv, w, |y0, ys, uvs| {
        for (r, (yrow, uvrow)) in ys.chunks_mut(w * 2).zip(uvs.chunks_mut(w)).enumerate() {
            let by = y0 + r;
            for bx in 0..w / 2 {
                let (u, v) = (f32::from(uvrow[bx * 2]), f32::from(uvrow[bx * 2 + 1]));
                let mut k = gain;
                if !spots.is_empty() {
                    let m = mask.map_or(0.0, |m| m.at(bx, by));
                    if m > 0.0 {
                        let (s, t) = (
                            (bx as f32 + 0.5) / (w / 2) as f32,
                            (by as f32 + 0.5) / (h / 2) as f32,
                        );
                        for p in spots {
                            let qx = (s - p.x) * aspect / p.r;
                            let qy = (t - p.y) / p.r;
                            k *= 1.0 + p.intensity * m * ((-(qx * qx + qy * qy)).exp() + 0.1);
                        }
                    }
                }
                let (mut su, mut sv) = (0f32, 0f32);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let i = dy * w + bx * 2 + dx;
                    let rgb = to_rgb(f32::from(yrow[i]), u, v);
                    let mut out = [0f32; 3];
                    for ch in 0..3 {
                        let mut l = lin[byte(rgb[ch]) as usize] * k;
                        if !spots.is_empty() && l > 0.8 {
                            // A soft shoulder, so lit skin rolls off instead of clipping.
                            l = 0.8 + 0.2 * (1.0 - (-(l - 0.8) / 0.2).exp());
                        }
                        let x = (l * wb[ch]).clamp(0.0, 1.0);
                        out[ch] = back[(x * 65535.0) as usize];
                    }
                    let yuv = to_yuv(out[0], out[1], out[2]);
                    yrow[i] = byte(yuv[0]);
                    su += yuv[1];
                    sv += yuv[2];
                }
                uvrow[bx * 2] = byte(su / 4.0);
                uvrow[bx * 2 + 1] = byte(sv / 4.0);
            }
        }
    });
}

/// The part of the frame to show, 0 to 1 across and down: width, height, left, top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub w: f32,
    pub h: f32,
    pub x: f32,
    pub y: f32,
}

impl View {
    pub const WHOLE: View = View {
        w: 1.0,
        h: 1.0,
        x: 0.0,
        y: 0.0,
    };

    fn is_whole(&self) -> bool {
        self.w > 0.999 && self.h > 0.999
    }
}

/// The view's part of the frame, scaled back up to the frame's size (bilinear).
pub fn crop(f: &mut Frame, v: View) {
    if v.is_whole() {
        return;
    }
    let (w, h) = (f.width, f.height);
    let mut out = Frame::new(w, h);
    // Where each output column or row reads from, in a plane `n` long.
    let taps = |n: usize, off: f32, span: f32| -> Vec<(usize, usize, f32)> {
        (0..n)
            .map(|i| {
                let t = ((off + (i as f32 + 0.5) / n as f32 * span) * n as f32 - 0.5)
                    .clamp(0.0, (n - 1) as f32);
                let i0 = t as usize;
                (i0, (i0 + 1).min(n - 1), t - i0 as f32)
            })
            .collect()
    };
    let sample = |p: &[u8],
                  pitch: usize,
                  step: usize,
                  off: usize,
                  (x0, x1, fx): (usize, usize, f32),
                  (y0, y1, fy): (usize, usize, f32)| {
        let at = |x: usize, y: usize| f32::from(p[y * pitch + x * step + off]);
        let t = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
        let b = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
        byte(t + (b - t) * fy)
    };
    let (xs, ys) = (taps(w, v.x, v.w), taps(h, v.y, v.h));
    let src = &*f;
    bands(&mut out.y, w, |y0, rows| {
        for (r, row) in rows.chunks_mut(w).enumerate() {
            for (x, px) in row.iter_mut().enumerate() {
                *px = sample(&src.y, w, 1, 0, xs[x], ys[y0 + r]);
            }
        }
    });
    let (cxs, cys) = (taps(w / 2, v.x, v.w), taps(h / 2, v.y, v.h));
    bands(&mut out.uv, w, |y0, rows| {
        for (r, row) in rows.chunks_mut(w).enumerate() {
            for x in 0..w / 2 {
                for c in 0..2 {
                    row[x * 2 + c] = sample(&src.uv, w, 2, c, cxs[x], cys[y0 + r]);
                }
            }
        }
    });
    *f = out;
}

/// Flips the frame left to right.
pub fn mirror(f: &mut Frame) {
    let w = f.width;
    for row in f.y.chunks_exact_mut(w) {
        row.reverse();
    }
    for row in f.uv.chunks_exact_mut(w) {
        // Reverse the pairs, keeping each pair's U before its V.
        row.reverse();
        for pair in row.as_chunks_mut::<2>().0 {
            pair.swap(0, 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: usize, h: usize) -> Frame {
        let mut f = Frame::new(w, h);
        for y in 0..h {
            for x in 0..w {
                f.y[y * w + x] = (16 + x * 200 / w) as u8;
            }
        }
        for y in 0..h / 2 {
            for x in 0..w / 2 {
                f.uv[y * w + x * 2] = (100 + x % 50) as u8;
                f.uv[y * w + x * 2 + 1] = 150;
            }
        }
        f
    }

    #[test]
    fn mirror_flips_and_keeps_u_before_v() {
        let mut f = gradient(8, 4);
        let before = f.clone();
        mirror(&mut f);
        assert_eq!(f.y[0], before.y[7]);
        assert_eq!(f.uv[0], before.uv[6], "U of the last pair comes first");
        assert_eq!(f.uv[1], before.uv[7]);
        mirror(&mut f);
        assert_eq!(f, before);
    }

    #[test]
    fn a_whole_view_changes_nothing_and_a_zoom_shows_the_middle() {
        let mut f = gradient(64, 36);
        let before = f.clone();
        crop(&mut f, View::WHOLE);
        assert_eq!(f, before);
        crop(
            &mut f,
            View {
                w: 0.5,
                h: 0.5,
                x: 0.25,
                y: 0.25,
            },
        );
        let mid = f.y[18 * 64 + 32];
        assert!((i32::from(mid) - i32::from(before.y[18 * 64 + 32])).abs() <= 3);
        assert!(
            f.y[18 * 64] > before.y[18 * 64] + 30,
            "the left edge now shows a quarter in"
        );
    }

    #[test]
    fn without_a_mask_blur_takes_the_whole_frame_and_with_one_spares_the_person() {
        let mut stripes = Frame::new(128, 72);
        for (i, v) in stripes.y.iter_mut().enumerate() {
            *v = if (i % 128) / 4 % 2 == 0 { 40 } else { 220 };
        }
        let mut all = stripes.clone();
        blur_background(&mut all, None);
        let spread = |f: &Frame| {
            let row = &f.y[36 * 128 + 32..36 * 128 + 96];
            row.iter().max().unwrap() - row.iter().min().unwrap()
        };
        assert!(spread(&all) < 20, "the stripes are gone");
        // A person over the left half: kept sharp there, blurred on the right.
        let mut data = vec![0u8; MASK_W * MASK_H];
        for y in 0..MASK_H {
            for x in 0..MASK_W / 2 - 20 {
                data[y * MASK_W + x] = 255;
            }
        }
        let mask = MaskView { data: &data };
        let halfmask = HalfMask::new(&mask, 128, 72);
        let mut half = stripes.clone();
        blur_background(&mut half, Some((&mask, &halfmask)));
        assert_eq!(
            half.y[36 * 128..36 * 128 + 40],
            stripes.y[36 * 128..36 * 128 + 40]
        );
        let right = &half.y[36 * 128 + 100..37 * 128];
        assert!(right.iter().max().unwrap() - right.iter().min().unwrap() < 60);
    }

    #[test]
    fn grain_settles_on_a_still_picture_and_motion_comes_through_at_once() {
        let mut d = Denoise::default();
        let mut base = Frame::new(32, 16);
        base.y.fill(120);
        let mut first = base.clone();
        d.apply(&mut first, None);
        let mut noisy = base.clone();
        noisy.y[5 * 32 + 5] = 126;
        d.apply(&mut noisy, None);
        assert!(
            noisy.y[5 * 32 + 5] < 124,
            "grain is pulled back toward the still picture"
        );
        let mut moved = base.clone();
        moved.y.fill(220);
        d.apply(&mut moved, None);
        assert!(moved.y[100] > 200, "a big change is not held back");
    }

    #[test]
    fn exposure_brightens_and_a_neutral_grade_changes_nothing() {
        let mut f = gradient(16, 8);
        let before = f.clone();
        grade(&mut f, &Grade::default(), None);
        assert_eq!(f, before);
        grade(
            &mut f,
            &Grade {
                exposure: 1.0,
                ..Grade::default()
            },
            None,
        );
        assert!(f.y[4 * 16 + 4] > before.y[4 * 16 + 4] + 10);
    }

    #[test]
    #[ignore]
    fn time_the_blur_at_720p() {
        let mut f = Frame::new(1280, 720);
        for (i, v) in f.y.iter_mut().enumerate() {
            *v = (i % 251) as u8;
        }
        let data = vec![128u8; MASK_W * MASK_H];
        let mask = MaskView { data: &data };
        let t = std::time::Instant::now();
        for _ in 0..30 {
            let _ = HalfMask::new(&mask, 1280, 720);
        }
        eprintln!(
            "half mask: {:.1} ms",
            t.elapsed().as_secs_f64() * 1e3 / 30.0
        );
        let half = HalfMask::new(&mask, 1280, 720);
        for with in [false, true] {
            let t = std::time::Instant::now();
            for _ in 0..30 {
                let mut g = f.clone();
                blur_background(&mut g, with.then_some((&mask, &half)));
            }
            eprintln!(
                "blur, mask {with}: {:.1} ms",
                t.elapsed().as_secs_f64() * 1e3 / 30.0
            );
        }
    }
}
