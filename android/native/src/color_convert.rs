//! CPU color conversion for YUV ByteBuffer outputs (NV12, I420, I444, P010).
//!
//! Pure Rust and independent of MediaCodec so every matrix, range and HDR
//! mapping is unit-testable on the host. Matrices and range scaling come from
//! `RenderColor::transform`; PQ (ST 2084) and HLG inputs are tone-mapped to SDR.

use farwing_client_core::media::video_color::VideoColorSpace;
pub use farwing_client_core::media::video_color::{ColorMatrix, RenderColor};

/// H.273 transfer characteristic for PQ (SMPTE ST 2084).
pub const TRANSFER_PQ: u8 = 16;
/// H.273 transfer characteristic for HLG.
pub const TRANSFER_HLG: u8 = 18;

/// Reference white in nits used to normalize PQ tone mapping onto SDR.
const PQ_SDR_WHITE_NITS: f32 = 203.0;
/// Linear point below which PQ-mapped linear light passes through unchanged.
const PQ_KNEE: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorInfo {
    pub render: RenderColor,
    /// H.273 transfer characteristic (`16` = PQ, `18` = HLG); SDR otherwise.
    pub transfer: u8,
}

impl Default for ColorInfo {
    fn default() -> Self {
        Self {
            render: RenderColor::default(),
            transfer: 0,
        }
    }
}

impl From<VideoColorSpace> for ColorInfo {
    fn from(color: VideoColorSpace) -> Self {
        Self {
            render: RenderColor::from(color),
            transfer: color.transfer,
        }
    }
}

impl From<Option<VideoColorSpace>> for ColorInfo {
    fn from(color: Option<VideoColorSpace>) -> Self {
        Self::from_color_space(color)
    }
}

impl ColorInfo {
    pub fn from_color_space(color: Option<VideoColorSpace>) -> Self {
        color.map(Self::from).unwrap_or_default()
    }

    pub fn is_pq(&self) -> bool {
        self.transfer == TRANSFER_PQ
            || self.render.hdr_peak_nits.is_some() && self.transfer != TRANSFER_HLG
    }

    pub fn is_hlg(&self) -> bool {
        self.transfer == TRANSFER_HLG
    }

    /// Translate Android `MediaFormat` color keys into an H.273 `ColorInfo`.
    /// Android keys: `color-standard` (1=BT709, 2/4=BT601, 6=BT2020),
    /// `color-transfer` (6=ST2084 PQ, 7=HLG), `color-range` (1=full, 2=limited).
    pub fn from_media_format(
        standard: Option<i32>,
        transfer: Option<i32>,
        range: Option<i32>,
    ) -> Self {
        let matrix = match standard {
            Some(1) => 1,
            Some(6) => 9,
            Some(2) | Some(4) => 6,
            _ => 2,
        };
        let transfer_h273 = match transfer {
            Some(6) => 16,
            Some(7) => 18,
            Some(1) => 8,
            Some(2) => 13,
            _ => 13,
        };
        let range_h273 = match range {
            Some(1) => 2,
            _ => 1,
        };
        Self::from(VideoColorSpace {
            primaries: matrix,
            transfer: transfer_h273,
            matrix,
            range: range_h273,
            hdr_metadata: None,
        })
    }
}

/// Byte layout of a P010 semi-planar frame inside a MediaCodec output slice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct P010Layout {
    /// Luma row stride in bytes.
    pub y_stride: usize,
    /// Interleaved UV row stride in bytes.
    pub uv_stride: usize,
    /// Luma plane height in rows before the UV plane.
    pub slice_height: usize,
    /// Byte offset from the frame slice start to the first UV row.
    pub uv_offset: usize,
}

/// Choose a P010 byte-stride / slice layout proven to fit `buffer_len`.
///
/// MediaFormat `stride` is sometimes reported in pixels (samples) and sometimes
/// in bytes; a byte stride of `stride * 2` is tried first and accepted only when
/// every luma and chroma sample of a `width`x`height` picture fits inside
/// `buffer_len`, falling back to `stride` as bytes (and tight `height` slice
/// height). Returns `None` when no candidate fits so callers drop cleanly.
pub fn p010_layout(
    buffer_len: usize,
    width: usize,
    height: usize,
    stride: usize,
    slice_height: usize,
) -> Option<P010Layout> {
    if buffer_len == 0 || width == 0 || height == 0 || stride == 0 {
        return None;
    }
    // Each luma sample is a u16 (2 bytes). Each chroma row has ceil(w/2) U,V pairs.
    let min_y_row = width.checked_mul(2)?;
    let min_uv_row = width.div_ceil(2).checked_mul(4)?;
    let uv_rows = height.div_ceil(2);

    let mut y_strides = Vec::with_capacity(2);
    if let Some(bytes) = stride.checked_mul(2) {
        y_strides.push(bytes);
    }
    if !y_strides.contains(&stride) {
        y_strides.push(stride);
    }

    let mut slices = Vec::with_capacity(2);
    if slice_height >= height {
        slices.push(slice_height);
    }
    if !slices.contains(&height) {
        slices.push(height);
    }

    for y_stride in y_strides {
        if y_stride < min_y_row || y_stride % 2 != 0 {
            continue;
        }
        let uv_stride = y_stride;
        if uv_stride < min_uv_row || uv_stride % 2 != 0 {
            continue;
        }
        for rows in &slices {
            let Some(uv_offset) = y_stride.checked_mul(*rows) else {
                continue;
            };
            // Last byte touched in the luma plane and in the UV plane.
            let Some(y_end) = (height - 1)
                .checked_mul(y_stride)
                .and_then(|v| v.checked_add(min_y_row))
            else {
                continue;
            };
            let Some(uv_end) = uv_offset
                .checked_add((uv_rows - 1).checked_mul(uv_stride)?)
                .and_then(|v| v.checked_add(min_uv_row))
            else {
                continue;
            };
            if y_end <= uv_offset && uv_end <= buffer_len {
                return Some(P010Layout {
                    y_stride,
                    uv_stride,
                    slice_height: *rows,
                    uv_offset,
                });
            }
        }
    }
    None
}

