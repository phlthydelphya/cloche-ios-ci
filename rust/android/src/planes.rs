//! A camera image's YUV_420_888 planes copied into I420 planes, and the
//! bounds of a screen image's RGBA rows, with no libwebrtc, so the host's
//! `cargo test` checks them.

/// Whether `len` bytes hold a `width` x `height` RGBA image whose rows start
/// `stride` bytes apart. The last row needs only its pixels: an image
/// reader's buffer may stop there.
pub fn rgba_fits(len: usize, stride: usize, width: usize, height: usize) -> bool {
    let Some(row) = width.checked_mul(4) else {
        return false;
    };
    width > 0
        && height > 0
        && stride >= row
        && (height - 1)
            .checked_mul(stride)
            .and_then(|n| n.checked_add(row))
            .is_some_and(|needed| len >= needed)
}

/// One plane: its bytes and the distance between its rows.
pub struct Plane<T> {
    pub data: T,
    pub stride: usize,
}

impl<T> Plane<T> {
    pub fn new(data: T, stride: usize) -> Self {
        Self { data, stride }
    }
}

/// A YUV_420_888 image's chroma: `u` and `v` share `stride`, and step
/// `pixel_stride` bytes per sample (2 when interleaved).
pub struct Chroma<'a> {
    pub u: &'a [u8],
    pub v: &'a [u8],
    pub stride: usize,
    pub pixel_stride: usize,
}

/// Copies a `width` x `height` image into the I420 planes `dst`. False,
/// copying nothing, if a source or destination plane is too short for its
/// strides.
pub fn copy_to_i420(
    y: Plane<&[u8]>,
    chroma: Chroma,
    width: usize,
    height: usize,
    dst: [Plane<&mut [u8]>; 3],
) -> bool {
    let Chroma {
        u,
        v,
        stride: uv_stride,
        pixel_stride: uv_pixel_stride,
    } = chroma;
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    if width == 0 || height == 0 || y.stride < width || uv_pixel_stride == 0 {
        return false;
    }
    let needed = |rows: usize, stride: usize, last: usize| (rows - 1) * stride + last;
    let uv_needed = needed(ch, uv_stride, (cw - 1) * uv_pixel_stride + 1);
    let [dy, du, dv] = &dst;
    let fits = y.data.len() >= needed(height, y.stride, width)
        && u.len() >= uv_needed
        && v.len() >= uv_needed
        && dy.stride >= width
        && dy.data.len() >= needed(height, dy.stride, width)
        && [du, dv]
            .iter()
            .all(|d| d.stride >= cw && d.data.len() >= needed(ch, d.stride, cw));
    if !fits {
        return false;
    }
    let [dy, du, dv] = dst;
    for row in 0..height {
        dy.data[row * dy.stride..][..width].copy_from_slice(&y.data[row * y.stride..][..width]);
    }
    for (src, d) in [(u, du), (v, dv)] {
        for row in 0..ch {
            let line = &src[row * uv_stride..];
            let out = &mut d.data[row * d.stride..][..cw];
            if uv_pixel_stride == 1 {
                out.copy_from_slice(&line[..cw]);
            } else {
                for (col, px) in out.iter_mut().enumerate() {
                    *px = line[col * uv_pixel_stride];
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chroma<'a>(u: &'a [u8], v: &'a [u8], stride: usize, pixel_stride: usize) -> Chroma<'a> {
        Chroma {
            u,
            v,
            stride,
            pixel_stride,
        }
    }

    fn i420(width: usize, height: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let c = width.div_ceil(2) * height.div_ceil(2);
        (vec![0; width * height], vec![0; c], vec![0; c])
    }

    #[test]
    fn interleaved_planes_with_padding_become_i420() {
        // 4x2 luma with stride 6; chroma 2x1, interleaved (pixel stride 2).
        let y = [1, 2, 3, 4, 0, 0, 5, 6, 7, 8];
        let (u, v) = ([10, 20, 11], [30, 40, 31]);
        let (mut dy, mut du, mut dv) = i420(4, 2);
        let dst = [
            Plane::new(&mut dy[..], 4),
            Plane::new(&mut du[..], 2),
            Plane::new(&mut dv[..], 2),
        ];
        assert!(copy_to_i420(
            Plane::new(&y[..], 6),
            chroma(&u, &v, 4, 2),
            4,
            2,
            dst
        ));
        assert_eq!(dy, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!((du, dv), (vec![10, 11], vec![30, 31]));
    }

    #[test]
    fn planar_chroma_copies_whole_rows() {
        let y = [7u8; 6];
        let (u, v) = ([1, 2, 9], [3, 4, 9]);
        let (mut dy, mut du, mut dv) = i420(3, 2);
        let dst = [
            Plane::new(&mut dy[..], 3),
            Plane::new(&mut du[..], 2),
            Plane::new(&mut dv[..], 2),
        ];
        assert!(copy_to_i420(
            Plane::new(&y[..], 3),
            chroma(&u, &v, 3, 1),
            3,
            2,
            dst
        ));
        assert_eq!((du, dv), (vec![1, 2], vec![3, 4]));
    }

    #[test]
    fn rgba_rows_fit_only_when_every_pixel_is_there() {
        assert!(rgba_fits(4 * 2 * 3, 8, 2, 3), "tight rows");
        assert!(
            rgba_fits(12 * 2 + 8, 12, 2, 3),
            "padded rows, the last cut short"
        );
        assert!(!rgba_fits(12 * 2 + 7, 12, 2, 3), "a pixel short");
        assert!(!rgba_fits(100, 7, 2, 3), "stride under the width");
        assert!(!rgba_fits(100, 8, 0, 3));
        assert!(!rgba_fits(100, 8, 2, 0));
        assert!(!rgba_fits(usize::MAX, usize::MAX, 2, 3), "overflow");
    }

    #[test]
    fn short_planes_are_refused() {
        let c = [0u8; 3];
        let check = |y: &[u8], y_stride, u: &[u8], dst_y_len| {
            let (mut dy, mut du, mut dv) = i420(4, 2);
            let dst = [
                Plane::new(&mut dy[..dst_y_len], 4),
                Plane::new(&mut du[..], 2),
                Plane::new(&mut dv[..], 2),
            ];
            copy_to_i420(Plane::new(y, y_stride), chroma(u, &c, 4, 2), 4, 2, dst)
        };
        assert!(check(&[0; 10], 6, &c, 8), "the case that fits");
        assert!(!check(&[0; 9], 6, &c, 8), "luma one byte short");
        assert!(!check(&[0; 10], 6, &c[..2], 8), "chroma one byte short");
        assert!(!check(&[0; 10], 3, &c, 8), "stride under the width");
        assert!(!check(&[0; 10], 6, &c, 7), "destination one byte short");
        let none = [
            Plane::new(&mut [][..], 0),
            Plane::new(&mut [][..], 0),
            Plane::new(&mut [][..], 0),
        ];
        assert!(!copy_to_i420(
            Plane::new(&[][..], 0),
            chroma(&[], &[], 0, 1),
            0,
            0,
            none
        ));
    }
}
