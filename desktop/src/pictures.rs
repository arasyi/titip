//! Reads and writes pictures on Windows and Linux. The Mac has tools for this.
use anyhow::{Context, Result, bail};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder};
use std::{io::Cursor, path::Path};

/// Makes a BMP file of a picture as it is on the clipboard, which only lacks the first header.
#[cfg(windows)]
pub fn bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let four = |i: usize| Some(u32::from_le_bytes(dib.get(i..i + 4)?.try_into().ok()?));
    let (header, bits, compression, used) = (four(0)?, u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?), four(16)?, four(32)?);
    let masks = if header == 40 && compression == 3 { 12 } else if header == 40 && compression == 6 { 16 } else { 0 };
    let colors = if used > 0 { used.min(256) } else if bits <= 8 { 1 << bits } else { 0 };
    let mut out = b"BM".to_vec();
    out.extend((14 + dib.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend((14 + header.min(200) + masks + colors * 4).to_le_bytes());
    out.extend(dib);
    Some(out)
}

/// The form of a picture that most Windows programs can paste, with transparency.
#[cfg(windows)]
pub fn dib(png: &[u8]) -> Option<Vec<u8>> {
    let p = image::load_from_memory(png).ok()?.into_rgba8();
    let (w, h) = p.dimensions();
    let size = w.checked_mul(h)?.checked_mul(4)?;
    let mut out = Vec::with_capacity(124 + size as usize);
    out.extend(124u32.to_le_bytes());
    out.extend((w as i32).to_le_bytes());
    out.extend((h as i32).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    for n in [3, size, 0, 0, 0, 0, 0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000, 0x7352_4742] { // "sRGB"
        out.extend((n as u32).to_le_bytes());
    }
    out.resize(108, 0);
    for n in [4u32, 0, 0, 0] { out.extend(n.to_le_bytes()) } // meant for pictures
    for row in p.rows().rev() {
        for c in row { out.extend([c[2], c[1], c[0], c[3]]) }
    }
    Some(out)
}

pub fn to_png(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Cursor::new(vec![]);
    image::load_from_memory(data).context("the picture cannot be converted")?.write_to(&mut out, ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// A small JPEG of a picture file, turned the way it was taken.
pub fn preview(f: &Path, size: u32, max: usize) -> Result<Vec<u8>> {
    let mut from = ImageReader::open(f)?.with_guessed_format()?.into_decoder().ok().context("not a picture")?;
    let turn = from.orientation()?;
    let mut p = DynamicImage::from_decoder(from)?;
    if p.width().max(p.height()) > size { p = p.thumbnail(size, size) }
    p.apply_orientation(turn);
    let p = p.into_rgb8();
    for quality in [75, 50, 25] {
        let mut out = vec![];
        JpegEncoder::new_with_quality(&mut out, quality).encode_image(&p)?;
        if out.len() <= max { return Ok(out) }
    }
    bail!("too large")
}