// SMPTE ST 2084 constants.
const PQ_M1: f32 = 2610.0 / 16384.0;
const PQ_M2: f32 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f32 = 3424.0 / 4096.0;
const PQ_C2: f32 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f32 = 2392.0 / 4096.0 * 32.0;

/// SMPTE ST 2084 EOTF from normalized PQ signal [0, 1] to linear nits [0, 10000].
pub fn pq_eotf_nits(signal: f32) -> f32 {
    if !signal.is_finite() || signal <= 0.0 {
        return 0.0;
    }
    let signal = signal.min(1.0);
    let p = signal.powf(1.0 / PQ_M2);
    let num = (p - PQ_C1).max(0.0);
    let den = (PQ_C2 - PQ_C3 * p).max(1e-6);
    (num / den).powf(1.0 / PQ_M1) * 10_000.0
}

/// HLG (BT.2100) inverse OETF from normalized signal [0, 1] to linear [0, 1].
pub fn hlg_eotf(signal: f32) -> f32 {
    const A: f32 = 0.17883277;
    const B: f32 = 0.28466892;
    const C: f32 = 0.55991073;
    if !signal.is_finite() || signal <= 0.0 {
        return 0.0;
    }
    let e = signal.min(1.0);
    if e <= 0.5 {
        (e * e) / 3.0
    } else {
        (((e - C) / A).exp() + B) / 12.0
    }
}

