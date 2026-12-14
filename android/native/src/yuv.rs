//! YUV 4:2:0 to RGBA, for the MediaCodec ByteBuffer path.
//!
//! Plain Rust so the conversion is testable on any host: the decoder that
//! produces the planes is Android-only, the maths is not.
//!
//! Chroma is shared by each 2x2 block, so a pair of pixels in a row costs one
//! chroma lookup and two luma lookups. That matters: at 1080p60 this writes
//! over 500 MB/s, and the per-pixel form (three multiplies each) does not keep
//! up on a phone.

/// BT.601 limited range, in the 1/256 fixed point the reference formulas use.
///
/// The tables hold the *unshifted* products, so a pixel is a few integer adds,
/// one shift and a clamp — exactly the value the plain formula produces, with
/// no rounding of its own.
pub(crate) mod tables {
    /// `298 * (y - 16) + 128`, the luma part of every channel plus its
    /// rounding term.
    static LUMA: [i32; 256] = luma_table();
    /// `409 * (v - 128)`: red.
    static RED: [i32; 256] = chroma_table(409);
    /// `-100 * (u - 128)`: green, the U half.
    static GREEN_U: [i32; 256] = chroma_table(-100);
    /// `-208 * (v - 128)`: green, the V half.
    static GREEN_V: [i32; 256] = chroma_table(-208);
    /// `516 * (u - 128)`: blue.
    static BLUE: [i32; 256] = chroma_table(516);

    const fn luma_table() -> [i32; 256] {
        let mut table = [0i32; 256];
        let mut value = 0usize;
        while value < 256 {
            table[value] = 298 * (value as i32 - 16) + 128;
            value += 1;
        }
        table
    }

    const fn chroma_table(coefficient: i32) -> [i32; 256] {
        let mut table = [0i32; 256];
        let mut value = 0usize;
        while value < 256 {
            table[value] = coefficient * (value as i32 - 128);
            value += 1;
        }
        table
    }

    /// One 1/256-fixed-point sample, shifted and clamped to a byte.
    #[inline(always)]
    fn channel(value: i32) -> u8 {
        let value = value >> 8;
        if value < 0 {
            0
        } else if value > 255 {
            255
        } else {
            value as u8
        }
    }

    /// The four bytes of one pixel. `luma` is already a [`LUMA`] entry.
    #[inline(always)]
    fn pixel(out: &mut [u8], luma: i32, red: i32, green: i32, blue: i32) {
        out[0] = channel(luma + red);
        out[1] = channel(luma + green);
        out[2] = channel(luma + blue);
        out[3] = 255;
    }

    /// One row of RGBA. `chroma_mult` strides a 2x2 block's sample: 1 for
    /// planar I420 (one byte per block) and 2 for NV12, whose half-height
    /// plane interleaves U and V so a block's sample sits two bytes apart.
    pub(crate) fn row(
        out: &mut [u8],
        luma_row: &[u8],
        u_row: &[u8],
        v_row: &[u8],
        width: usize,
        chroma_mult: usize,
    ) {
        let mut column = 0;
        while column < width {
            let chroma = (column >> 1) * chroma_mult;
            let u = u_row.get(chroma).copied().unwrap_or(128) as usize;
            let v = v_row.get(chroma).copied().unwrap_or(128) as usize;
            let red = RED[v];
            let green = GREEN_U[u] + GREEN_V[v];
            let blue = BLUE[u];
            // Both pixels of the block share the chroma above.
            for at in column..(column + 2).min(width) {
                pixel(
                    &mut out[at * 4..at * 4 + 4],
                    LUMA[luma_row[at] as usize],
                    red,
                    green,
                    blue,
                );
            }
            column += 2;
        }
    }

    #[cfg(test)]
    pub(crate) fn channels(luma: u8, u: u8, v: u8) -> [u8; 3] {
        let u = u as usize;
        let v = v as usize;
        let base = LUMA[luma as usize];
        [
            channel(base + RED[v]),
            channel(base + GREEN_U[u] + GREEN_V[v]),
            channel(base + BLUE[u]),
        ]
    }
}

/// Write straight into the texture backing. Video alpha is always 255, so
/// these bytes already satisfy egui’s premultiplied Color32 invariant.
fn image(width: usize, height: usize) -> egui::ColorImage {
    egui::ColorImage::new(
        [width, height],
        vec![egui::Color32::TRANSPARENT; width * height],
    )
}

