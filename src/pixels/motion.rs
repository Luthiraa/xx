use super::{Frame, Patch, Rect};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use turbojpeg::{Compressor, Decompressor, Image, PixelFormat, Subsamp};

// Sample interior pixels. A changed bounding box alone cannot distinguish
// a photographic pan from two blinking cursors at opposite corners.
pub(super) fn photographic_change(
    frame: &Frame,
    old: Option<&Frame>,
    r: Rect,
    moving_before: bool,
) -> bool {
    let mut moving = 0;
    let mut textured = 0;
    for row in 0..12 {
        let y = r.y + (2 * row + 1) * r.h / 24;
        for col in 0..16 {
            let x = r.x + ((2 * col + 1) * r.w / 32).min(r.w.saturating_sub(2));
            let i = (y * frame.w + x) * 3;
            let p = &frame.rgb[i..i + 3];
            moving += usize::from(old.is_none_or(|old| p != &old.rgb[i..i + 3]));
            if x + 1 < frame.w {
                let contrast: u16 = (0..3)
                    .map(|c| u16::from(p[c].abs_diff(frame.rgb[i + 3 + c])))
                    .sum();
                textured += usize::from((2..=160).contains(&contrast));
            }
        }
    }
    let (min_motion, min_texture) = if moving_before { (4, 16) } else { (48, 40) };
    moving >= min_motion && textured >= min_texture
}

// Each strip starts a fresh JPEG restart interval. Keeping its length on the
// wire lets both CPUs work in parallel and still gives terminals a standard JPEG.
const ROWS: usize = 128;
const EOI: [u8; 2] = [0xff, 0xd9];

struct Header {
    height_at: usize,
    sos: usize,
    scan: usize,
}

fn header(jpeg: &[u8]) -> Result<Header> {
    ensure!(jpeg.starts_with(&[0xff, 0xd8]), "invalid JPEG signature");
    let mut pos = 2;
    let mut height_at = None;
    while pos + 4 <= jpeg.len() && pos < 4096 {
        let marker = jpeg[pos + 1];
        ensure!(
            jpeg[pos] == 0xff && matches!(marker, 0xe0 | 0xdb | 0xc0 | 0xc4 | 0xda | 0xdd),
            "invalid JPEG header"
        );
        let len = usize::from(u16::from_be_bytes([jpeg[pos + 2], jpeg[pos + 3]]));
        let end = pos + 2 + len;
        ensure!(len >= 2 && end <= jpeg.len(), "invalid JPEG segment");
        if marker == 0xc0 {
            ensure!(len == 17 && height_at.is_none(), "invalid JPEG frame");
            height_at = Some(pos + 5);
        }
        if marker == 0xda {
            return Ok(Header {
                height_at: height_at.context("missing JPEG frame")?,
                sos: pos,
                scan: end,
            });
        }
        pos = end;
    }
    anyhow::bail!("missing JPEG scan")
}

pub(super) fn encode(frame: &Frame, view: Rect) -> Result<Patch> {
    let count = view.h.div_ceil(ROWS);
    let strips: Result<Vec<_>> = (0..count)
        .into_par_iter()
        .map(|i| {
            let mut encoder = Compressor::new()?;
            encoder.set_quality(92)?;
            encoder.set_subsamp(Subsamp::None)?;
            let y = i * ROWS;
            let offset = ((view.y + y) * frame.w + view.x) * 3;
            encoder
                .compress_to_vec(Image {
                    pixels: &frame.rgb[offset..],
                    width: view.w,
                    height: ROWS.min(view.h - y),
                    pitch: frame.w * 3,
                    format: PixelFormat::RGB,
                })
                .map_err(Into::into)
        })
        .collect();
    let strips = strips?;
    let first = &strips[0];
    let h = header(first)?;
    let interval = (view.w.div_ceil(8) * (ROWS / 8)) as u16;
    let mut data = Vec::with_capacity(strips.iter().map(Vec::len).sum());
    data.resize(count * 4, 0);
    data.extend_from_slice(&first[..h.sos]);
    let at = count * 4 + h.height_at;
    data[at..at + 2].copy_from_slice(&(view.h as u16).to_be_bytes());
    data.extend_from_slice(&[0xff, 0xdd, 0, 4]);
    data.extend_from_slice(&interval.to_be_bytes());
    data.extend_from_slice(&first[h.sos..h.scan]);
    for (i, strip) in strips.iter().enumerate() {
        // All strips use identical quantization, Huffman and sampling tables.
        let h = header(strip)?;
        let scan = &strip[h.scan..strip.len() - 2];
        data[i * 4..i * 4 + 4].copy_from_slice(&(scan.len() as u32).to_be_bytes());
        data.extend_from_slice(scan);
        let marker = if i + 1 == count {
            EOI
        } else {
            [0xff, 0xd0 + (i % 8) as u8]
        };
        data.extend_from_slice(&marker);
    }
    Ok(Patch {
        w: view.w,
        h: view.h,
        r: Rect {
            x: 0,
            y: 0,
            w: view.w,
            h: view.h,
        },
        shift: 0,
        zstd: false,
        jpeg: true,
        tiles: None,
        data,
    })
}