#[inline]
fn srgb_oetf(linear: f32) -> f32 {
    let v = if linear.is_finite() {
        linear.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn linear_to_u8(linear: f32) -> u8 {
    (srgb_oetf(linear) * 255.0).round().clamp(0.0, 255.0) as u8
}

#[inline]
fn pq_tone_map(linear_nits: f32) -> f32 {
    let x = if linear_nits.is_finite() {
        (linear_nits / PQ_SDR_WHITE_NITS).max(0.0).min(1e6)
    } else {
        1.0
    };
    if x <= PQ_KNEE {
        x
    } else {
        let span = 1.0 - PQ_KNEE;
        PQ_KNEE + span * (1.0 - (-(x - PQ_KNEE) / span).exp())
    }
}

/// BT.2020 -> BT.709 linear-light gamut matrix (sRGB/Rec.709 primaries output).
#[inline]
fn bt2020_to_bt709(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        (1.660_496 * r - 0.587_656 * g - 0.072_840 * b).max(0.0),
        (-0.124_547 * r + 1.132_895 * g - 0.008_348 * b).max(0.0),
        (-0.018_154 * r - 0.100_597 * g + 1.118_751 * b).max(0.0),
    ]
}

struct SdrTables8 {
    ty: [[i32; 256]; 3],
    tu: [[i32; 256]; 3],
    tv: [[i32; 256]; 3],
    off: [i32; 3],
}

impl SdrTables8 {
    fn new(rows: [[f32; 4]; 3]) -> Self {
        let mut tables = Self {
            ty: [[0; 256]; 3],
            tu: [[0; 256]; 3],
            tv: [[0; 256]; 3],
            off: [0; 3],
        };
        for c in 0..3 {
            tables.off[c] = (rows[c][3] * 65_536.0).round() as i32;
            for s in 0..256 {
                let norm = s as f32 / 255.0;
                tables.ty[c][s] = (rows[c][0] * norm * 65_536.0).round() as i32;
                tables.tu[c][s] = (rows[c][1] * norm * 65_536.0).round() as i32;
                tables.tv[c][s] = (rows[c][2] * norm * 65_536.0).round() as i32;
            }
        }
        tables
    }

    #[inline(always)]
    fn pixel(&self, y: usize, u: usize, v: usize) -> [u8; 3] {
        let mut out = [0u8; 3];
        for c in 0..3 {
            let sum =
                self.ty[c][y & 0xff] + self.tu[c][u & 0xff] + self.tv[c][v & 0xff] + self.off[c];
            out[c] = ((sum * 255 + 32_768) >> 16).clamp(0, 255) as u8;
        }
        out
    }
}

struct SdrTables10 {
    ty: Vec<i32>,
    tu: Vec<i32>,
    tv: Vec<i32>,
    off: [i32; 3],
}

impl SdrTables10 {
    fn new(rows: [[f32; 4]; 3]) -> Self {
        let mut tables = Self {
            ty: vec![0; 1024 * 3],
            tu: vec![0; 1024 * 3],
            tv: vec![0; 1024 * 3],
            off: [0; 3],
        };
        for c in 0..3 {
            tables.off[c] = (rows[c][3] * 65_536.0).round() as i32;
            for code in 0..1024 {
                // High-aligned P010 sample for this 10-bit code, normalized to [0, 1].
                let norm = ((code as u32) << 6) as f32 / 65_535.0;
                tables.ty[c * 1024 + code] = (rows[c][0] * norm * 65_536.0).round() as i32;
                tables.tu[c * 1024 + code] = (rows[c][1] * norm * 65_536.0).round() as i32;
                tables.tv[c * 1024 + code] = (rows[c][2] * norm * 65_536.0).round() as i32;
            }
        }
        tables
    }

    #[inline(always)]
    fn pixel(&self, y: usize, u: usize, v: usize) -> [u8; 3] {
        let (y, u, v) = (y & 1023, u & 1023, v & 1023);
        let mut out = [0u8; 3];
        for c in 0..3 {
            let base = c * 1024;
            let sum = self.ty[base + y] + self.tu[base + u] + self.tv[base + v] + self.off[c];
            out[c] = ((sum * 255 + 32_768) >> 16).clamp(0, 255) as u8;
        }
        out
    }
}

const LUT_SIZE: usize = 4096;

struct HdrKernel {
    rows: [[f32; 4]; 3],
    /// P010 u16 samples are normalized with 1/65535, 8-bit with 1/255.
    sample_scale: f32,
    lut: Vec<f32>,
    pq: bool,
    gamut_2020: bool,
}

impl HdrKernel {
    fn new(color: ColorInfo, bit_depth: u8) -> Self {
        let pq = color.is_pq();
        let lut = (0..=LUT_SIZE)
            .map(|i| {
                let signal = i as f32 / LUT_SIZE as f32;
                if pq {
                    pq_eotf_nits(signal)
                } else {
                    hlg_eotf(signal)
                }
            })
            .collect();
        Self {
            rows: color.render.transform(bit_depth),
            sample_scale: if bit_depth == 10 {
                1.0 / 65_535.0
            } else {
                1.0 / 255.0
            },
            lut,
            pq,
            gamut_2020: color.render.matrix == ColorMatrix::Bt2020 || pq,
        }
    }

    #[inline]
    fn lookup(&self, signal: f32) -> f32 {
        if !signal.is_finite() || signal <= 0.0 {
            return self.lut[0];
        }
        if signal >= 1.0 {
            return self.lut[LUT_SIZE];
        }
        let pos = signal * LUT_SIZE as f32;
        let idx = pos as usize;
        if idx >= LUT_SIZE {
            return self.lut[LUT_SIZE];
        }
        let frac = pos - idx as f32;
        self.lut[idx] + (self.lut[idx + 1] - self.lut[idx]) * frac
    }

    #[inline]
    fn pixel(&self, y: u32, u: u32, v: u32) -> [u8; 3] {
        let sample = [
            y as f32 * self.sample_scale,
            u as f32 * self.sample_scale,
            v as f32 * self.sample_scale,
            1.0,
        ];
        let apply = |row: [f32; 4]| row.iter().zip(sample).map(|(a, b)| a * b).sum::<f32>();
        let r = apply(self.rows[0]);
        let g = apply(self.rows[1]);
        let b = apply(self.rows[2]);
        let (lr, lg, lb) = (self.lookup(r), self.lookup(g), self.lookup(b));
        let linear = if self.pq {
            let [r, g, b] = if self.gamut_2020 {
                bt2020_to_bt709(lr, lg, lb)
            } else {
                [lr, lg, lb]
            };
            [pq_tone_map(r), pq_tone_map(g), pq_tone_map(b)]
        } else {
            // HLG SDR fallback: scene-linear EOTF -> gamut -> OOTF gamma 1.2 -> exposure.
            let [r, g, b] = if self.gamut_2020 {
                bt2020_to_bt709(lr, lg, lb)
            } else {
                [lr, lg, lb]
            };
            const EXPOSURE: f32 = 2.2;
            [
                (r.powf(1.2) * EXPOSURE).min(1.0),
                (g.powf(1.2) * EXPOSURE).min(1.0),
                (b.powf(1.2) * EXPOSURE).min(1.0),
            ]
        };
        [
            linear_to_u8(linear[0]),
            linear_to_u8(linear[1]),
            linear_to_u8(linear[2]),
        ]
    }
}

enum Kernel {
    Sdr8(Box<SdrTables8>),
    Sdr10(Box<SdrTables10>),
    Hdr(Box<HdrKernel>),
}

impl Kernel {
    fn new(color: ColorInfo, bit_depth: u8) -> Self {
        if color.is_pq() || color.is_hlg() {
            return Self::Hdr(Box::new(HdrKernel::new(color, bit_depth)));
        }
        let rows = color.render.transform(bit_depth);
        if bit_depth == 10 {
            Self::Sdr10(Box::new(SdrTables10::new(rows)))
        } else {
            Self::Sdr8(Box::new(SdrTables8::new(rows)))
        }
    }

    /// `y`, `u`, `v` are byte samples for 8-bit kernels and u16 P010 samples
    /// for 10-bit kernels (SDR10 tables index `sample >> 6` via low bits).
    #[inline(always)]
    fn pixel8(&self, y: u8, u: u8, v: u8) -> [u8; 3] {
        match self {
            Self::Sdr8(t) => t.pixel(y as usize, u as usize, v as usize),
            Self::Sdr10(_) => [0, 0, 0],
            Self::Hdr(h) => h.pixel(y as u32, u as u32, v as u32),
        }
    }

    #[inline(always)]
    fn pixel10(&self, y: u16, u: u16, v: u16) -> [u8; 3] {
        match self {
            Self::Sdr8(_) => [0, 0, 0],
            Self::Sdr10(t) => t.pixel((y >> 6) as usize, (u >> 6) as usize, (v >> 6) as usize),
            Self::Hdr(h) => h.pixel(y as u32, u as u32, v as u32),
        }
    }
}

fn image(width: usize, height: usize) -> egui::ColorImage {
    egui::ColorImage::new(
        [width, height],
        vec![egui::Color32::from_rgba_premultiplied(0, 0, 0, 255); width.saturating_mul(height)],
    )
}

fn write_pixel(out: &mut [u8], x: usize, rgb: [u8; 3]) {
    if let Some(dst) = out.get_mut(x * 4..x * 4 + 4) {
        dst[0] = rgb[0];
        dst[1] = rgb[1];
        dst[2] = rgb[2];
        dst[3] = 255;
    }
}

fn luma_end_checked(
    width: usize,
    height: usize,
    left: usize,
    top: usize,
    stride: usize,
    data_len: usize,
) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_end = left.checked_add(width)?;
    if row_end > stride {
        return None;
    }
    let last_row = top.checked_add(height)?.checked_sub(1)?;
    let end = last_row.checked_mul(stride)?.checked_add(row_end)?;
    (end <= data_len).then_some(end)
}

