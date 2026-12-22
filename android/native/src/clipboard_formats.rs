//! Pure clipboard image codecs and format/path helpers shared by Android's backend.
//! Image DIB/BMP handling adapted from Farwing's Linux clipboard format adapter.

use anyhow::{Context, Result, anyhow, ensure};
use farwing_client_core::features::clipboard::{exchange::safe_name, wire::Format};
use image::{
    DynamicImage, ImageDecoder, ImageEncoder, Limits,
    codecs::{
        bmp::{BmpDecoder, BmpEncoder},
        png::{PngDecoder, PngEncoder},
    },
};
use std::io::Cursor;
use std::path::{Path, PathBuf};

pub const CF_DIB: u32 = 8;
pub const CF_UNICODETEXT: u32 = 13;
pub const CF_DIBV5: u32 = 17;

pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;

const PNG_NAME: &str = "PNG";
const MAX_IMAGE_DIMENSION: u32 = 16_384;
/// Decoded tight RGBA8 ceiling (64 MiB) to reject decompression bombs.
const MAX_RGBA_BYTES: u64 = 64 * 1024 * 1024;
/// Compressed / DIB input ceiling on the wire.
const MAX_ENCODED_BYTES: usize = 128 * 1024 * 1024;
const FILETIME_UNIX_EPOCH_MS: i64 = 11_644_473_600_000;

pub fn text_format() -> Format {
    Format {
        id: CF_UNICODETEXT,
        name: String::new(),
    }
}

/// Outgoing image formats: registered PNG (keeps alpha) and CF_DIB.
pub fn image_formats() -> Vec<Format> {
    vec![
        Format {
            id: 0,
            name: PNG_NAME.to_owned(),
        },
        Format {
            id: CF_DIB,
            name: String::new(),
        },
    ]
}

pub fn is_text_format(f: &Format) -> bool {
    f.id == CF_UNICODETEXT && f.name.is_empty()
}

pub fn is_image_format(f: &Format) -> bool {
    if f.name.is_empty() {
        f.id == CF_DIB || f.id == CF_DIBV5
    } else {
        f.name.eq_ignore_ascii_case(PNG_NAME)
    }
}

/// Pick the best image representation from an offer: PNG name, then
/// CF_DIBV5 (17, empty name), then CF_DIB (8, empty name).
pub fn preferred_image_format(formats: &[Format]) -> Option<Format> {
    formats
        .iter()
        .filter(|f| is_image_format(f))
        .min_by_key(|f| {
            if f.name.eq_ignore_ascii_case(PNG_NAME) {
                0
            } else if f.id == CF_DIBV5 {
                1
            } else {
                2
            }
        })
        .cloned()
}

pub fn file_list_formats() -> Vec<Format> {
    vec![Format {
        id: 0,
        name: "FileGroupDescriptorW".to_owned(),
    }]
}

pub fn is_file_list_format(f: &Format) -> bool {
    f.name == "FileGroupDescriptorW"
        || f.name == "FileContents"
        || f.name == "public.file-url"
        || (f.id == 15 && f.name.is_empty())
}

fn check_rgba_input(rgba: &[u8], width: u32, height: u32) -> Result<()> {
    ensure!(width > 0 && height > 0, "image dimensions must be non-zero");
    ensure!(
        width <= MAX_IMAGE_DIMENSION && height <= MAX_IMAGE_DIMENSION,
        "image dimensions exceed limit"
    );
    let expected = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| anyhow!("image size overflow"))?;
    ensure!(expected <= MAX_RGBA_BYTES, "decoded image too large");
    ensure!(rgba.len() as u64 == expected, "RGBA buffer length mismatch");
    Ok(())
}

/// Encode tight RGBA8 (`len == width * height * 4`) to PNG bytes.
pub fn encode_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    check_rgba_input(rgba, width, height)?;
    let mut out = Vec::new();
    PngEncoder::new(&mut out).write_image(rgba, width, height, image::ExtendedColorType::Rgba8)?;
    Ok(out)
}