pub(super) fn image(p: &Patch) -> Option<&[u8]> {
    if p.jpeg {
        p.data.get(p.h.div_ceil(ROWS) * 4..)
    } else {
        None
    }
}

pub(super) fn decode(p: &Patch, frame: &mut Frame) -> Result<()> {
    let jpeg = image(p).context("missing JPEG strip lengths")?;
    let h = header(jpeg)?;
    let info = turbojpeg::read_header(jpeg)?;
    ensure!(
        (info.width, info.height) == (frame.w, frame.h)
            && !info.is_progressive
            && !info.is_arithmetic
            && !info.is_lossless
            && info.subsamp == Subsamp::None,
        "invalid motion image"
    );
    let interval = (frame.w.div_ceil(8) * (ROWS / 8)) as u16;
    ensure!(
        jpeg[..h.sos].ends_with(&[0xff, 0xdd, 0, 4, (interval >> 8) as u8, interval as u8]),
        "invalid restart interval"
    );
    let count = frame.h.div_ceil(ROWS);
    let mut encoded = &jpeg[h.scan..];
    let mut scans = Vec::with_capacity(count);
    for (i, size) in p.data[..count * 4].chunks_exact(4).enumerate() {
        let size = u32::from_be_bytes(size.try_into().unwrap()) as usize;
        let (scan, rest) = encoded
            .split_at_checked(size)
            .context("invalid JPEG strip length")?;
        let marker = if i + 1 == count {
            EOI
        } else {
            [0xff, 0xd0 + (i % 8) as u8]
        };
        encoded = rest
            .strip_prefix(&marker)
            .context("missing JPEG restart marker")?;
        scans.push(scan);
    }
    ensure!(encoded.is_empty(), "trailing JPEG data");
    let stride = frame.w * 3;
    frame
        .rgb
        .par_chunks_mut(ROWS * stride)
        .zip(scans)
        .try_for_each(|(dest, scan)| -> Result<()> {
            // A strip contains exactly one entropy scan. Never pass concealed JPEG
            // metadata or additional scans to a terminal's independent image decoder.
            ensure!(
                memchr::memchr_iter(0xff, scan).all(|i| scan.get(i + 1) == Some(&0)),
                "invalid JPEG scan"
            );
            let height = dest.len() / stride;
            let mut strip = Vec::with_capacity(h.scan + scan.len() + 2);
            strip.extend_from_slice(&jpeg[..h.scan]);
            strip[h.height_at..h.height_at + 2].copy_from_slice(&(height as u16).to_be_bytes());
            strip.extend_from_slice(scan);
            strip.extend_from_slice(&EOI);
            let mut decoder = Decompressor::new()?;
            decoder.set_scan_limit(1)?;
            decoder.decompress(
                &strip,
                Image {
                    pixels: dest,
                    width: frame.w,
                    height,
                    pitch: stride,
                    format: PixelFormat::RGB,
                },
            )?;
            Ok(())
        })
}