pub fn nv12_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    nv12_to_rgba_cropped(data, 0, 0, width, height, stride, slice, color)
}

pub fn nv12_to_rgba_cropped(
    data: &[u8],
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    let mut image = image(width, height);
    // Undersized or inconsistent planes yield a clean opaque-black image.
    if luma_end_checked(width, height, left, top, stride, data.len()).is_none() {
        return image;
    }
    let Some(y_size) = stride.checked_mul(slice) else {
        return image;
    };
    let Some(last_sy) = top.checked_add(height).and_then(|v| v.checked_sub(1)) else {
        return image;
    };
    let uv_bounds = last_sy
        .checked_div(2)
        .and_then(|r| r.checked_mul(stride))
        .and_then(|r| y_size.checked_add(r))
        .and_then(|row_start| {
            left.checked_add(width)
                .and_then(|e| e.checked_sub(1))
                .map(|last_col| (row_start, last_col / 2 * 2))
        });
    let Some((uv_last_row, last_pair)) = uv_bounds else {
        return image;
    };
    let Some(uv_end) = last_pair
        .checked_add(2)
        .and_then(|e| uv_last_row.checked_add(e))
    else {
        return image;
    };
    if last_pair + 2 > stride || uv_end > data.len() {
        return image;
    }

    let kernel = Kernel::new(color, 8);
    let out = image.as_raw_mut();
    for y in 0..height {
        let sy = top + y;
        let luma_start = sy * stride + left;
        let luma = &data[luma_start..luma_start + width];
        let uv_start = y_size + (sy / 2) * stride;
        let uv_row = &data[uv_start..];
        let row_out = &mut out[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let ci = (left + x) / 2 * 2;
            write_pixel(
                row_out,
                x,
                kernel.pixel8(luma[x], uv_row[ci], uv_row[ci + 1]),
            );
        }
    }
    image
}

pub fn i420_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    i420_to_rgba_cropped(data, 0, 0, width, height, stride, slice, color)
}