/// Encode tight RGBA8 to a packed DIB (no 14-byte BITMAPFILEHEADER).
/// Legacy CF_DIB is 24-bit BGR without alpha; PNG carries alpha.
pub fn encode_dib(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    check_rgba_input(rgba, width, height)?;
    let image =
        image::RgbaImage::from_raw(width, height, rgba.to_vec()).context("invalid RGBA buffer")?;
    let rgb = DynamicImage::ImageRgba8(image).into_rgb8();
    let mut bmp = Vec::new();
    BmpEncoder::new(&mut bmp).encode(
        rgb.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgb8,
    )?;
    ensure!(bmp.len() >= 14 && &bmp[..2] == b"BM", "invalid BMP output");
    bmp.drain(..14);
    Ok(bmp)
}

fn check_decoder_size(decoder: &impl ImageDecoder) -> Result<()> {
    let (width, height) = decoder.dimensions();
    ensure!(
        (1..=MAX_IMAGE_DIMENSION).contains(&width) && (1..=MAX_IMAGE_DIMENSION).contains(&height),
        "image dimensions exceed limit"
    );
    ensure!(
        u64::from(width) * u64::from(height) * 4 <= MAX_RGBA_BYTES,
        "decoded image exceeds byte budget"
    );
    ensure!(
        decoder.total_bytes() <= MAX_ENCODED_BYTES as u64,
        "decoded stream exceeds byte budget"
    );
    Ok(())
}

fn png_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_RGBA_BYTES);
    limits
}

fn decode_png_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let decoder = PngDecoder::with_limits(Cursor::new(bytes), png_limits())?;
    check_decoder_size(&decoder)?;
    let rgba = DynamicImage::from_decoder(decoder)?.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// Byte offset of pixel data from the start of a headerless DIB.
fn dib_pixel_offset(dib: &[u8]) -> Result<u64> {
    ensure!(dib.len() >= 12, "DIB header too short");
    let header_size = u32::from_le_bytes(dib[0..4].try_into().unwrap());
    if header_size == 12 {
        ensure!(dib.len() >= 12, "BITMAPCOREHEADER truncated");
        let bit_count = u16::from_le_bytes(dib[10..12].try_into().unwrap()) as u64;
        let palette = if bit_count <= 8 { 1u64 << bit_count } else { 0 };
        return Ok(12 + palette * 3);
    }
    ensure!(
        header_size >= 40,
        "unsupported DIB header size {header_size}"
    );
    ensure!(dib.len() >= 40, "DIB BITMAPINFOHEADER truncated");
    ensure!(
        (header_size as usize) <= dib.len(),
        "DIB header extends past buffer"
    );
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().unwrap()) as u64;
    let compression = u32::from_le_bytes(dib[16..20].try_into().unwrap());
    let colors_used = u32::from_le_bytes(dib[32..36].try_into().unwrap()) as u64;
    let palette = if bit_count <= 8 {
        if colors_used != 0 {
            colors_used
        } else {
            1u64 << bit_count
        }
    } else {
        colors_used
    };
    let masks = if header_size == 40 && compression == 3 {
        12
    } else if header_size == 40 && compression == 6 {
        16
    } else {
        0
    };
    Ok(u64::from(header_size) + masks + palette * 4)
}

fn dib_bytes_to_bmp(dib: &[u8]) -> Result<Vec<u8>> {
    let offset = dib_pixel_offset(dib)?;
    ensure!(offset <= dib.len() as u64, "DIB pixel offset past buffer");
    let file_len = 14u64 + dib.len() as u64;
    ensure!(file_len <= u64::from(u32::MAX), "DIB too large");
    let bf_off = u32::try_from(14 + offset)?;
    let mut bmp = Vec::with_capacity(14 + dib.len());
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(file_len as u32).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&bf_off.to_le_bytes());
    bmp.extend_from_slice(dib);
    Ok(bmp)
}