pub(crate) fn nv12_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
) -> egui::ColorImage {
    let y_size = stride * slice;
    let mut image = image(width, height);
    if width == 0 || width > stride || height > slice || data.len() < y_size + stride * (slice / 2)
    {
        return image;
    }
    let out = image.as_raw_mut();
    for row in 0..height {
        let luma = &data[row * stride..row * stride + width];
        // The interleaved plane holds U,V per 2x2 block: `u` starts at the
        // row's first byte, `v` one byte in, both stepping two bytes.
        let chroma = y_size + (row / 2) * stride;
        // `v` starts one byte in and needs the same trailing bytes as `u`,
        // which the last row does not have: reading to the end of the buffer
        // is enough, and `row` tolerates the short tail.
        let (Some(u), Some(v)) = (data.get(chroma..chroma + width), data.get(chroma + 1..)) else {
            break;
        };
        let start = row * width * 4;
        tables::row(&mut out[start..start + width * 4], luma, u, v, width, 2);
    }
    image
}

pub(crate) fn i420_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
) -> egui::ColorImage {
    let y_size = stride * slice;
    let chroma_stride = stride / 2;
    let u_size = chroma_stride * (slice / 2);
    let mut image = image(width, height);
    if width == 0 || width > stride || height > slice || data.len() < y_size + u_size * 2 {
        return image;
    }
    let out = image.as_raw_mut();
    for row in 0..height {
        let luma = &data[row * stride..row * stride + width];
        let plane = y_size + (row / 2) * chroma_stride;
        let (Some(u), Some(v)) = (
            data.get(plane..plane + chroma_stride),
            data.get(plane + u_size..plane + u_size + chroma_stride),
        ) else {
            break;
        };
        let start = row * width * 4;
        // I420: one chroma byte per block in each separate plane.
        tables::row(&mut out[start..start + width * 4], luma, u, v, width, 1);
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The plain per-pixel formula, kept as the specification the tables must
    /// reproduce exactly.
    fn reference(y: u8, u: u8, v: u8) -> [u8; 3] {
        let y = i32::from(y) - 16;
        let u = i32::from(u) - 128;
        let v = i32::from(v) - 128;
        [
            ((298 * y + 409 * v + 128) >> 8).clamp(0, 255) as u8,
            ((298 * y - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8,
            ((298 * y + 516 * u + 128) >> 8).clamp(0, 255) as u8,
        ]
    }

    #[test]
    fn the_tables_reproduce_the_per_pixel_formula() {
        for y in 0..=255u8 {
            for u in (0..=255u8).step_by(7) {
                for v in (0..=255u8).step_by(7) {
                    assert_eq!(
                        tables::channels(y, u, v),
                        reference(y, u, v),
                        "y={y} u={u} v={v}"
                    );
                }
            }
        }
    }

    #[test]
    fn nv12_pairs_the_two_pixels_of_a_block() {
        let mut nv12 = Vec::new();
        // Two luma rows, then one interleaved chroma row for both blocks.
        nv12.extend_from_slice(&[81, 145, 81, 145]); // luma row 0
        nv12.extend_from_slice(&[200, 16, 200, 16]); // luma row 1
        nv12.extend_from_slice(&[90, 240, 54, 34]); // (U,V) per block
        let rgba = nv12_to_rgba(&nv12, 4, 2, 4, 2);
        let rgba = rgba.as_raw();
        // The first block's two pixels differ only in luma.
        assert_eq!(&rgba[..3], &reference(81, 90, 240)[..]);
        assert_eq!(&rgba[4..7], &reference(145, 90, 240)[..]);
        // The second block reads the next four-byte chroma pair.
        assert_eq!(&rgba[8..11], &reference(81, 54, 34)[..]);
        assert_eq!(&rgba[12..15], &reference(145, 54, 34)[..]);
        // Row 1 shares the chroma row with row 0, not the luma.
        assert_eq!(&rgba[16..19], &reference(200, 90, 240)[..]);
        assert_eq!(&rgba[24..27], &reference(200, 54, 34)[..]);
        for pixel in 0..8 {
            assert_eq!(rgba[pixel * 4 + 3], 255);
        }
    }

    #[test]
    fn i420_reads_the_two_planes_separately() {
        let mut i420 = Vec::new();
        i420.extend_from_slice(&[81, 81]); // luma row 0
        i420.extend_from_slice(&[81, 81]); // luma row 1
        i420.extend_from_slice(&[90]); // U plane: one block
        i420.extend_from_slice(&[240]); // V plane
        let rgba = i420_to_rgba(&i420, 2, 2, 2, 2);
        let rgba = rgba.as_raw();
        let expected = reference(81, 90, 240);
        for pixel in 0..4 {
            assert_eq!(&rgba[pixel * 4..pixel * 4 + 3], &expected[..]);
            assert_eq!(rgba[pixel * 4 + 3], 255);
        }
    }

    #[test]
    fn a_short_buffer_yields_a_black_picture_instead_of_panicking() {
        let rgba = nv12_to_rgba(&[1, 2, 3], 4, 4, 4, 4);
        let rgba = rgba.as_raw();
        assert_eq!(rgba.len(), 4 * 4 * 4);
        assert!(rgba.iter().all(|byte| *byte == 0));
    }
}