pub fn i420_to_rgba_cropped(
    data: &[u8],
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    let mut image = image(width, height);
    if luma_end_checked(width, height, left, top, stride, data.len()).is_none() {
        return image;
    }
    let chroma_stride = stride.div_ceil(2);
    let Some(y_size) = stride.checked_mul(slice) else {
        return image;
    };
    let Some(u_size) = chroma_stride.checked_mul(slice.div_ceil(2)) else {
        return image;
    };
    let bounds = top
        .checked_add(height)
        .and_then(|v| v.checked_sub(1))
        .map(|last_sy| last_sy / 2 * chroma_stride)
        .and_then(|c_off| {
            left.checked_add(width)
                .and_then(|v| v.checked_sub(1))
                .map(|last_col| (c_off, last_col / 2))
        })
        .and_then(|(c_off, last_ci)| {
            let u_end = y_size
                .checked_add(c_off)?
                .checked_add(last_ci)?
                .checked_add(1)?;
            let v_end = y_size
                .checked_add(u_size)?
                .checked_add(c_off)?
                .checked_add(last_ci)?
                .checked_add(1)?;
            Some((last_ci + 1, u_end, v_end))
        });
    let Some((c_need, u_end, v_end)) = bounds else {
        return image;
    };
    if c_need > chroma_stride || u_end > data.len() || v_end > data.len() {
        return image;
    }

    let kernel = Kernel::new(color, 8);
    let out = image.as_raw_mut();
    for y in 0..height {
        let sy = top + y;
        let luma_start = sy * stride + left;
        let luma = &data[luma_start..luma_start + width];
        let u_row_start = y_size + (sy / 2) * chroma_stride;
        let v_row_start = y_size + u_size + (sy / 2) * chroma_stride;
        let u_row = &data[u_row_start..];
        let v_row = &data[v_row_start..];
        let row_out = &mut out[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let ci = (left + x) / 2;
            write_pixel(row_out, x, kernel.pixel8(luma[x], u_row[ci], v_row[ci]));
        }
    }
    image
}

/// Packed planar I444: plane 0 (Y/G), plane 1 (Cb/B), plane 2 (Cr/R), each
/// `stride * slice` bytes apart.
pub fn i444_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    i444_to_rgba_cropped(data, 0, 0, width, height, stride, slice, color)
}

pub fn i444_to_rgba_cropped(
    data: &[u8],
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    stride: usize,
    slice: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    let mut image = image(width, height);
    let Some(luma_end) = luma_end_checked(width, height, left, top, stride, data.len()) else {
        return image;
    };
    let Some(plane_size) = stride.checked_mul(slice) else {
        return image;
    };
    // Last byte read in Y plane (relative to Y plane base) and full V plane end.
    let rel_end = luma_end; // luma_end is relative to data start (Y plane base == 0).
    if rel_end > plane_size {
        return image;
    }
    let uv_ok = plane_size
        .checked_mul(2)
        .and_then(|v_base| v_base.checked_add(rel_end))
        .is_some_and(|v_end| v_end <= data.len());
    if !uv_ok {
        return image;
    }

    let kernel = Kernel::new(color, 8);
    let out = image.as_raw_mut();
    for y in 0..height {
        let row_off = (top + y) * stride + left;
        let y_row = &data[row_off..];
        let u_row = &data[plane_size + row_off..];
        let v_row = &data[2 * plane_size + row_off..];
        let row_out = &mut out[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            write_pixel(row_out, x, kernel.pixel8(y_row[x], u_row[x], v_row[x]));
        }
    }
    image
}

#[inline(always)]
fn u16_le(row: &[u8], at: usize) -> u16 {
    match (row.get(at), row.get(at + 1)) {
        (Some(&lo), Some(&hi)) => u16::from_le_bytes([lo, hi]),
        _ => 0,
    }
}

pub fn p010_to_rgba(
    data: &[u8],
    width: usize,
    height: usize,
    layout: P010Layout,
    color: ColorInfo,
) -> egui::ColorImage {
    p010_to_rgba_cropped(data, layout, 0, 0, width, height, color)
}