fn decode_dib_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let bmp = if bytes.starts_with(b"BM") {
        bytes.to_vec()
    } else {
        dib_bytes_to_bmp(bytes)?
    };
    let decoder = BmpDecoder::new(Cursor::new(bmp))?;
    check_decoder_size(&decoder)?;
    let rgba = DynamicImage::from_decoder(decoder)?.to_rgba8();
    Ok((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// Decode PNG, CF_DIB/CF_DIBV5, or BMP bytes to `(width, height, tight RGBA8)`.
pub fn decode_image(bytes: &[u8], format: &Format) -> Result<(u32, u32, Vec<u8>)> {
    ensure!(
        bytes.len() <= MAX_ENCODED_BYTES,
        "clipboard image data too large"
    );
    let is_png_bytes = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
    if is_png_bytes || (!bytes.starts_with(b"BM") && format.name.eq_ignore_ascii_case(PNG_NAME)) {
        decode_png_rgba(bytes)
    } else {
        decode_dib_rgba(bytes)
    }
}

pub fn filetime_from_unix_ms(ms: i64) -> u64 {
    (ms.saturating_add(FILETIME_UNIX_EPOCH_MS).max(0) as u64).saturating_mul(10_000)
}

pub fn unix_ms_from_filetime(ft: u64) -> i64 {
    (ft / 10_000).min(i64::MAX as u64) as i64 - FILETIME_UNIX_EPOCH_MS
}

/// Resolve a wire `FileItem.path` inside `dest`, rejecting unsafe segments.
pub fn local_path_for_item(dest: &Path, rel_wire: &str) -> Result<PathBuf> {
    ensure!(safe_name(rel_wire), "unsafe clipboard file path");
    let mut out = dest.to_path_buf();
    for part in rel_wire.split(['\\', '/']) {
        out.push(part);
    }
    ensure!(out.starts_with(dest), "resolved path escapes destination");
    Ok(out)
}

/// If `path` exists, insert ` (1)`, ` (2)`... before the extension.
pub fn deduplicate_path(path: &Path) -> PathBuf {
    if !path.exists() {
        return path.to_path_buf();
    }
    let parent = path.parent().unwrap_or_else(|| Path::new(""));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..=10_000u32 {
        let candidate = parent.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_rgba(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[
                    ((x * 37 + y * 11) % 256) as u8,
                    ((x * 13 + y * 29) % 256) as u8,
                    ((x * 7 + y * 53) % 256) as u8,
                    ((x * 3 + y * 17 + 128) % 256) as u8,
                ]);
            }
        }
        v
    }

    #[test]
    fn dib_roundtrip_exact_rgb_pixels() {
        let fmt = Format {
            id: CF_DIB,
            name: String::new(),
        };
        for (w, h) in [(1u32, 1u32), (3, 2), (5, 7), (64, 33), (13, 10)] {
            let rgba = sample_rgba(w, h);
            let dib = encode_dib(&rgba, w, h).unwrap();
            assert!(!dib.starts_with(b"BM"));
            let (dw, dh, decoded) = decode_image(&dib, &fmt).unwrap();
            assert_eq!((dw, dh), (w, h));
            for (orig, got) in rgba.chunks_exact(4).zip(decoded.chunks_exact(4)) {
                assert_eq!(&orig[..3], &got[..3]);
                assert_eq!(got[3], 255);
            }
        }
    }

    #[test]
    fn png_roundtrip_preserves_rgba() {
        for (w, h) in [(1u32, 1u32), (5, 7), (13, 10)] {
            let rgba = sample_rgba(w, h);
            let png = encode_png(&rgba, w, h).unwrap();
            let fmt = Format {
                id: 0,
                name: "PNG".into(),
            };
            let (pw, ph, decoded) = decode_image(&png, &fmt).unwrap();
            assert_eq!((pw, ph), (w, h));
            assert_eq!(decoded, rgba);
        }
    }

    #[test]
    fn dibv5_bitfields_offset_and_bmp_header_supported() {
        // 2x1 32-bit BI_BITFIELDS inside a 108-byte V4 header (BGRA masks).
        let mut dib = vec![0u8; 108];
        dib[0..4].copy_from_slice(&108u32.to_le_bytes());
        dib[4..8].copy_from_slice(&2i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3u32.to_le_bytes());
        dib[40..44].copy_from_slice(&0x00ff0000u32.to_le_bytes());
        dib[44..48].copy_from_slice(&0x0000ff00u32.to_le_bytes());
        dib[48..52].copy_from_slice(&0x000000ffu32.to_le_bytes());
        dib[52..56].copy_from_slice(&0xff000000u32.to_le_bytes());
        dib.extend_from_slice(&[1, 2, 3, 255, 10, 20, 30, 128]);
        let fmt = Format {
            id: CF_DIBV5,
            name: String::new(),
        };
        let (w, h, rgba) = decode_image(&dib, &fmt).unwrap();
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba, vec![3, 2, 1, 255, 30, 20, 10, 128]);
    }

    #[test]
    fn format_helpers_match_wire_conventions() {
        assert!(is_text_format(&text_format()));
        assert!(!is_text_format(&Format {
            id: 1,
            name: String::new()
        }));
        let fmts = image_formats();
        assert!(is_image_format(&fmts[0]) && is_image_format(&fmts[1]));
        let incoming = vec![
            Format {
                id: 8,
                name: String::new(),
            },
            Format {
                id: 17,
                name: String::new(),
            },
            Format {
                id: 0,
                name: "png".into(),
            },
        ];
        assert_eq!(
            preferred_image_format(&incoming)
                .unwrap()
                .name
                .to_lowercase(),
            "png"
        );
        let dib_only = vec![
            Format {
                id: 8,
                name: String::new(),
            },
            Format {
                id: 17,
                name: String::new(),
            },
        ];
        assert_eq!(preferred_image_format(&dib_only).unwrap().id, 17);
        assert_eq!(
            preferred_image_format(&[Format {
                id: 13,
                name: String::new()
            }]),
            None
        );
        assert!(is_file_list_format(&file_list_formats()[0]));
        assert!(is_file_list_format(&Format {
            id: 15,
            name: String::new()
        }));
        assert!(is_file_list_format(&Format {
            id: 99,
            name: "FileContents".into()
        }));
        assert!(!is_file_list_format(&Format {
            id: 15,
            name: "Other".into()
        }));
    }

    #[test]
    fn filetime_and_safe_paths() {
        for ms in [
            0i64,
            1_700_000_000_000,
            -11_644_473_600_000,
            1_800_000_000_123,
        ] {
            assert_eq!(unix_ms_from_filetime(filetime_from_unix_ms(ms)), ms);
        }
        assert_eq!(filetime_from_unix_ms(-20_000_000_000_000), 0);

        let dest = Path::new("C:/temp/clip-dest");
        let p = local_path_for_item(dest, "dir\\sub\\a.txt").unwrap();
        assert_eq!(p, dest.join("dir").join("sub").join("a.txt"));
        for bad in [
            "..\\evil", "C:\\x", "/abs", "CON\\x", "dir/./x", "a.", "a/b:", "",
        ] {
            assert!(
                local_path_for_item(dest, bad).is_err(),
                "should reject {bad}"
            );
        }
    }

    #[test]
    fn deduplicate_names_avoid_existing_files() {
        let base = std::env::temp_dir().join(format!("yonder-dedup-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let p = base.join("a.txt");
        assert_eq!(deduplicate_path(&p), p);
        std::fs::write(&p, b"x").unwrap();
        assert_eq!(deduplicate_path(&p), base.join("a (1).txt"));
        std::fs::write(base.join("a (1).txt"), b"x").unwrap();
        assert_eq!(deduplicate_path(&p), base.join("a (2).txt"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
