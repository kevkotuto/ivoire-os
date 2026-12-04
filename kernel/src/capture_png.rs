//! RGB8 PNG from physical XRGB8888 pixels. Only one band of filtered scanlines is held in memory.
use crate::{sysabi, tmpfs};
use alloc::vec::Vec;

#[allow(dead_code)]
#[path = "../../user/src/formats/deflate_fixed.rs"]
mod fixed;

fn append(png: &mut Vec<u8>, data: &[u8]) -> Result<(), u64> {
    if data.len() > tmpfs::MAX_FILE - png.len() {
        return Err(sysabi::ENOSPC);
    }
    png.try_reserve(data.len()).map_err(|_| sysabi::ENOMEM)?;
    png.extend_from_slice(data);
    Ok(())
}

fn band_buffer(size: usize) -> Result<Vec<u8>, u64> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).map_err(|_| sysabi::ENOMEM)?;
    bytes.resize(size, 0);
    Ok(bytes)
}

fn finish_chunk(png: &mut Vec<u8>, start: usize) -> Result<(), u64> {
    let length = (png.len() - start - 8) as u32;
    png[start..start + 4].copy_from_slice(&length.to_be_bytes());
    let crc = tmpfs::image::crc32(&png[start + 4..]);
    append(png, &crc.to_be_bytes())
}

fn scanline(out: &mut [u8], row: &[u32], above: Option<&[u32]>) {
    // Sample both directions before picking a reversible filter. Smooth wallpapers
    // and long runs in a menu benefit from different predictors.
    let use_up = above.is_some_and(|prior| {
        let mut up = 0;
        let mut left = 0;
        for x in (1..row.len()).step_by(8) {
            up += usize::from(row[x] == prior[x]);
            left += usize::from(row[x] == row[x - 1]);
        }
        up >= left
    });
    out[0] = if use_up { 2 } else { 1 };
    let mut previous = 0;
    for (x, &pixel) in row.iter().enumerate() {
        let base = if use_up { above.unwrap()[x] } else { previous };
        for (i, shift) in [16, 8, 0].iter().enumerate() {
            out[x * 3 + i + 1] = ((pixel >> shift) as u8).wrapping_sub((base >> shift) as u8);
        }
        previous = pixel;
    }
}

pub(super) fn encode(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    stride: usize,
    pixels: &[u32],
) -> Result<Vec<u8>, u64> {
    if width == 0
        || height == 0
        || width > 2400
        || height > 1440
        || x.checked_add(width).is_none_or(|right| right > stride)
    {
        return Err(sysabi::EINVAL);
    }
    let bottom = y
        .checked_add(height - 1)
        .and_then(|n| n.checked_mul(stride))
        .and_then(|start| start.checked_add(x + width))
        .ok_or(sysabi::EINVAL)?;
    if bottom > pixels.len() {
        return Err(sysabi::EINVAL);
    }

    let mut png = Vec::new();
    append(&mut png, b"\x89PNG\r\n\x1a\n")?;
    append(&mut png, b"\0\0\0\0IHDR")?;
    append(&mut png, &(width as u32).to_be_bytes())?;
    append(&mut png, &(height as u32).to_be_bytes())?;
    append(&mut png, &[8, 2, 0, 0, 0])?;
    finish_chunk(&mut png, 8)?;
    let idat = png.len();
    append(&mut png, b"\0\0\0\0IDAT\x78\x01")?;

    let row_bytes = width * 3 + 1;
    let rows = height.min(8);
    let mut raw = band_buffer(row_bytes * rows)?;
    let mut packed = band_buffer(raw.len() * 9 / 8 + 16)?;
    let (mut a, mut b) = (1u32, 0u32);
    for first in (0..height).step_by(rows) {
        let count = rows.min(height - first);
        let band = &mut raw[..count * row_bytes];
        for (i, line) in band.chunks_exact_mut(row_bytes).enumerate() {
            let row = first + i;
            let start = (y + row) * stride + x;
            let above = (row != 0).then(|| &pixels[start - stride..start - stride + width]);
            scanline(line, &pixels[start..start + width], above);
        }
        for group in band.chunks(5552) {
            for &v in group {
                a += u32::from(v);
                b += a;
            }
            a %= 65521;
            b %= 65521;
        }
        let n = fixed::compress_block(band, &mut packed, first + count == height)
            .ok_or(sysabi::ENOSPC)?;
        append(&mut png, &packed[..n])?;
    }
    append(&mut png, &(b << 16 | a).to_be_bytes())?;
    finish_chunk(&mut png, idat)?;
    let iend = png.len();
    append(&mut png, b"\0\0\0\0IEND")?;
    finish_chunk(&mut png, iend)?;
    Ok(png)
}