/// Convert a P010 frame using a layout already validated by `p010_layout`.
/// Undersized slices or invalid layouts yield a clean opaque-black image and
/// never read outside `data`.
pub fn p010_to_rgba_cropped(
    data: &[u8],
    layout: P010Layout,
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    color: ColorInfo,
) -> egui::ColorImage {
    let mut image = image(width, height);
    if width == 0 || height == 0 {
        return image;
    }
    // Validate every luma and chroma byte read lies in `data` and non-overlapping.
    let bounds = left
        .checked_add(width)
        .and_then(|w_end| w_end.checked_mul(2))
        .and_then(|luma_row_bytes| {
            if luma_row_bytes > layout.y_stride {
                return None;
            }
            let last_sy = top.checked_add(height)?.checked_sub(1)?;
            let luma_end = last_sy
                .checked_mul(layout.y_stride)?
                .checked_add(luma_row_bytes)?;
            let last_col = left.checked_add(width)?.checked_sub(1)?;
            let uv_need = (last_col / 2).checked_mul(4)?.checked_add(4)?;
            let uv_last_row = (last_sy / 2).checked_mul(layout.uv_stride)?;
            let uv_end = layout
                .uv_offset
                .checked_add(uv_last_row)?
                .checked_add(uv_need)?;
            if luma_end <= layout.uv_offset
                && uv_need <= layout.uv_stride
                && uv_end <= data.len()
                && luma_end <= data.len()
            {
                Some(())
            } else {
                None
            }
        });
    if bounds.is_none() {
        return image;
    }

    let kernel = Kernel::new(color, 10);
    let out = image.as_raw_mut();
    for y in 0..height {
        let sy = top + y;
        let y_start = sy * layout.y_stride;
        let y_row = &data[y_start..];
        let uv_start = layout.uv_offset + (sy / 2) * layout.uv_stride;
        let uv_row = &data[uv_start..];
        let row_out = &mut out[y * width * 4..(y + 1) * width * 4];
        for x in 0..width {
            let sx = left + x;
            let yv = u16_le(y_row, sx * 2);
            let pair = (sx / 2) * 4;
            let uv = u16_le(uv_row, pair);
            let vv = u16_le(uv_row, pair + 2);
            write_pixel(row_out, x, kernel.pixel10(yv, uv, vv));
        }
    }
    image
}
#[cfg(test)]
mod tests {
    use super::*;

    fn space(matrix: u8, range: u8, transfer: u8) -> ColorInfo {
        ColorInfo::from(VideoColorSpace {
            primaries: 1,
            transfer,
            matrix,
            range,
            hdr_metadata: None,
        })
    }

    fn p010_frame(width: usize, height: usize, y: u16, u: u16, v: u16) -> (Vec<u8>, P010Layout) {
        let stride = width * 2;
        let layout = p010_layout(
            stride * height + stride * (height / 2),
            width,
            height,
            width,
            height,
        )
        .expect("valid tight P010 layout");
        let mut buf = vec![0u8; layout.uv_offset + layout.uv_stride * (height / 2)];
        for row in 0..height {
            for x in 0..width {
                let at = row * layout.y_stride + x * 2;
                buf[at..at + 2].copy_from_slice(&y.to_le_bytes());
            }
        }
        for row in 0..height / 2 {
            for x in 0..width / 2 {
                let at = layout.uv_offset + row * layout.uv_stride + x * 4;
                buf[at..at + 2].copy_from_slice(&u.to_le_bytes());
                buf[at + 2..at + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        (buf, layout)
    }

    #[test]
    fn p010_pixel_stride_and_slice_height() {
        let len = 3840 * 1088 + 3840 * 544;
        let layout = p010_layout(len, 1920, 1080, 1920, 1088).expect("pixel stride fits");
        assert_eq!(layout.y_stride, 3840);
        assert_eq!(layout.uv_stride, 3840);
        assert_eq!(layout.slice_height, 1088);
        assert_eq!(layout.uv_offset, 3840 * 1088);
    }

    #[test]
    fn p010_falls_back_to_tight_height_or_byte_stride() {
        // Buffer has no slice-height padding, only tight height.
        let tight = 3840 * 1080 + 3840 * 540;
        let layout = p010_layout(tight, 1920, 1080, 1920, 1088).expect("tight fallback");
        assert_eq!(layout.slice_height, 1080);
        assert_eq!(layout.uv_offset, 3840 * 1080);

        // Stride already in bytes: 3840 bytes/row; stride*2 would not fit.
        let layout = p010_layout(tight, 1920, 1080, 3840, 1080).expect("byte stride");
        assert_eq!(layout.y_stride, 3840);
        assert_eq!(layout.uv_offset, 3840 * 1080);
    }

    #[test]
    fn p010_rejects_undersized_or_invalid_inputs() {
        assert_eq!(p010_layout(1000, 1920, 1080, 1920, 1080), None);
        // Luma-only buffer must not be accepted (UV rows would read OOB).
        assert_eq!(p010_layout(3840 * 1080, 1920, 1080, 1920, 1080), None);
        assert_eq!(p010_layout(0, 0, 1080, 1920, 1080), None);
        // usize::MAX stride overflows checked arithmetic cleanly rather than wrapping.
        assert_eq!(
            p010_layout(65_000_000, 1920, 1080, usize::MAX - 1, 1080),
            None
        );
    }

    #[test]
    fn p010_bt709_limited_and_full_sdr_levels() {
        let limited = space(1, 1, 13);
        let (buf, layout) = p010_frame(2, 2, 64 << 6, 512 << 6, 512 << 6);
        let img = p010_to_rgba(&buf, 2, 2, layout, limited);
        for px in img.pixels {
            assert_eq!((px.r(), px.g(), px.b()), (0, 0, 0), "black 64 -> {px:?}");
        }
        let (buf, layout) = p010_frame(2, 2, 940 << 6, 512 << 6, 512 << 6);
        let img = p010_to_rgba(&buf, 2, 2, layout, limited);
        for px in img.pixels {
            assert_eq!(
                (px.r(), px.g(), px.b()),
                (255, 255, 255),
                "white 940 -> {px:?}"
            );
        }
        // Mid grey code 502 -> (502 - 64) / 876 = 0.5 -> ~128.
        let (buf, layout) = p010_frame(2, 2, 502 << 6, 512 << 6, 512 << 6);
        let img = p010_to_rgba(&buf, 2, 2, layout, limited);
        for px in img.pixels {
            assert!((i32::from(px.r()) - 128).abs() <= 1, "mid -> {px:?}");
        }

        let full = space(1, 2, 13);
        let (buf, layout) = p010_frame(2, 2, 0, 512 << 6, 512 << 6);
        let img = p010_to_rgba(&buf, 2, 2, layout, full);
        assert_eq!(
            (img.pixels[0].r(), img.pixels[0].g(), img.pixels[0].b()),
            (0, 0, 0)
        );
        let (buf, layout) = p010_frame(2, 2, 1023 << 6, 512 << 6, 512 << 6);
        let img = p010_to_rgba(&buf, 2, 2, layout, full);
        assert_eq!(
            (img.pixels[0].r(), img.pixels[0].g(), img.pixels[0].b()),
            (255, 255, 255)
        );
    }

    #[test]
    fn p010_matches_transform_reference_for_primaries() {
        let color = space(1, 1, 13);
        // Saturated-ish blue-ish sample.
        let (y, u, v) = (300u16, 620u16, 400u16);
        let (buf, layout) = p010_frame(2, 2, y << 6, u << 6, v << 6);
        let img = p010_to_rgba(&buf, 2, 2, layout, color);
        let rows = color.render.transform(10);
        let sample = [
            (y << 6) as f32 / 65535.0,
            (u << 6) as f32 / 65535.0,
            (v << 6) as f32 / 65535.0,
            1.0,
        ];
        for c in 0..3 {
            let want = (rows[c].iter().zip(sample).map(|(a, b)| a * b).sum::<f32>() * 255.0)
                .round()
                .clamp(0.0, 255.0) as u8;
            let got = match c {
                0 => img.pixels[0].r(),
                1 => img.pixels[0].g(),
                _ => img.pixels[0].b(),
            };
            assert!(
                (i32::from(got) - i32::from(want)).abs() <= 1,
                "c={c} got={got} want={want}"
            );
        }
    }

    #[test]
    fn pq_tone_map_is_monotonic_bright_and_finite() {
        assert_eq!(pq_eotf_nits(0.0), 0.0);
        assert!((pq_eotf_nits(1.0) - 10_000.0).abs() < 5.0);
        let pq = space(9, 1, 16);
        let mut last_peak = 0u8;
        for code in (64..=940).step_by(8) {
            let (buf, layout) = p010_frame(2, 2, code << 6, 512 << 6, 512 << 6);
            let img = p010_to_rgba(&buf, 2, 2, layout, pq);
            let p = img.pixels[0];
            assert!(
                p.r() >= last_peak,
                "non-monotonic at code {code}: {} < {last_peak}",
                p.r()
            );
            last_peak = p.r();
        }
        let (buf, layout) = p010_frame(2, 2, 64 << 6, 512 << 6, 512 << 6);
        let black = p010_to_rgba(&buf, 2, 2, layout, pq).pixels[0];
        assert!(
            black.r() <= 2 && black.g() <= 2 && black.b() <= 2,
            "PQ black {black:?}"
        );
        let (buf, layout) = p010_frame(2, 2, 940 << 6, 512 << 6, 512 << 6);
        let white = p010_to_rgba(&buf, 2, 2, layout, pq).pixels[0];
        assert!(white.r() >= 230, "PQ peak should be bright: {white:?}");
    }

    #[test]
    fn hlg_maps_to_sdr_monotonically() {
        let hlg = space(9, 1, 18);
        let mut last = 0u8;
        for code in (64..=940).step_by(16) {
            let (buf, layout) = p010_frame(2, 2, code << 6, 512 << 6, 512 << 6);
            let px = p010_to_rgba(&buf, 2, 2, layout, hlg).pixels[0];
            assert!(px.r() >= last);
            last = px.r();
        }
        let (buf, layout) = p010_frame(2, 2, 64 << 6, 512 << 6, 512 << 6);
        let black = p010_to_rgba(&buf, 2, 2, layout, hlg).pixels[0];
        assert!(black.r() <= 4 && black.g() <= 4 && black.b() <= 4);
    }

    #[test]
    fn i444_identity_maps_g_b_r_planes_to_r_g_b() {
        // Lossless identity matrix (matrix=0) stores G in plane 0, B in plane 1, R in plane 2.
        let identity = space(0, 2, 13);
        assert_eq!(identity.render.matrix, ColorMatrix::Identity);
        let (w, h) = (2usize, 2usize);
        let mut planar = Vec::new();
        planar.extend_from_slice(&[30, 40, 50, 60]); // plane 0 = G
        planar.extend_from_slice(&[117, 118, 119, 120]); // plane 1 = B
        planar.extend_from_slice(&[200, 201, 202, 203]); // plane 2 = R
        let img = i444_to_rgba(&planar, w, h, w, h, identity);
        assert_eq!(
            (img.pixels[0].r(), img.pixels[0].g(), img.pixels[0].b()),
            (200, 30, 117)
        );
        assert_eq!(
            (img.pixels[3].r(), img.pixels[3].g(), img.pixels[3].b()),
            (203, 60, 120)
        );
    }

    #[test]
    fn nv12_and_i420_agree_and_use_matrix_metadata() {
        for color in [space(1, 1, 13), space(1, 2, 13), space(6, 1, 13)] {
            // 4x4 with varied Y and chroma blocks.
            let mut i420 = Vec::new();
            let ys: Vec<u8> = (0..16).map(|i| (20 + i * 12) as u8).collect();
            i420.extend_from_slice(&ys);
            i420.extend_from_slice(&[90, 160, 40, 200]); // 2x2 U
            i420.extend_from_slice(&[220, 60, 180, 30]); // 2x2 V
            let mut nv12 = Vec::new();
            nv12.extend_from_slice(&ys);
            for (u, v) in [(90, 220), (160, 60), (40, 180), (200, 30)] {
                nv12.push(u);
                nv12.push(v);
            }
            let a = i420_to_rgba(&i420, 4, 4, 4, 4, color);
            let b = nv12_to_rgba(&nv12, 4, 4, 4, 4, color);
            assert_eq!(a.as_raw(), b.as_raw());
        }

        // BT.2020 vs BT.601 give visibly different RGB for non-neutral chroma.
        let mut nv12 = vec![128u8; 4 * 4];
        nv12.extend_from_slice(&[30, 128, 30, 128]);
        nv12.extend_from_slice(&[30, 128, 30, 128]);
        let bt601 = nv12_to_rgba(&nv12, 4, 4, 4, 4, space(5, 1, 13));
        let bt2020 = nv12_to_rgba(&nv12, 4, 4, 4, 4, space(9, 1, 13));
        let d0 = bt601.pixels[0];
        let d1 = bt2020.pixels[0];
        let diff = i32::from(d0.r())
            .abs_diff(i32::from(d1.r()))
            .max(i32::from(d0.g()).abs_diff(i32::from(d1.g())))
            .max(i32::from(d0.b()).abs_diff(i32::from(d1.b())));
        assert!(
            diff > 15,
            "BT.601 vs BT.2020 should differ: {d0:?} vs {d1:?}"
        );
    }

    #[test]
    fn short_buffers_return_opaque_black_without_panicking() {
        let img = p010_to_rgba(
            &[0u8; 10],
            16,
            16,
            P010Layout {
                y_stride: 32,
                uv_stride: 32,
                slice_height: 16,
                uv_offset: 512,
            },
            space(1, 1, 13),
        );
        assert_eq!(img.pixels.len(), 256);
        assert!(
            img.pixels
                .iter()
                .all(|p| (p.r(), p.g(), p.b(), p.a()) == (0, 0, 0, 255))
        );
        // A valid-size-looking P010 header slice with truncated UV plane is all black too.
        let img2 = p010_to_rgba(
            &[128u8; 64],
            8,
            8,
            P010Layout {
                y_stride: 16,
                uv_stride: 16,
                slice_height: 8,
                uv_offset: 128,
            },
            space(1, 1, 13),
        );
        assert!(
            img2.pixels
                .iter()
                .all(|p| (p.r(), p.g(), p.b(), p.a()) == (0, 0, 0, 255))
        );
        let nv = nv12_to_rgba(&[1, 2], 8, 8, 8, 8, ColorInfo::default());
        assert!(
            nv.pixels
                .iter()
                .all(|p| (p.r(), p.g(), p.b(), p.a()) == (0, 0, 0, 255))
        );
        let i4 = i444_to_rgba(&[9, 8, 7], 8, 8, 8, 8, ColorInfo::default());
        assert!(
            i4.pixels
                .iter()
                .all(|p| (p.r(), p.g(), p.b(), p.a()) == (0, 0, 0, 255))
        );
    }

    #[test]
    fn media_format_color_keys_map_to_h273() {
        let pq = ColorInfo::from_media_format(Some(6), Some(6), Some(2));
        assert!(pq.is_pq());
        assert_eq!(pq.render.matrix, ColorMatrix::Bt2020);
        assert!(!pq.render.full_range);
        let hlg = ColorInfo::from_media_format(Some(1), Some(7), Some(1));
        assert!(hlg.is_hlg());
        assert_eq!(hlg.render.matrix, ColorMatrix::Bt709);
        assert!(hlg.render.full_range);
    }
}
