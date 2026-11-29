use crate::pixels::{Frame, Rect};
use std::io::{Result, Write};

const COLORS: usize = 256;
const UNKNOWN: u16 = u16::MAX;

fn key(rgb: &[u8; 3]) -> usize {
    // Neutral shades can use all 101 intensities that SIXEL can represent.
    if rgb[0] == rgb[1] && rgb[1] == rgb[2] {
        return 32768 + (usize::from(rgb[0]) * 100 + 127) / 255;
    }
    (usize::from(rgb[0] >> 3) << 10) | (usize::from(rgb[1] >> 3) << 5) | usize::from(rgb[2] >> 3)
}

struct Bin {
    key: usize,
    count: u32,
    sum: [u32; 3],
}

impl Bin {
    fn rgb(&self) -> [u8; 3] {
        self.sum.map(|s| ((s + self.count / 2) / self.count) as u8)
    }
}

struct Palette {
    rgb: Vec<[u8; 3]>,
    lut: Vec<u16>,
    limit: usize,
}

impl Palette {
    fn sample(pixels: &[[u8; 3]], xs: &[usize], ys: &[usize]) -> Self {
        let mut lut = vec![UNKNOWN; 32768 + 101];
        let mut bins: Vec<Bin> = Vec::new();
        let n = xs.len() * ys.len();
        let samples = n.min(4096);
        // Jitter inside equal-sized intervals to avoid repeatedly sampling the
        // same column of a terminal font or the same phase of a dither pattern.
        let mut random = 0u32;
        for i in 0..samples {
            let start = (i as u64 * n as u64 / samples as u64) as usize;
            let end = ((i + 1) as u64 * n as u64 / samples as u64) as usize;
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            let pos = start + random as usize % (end - start);
            let offset = ys[pos / xs.len()] + xs[pos % xs.len()];
            let rgb = &pixels[offset];
            let k = key(rgb);
            if lut[k] == UNKNOWN {
                lut[k] = bins.len() as u16;
                bins.push(Bin {
                    key: k,
                    count: 0,
                    sum: [0; 3],
                });
            }
            let bin = &mut bins[usize::from(lut[k])];
            bin.count += 1;
            for (sum, &channel) in bin.sum.iter_mut().zip(rgb) {
                *sum += u32::from(channel);
            }
        }

        bins.sort_unstable_by_key(|b| (std::cmp::Reverse(b.count), b.key));
        lut.fill(UNKNOWN);
        let flat = bins.len() > 64
            && bins.iter().take(8).map(|b| b.count).sum::<u32>() as usize * 5 > samples * 4;
        let limit = if flat { 64 } else { COLORS };
        let mut rgb = Vec::with_capacity(limit);
        if bins.len() > limit {
            // Reserve one representative for each occupied region of RGB space.
            // Rare saturated details otherwise disappear into common backgrounds.
            let levels = if flat { 4 } else { 6 };
            let mut covered = [false; 216];
            for bin in &bins {
                let color = bin.rgb();
                let [r, g, b] = color.map(|v| (usize::from(v) * (levels - 1) + 127) / 255);
                if !std::mem::replace(&mut covered[(r * levels + g) * levels + b], true) {
                    lut[bin.key] = rgb.len() as u16;
                    rgb.push(color);
                }
            }
        }
        for bin in &bins {
            if rgb.len() == limit {
                break;
            }
            if lut[bin.key] == UNKNOWN {
                lut[bin.key] = rgb.len() as u16;
                rgb.push(bin.rgb());
            }
        }
        Self { rgb, lut, limit }
    }

    #[inline]
    fn index(&mut self, color: &[u8; 3]) -> usize {
        let k = key(color);
        if self.lut[k] == UNKNOWN {
            self.lut[k] = self.assign(color) as u16;
        }
        usize::from(self.lut[k])
    }

    #[cold]
    fn assign(&mut self, color: &[u8; 3]) -> usize {
        if self.rgb.len() < self.limit {
            self.rgb.push(*color);
            return self.rgb.len() - 1;
        }
        self.rgb
            .iter()
            .enumerate()
            .min_by_key(|(_, p)| {
                (i32::from(p[0]) - i32::from(color[0])).pow(2)
                    + (i32::from(p[1]) - i32::from(color[1])).pow(2)
                    + (i32::from(p[2]) - i32::from(color[2])).pow(2)
            })
            .unwrap()
            .0
    }
}

fn run(out: &mut Vec<u8>, mask: u8, n: usize) -> Result<()> {
    if n > 3 {
        write!(out, "!{n}")?;
        out.push(mask + 63);
    } else {
        out.extend(std::iter::repeat_n(mask + 63, n));
    }
    Ok(())
}

pub(super) fn draw(out: &mut Vec<u8>, f: &Frame, w: usize, h: usize, area: Rect) -> Result<()> {
    // Filtering uses absolute viewport coordinates so a partial redraw samples
    // exactly the same source coverage as the corresponding full-frame pixels.
    let scaled;
    let (f, w, h, area) = if w < f.w || h < f.h {
        scaled = super::sample::resize(f, w, h, area);
        (&scaled, scaled.w, scaled.h, scaled.rect())
    } else {
        (f, w, h, area)
    };
    write!(out, "\x1bP0;1;0q\"1;1;{};{}", area.w, area.h)?;
    let xs: Vec<_> = (area.x..area.x + area.w)
        .map(|x| (2 * x + 1) * f.w / (2 * w))
        .collect();
    let ys: Vec<_> = (area.y..area.y + area.h)
        .map(|y| (2 * y + 1) * f.h / (2 * h) * f.w)
        .collect();
    let pixels = f.rgb.as_chunks::<3>().0;
    let mut palette = Palette::sample(pixels, &xs, &ys);
    let background = palette.rgb[0];
    let mut defined = [false; COLORS];
    let mut masks = vec![0u8; COLORS * area.w];
    let mut blocks: Vec<Vec<usize>> = vec![Vec::new(); COLORS];
    for (band, rows) in ys.chunks(6).enumerate() {
        if band > 0 {
            out.push(b'-');
        }
        // Paint the common background in one run. Only visit occupied
        // 32-column blocks when encoding other colors in a sparse text image.
        for (block, columns) in xs.chunks(32).enumerate() {
            let mut used = [false; COLORS];
            for (bit, &row) in rows.iter().enumerate() {
                for (i, &x) in columns.iter().enumerate() {
                    let pixel = &pixels[row + x];
                    if *pixel == background {
                        continue;
                    }
                    let k = palette.index(pixel);
                    if k != 0 {
                        masks[k * area.w + block * 32 + i] |= 1 << bit;
                        if !used[k] {
                            blocks[k].push(block);
                            used[k] = true;
                        }
                    }
                }
            }
        }
        for (k, used) in blocks
            .iter_mut()
            .enumerate()
            .filter(|(k, v)| *k == 0 || !v.is_empty())
        {
            if !defined[k] {
                let [r, g, b] = palette.rgb[k].map(|v| (u16::from(v) * 100 + 127) / 255);
                write!(out, "#{k};2;{r};{g};{b}")?;
                defined[k] = true;
            }
            // Some xterm versions treat defining and selecting a color as separate commands.
            write!(out, "#{k}")?;
            if k == 0 {
                run(out, (1 << rows.len()) - 1, area.w)?;
            } else {
                let color = &mut masks[k * area.w..(k + 1) * area.w];
                let mut next_column = 0;
                let mut run_mask = 0;
                let mut run_length = 0;
                for block in used.drain(..) {
                    let start = block * 32;
                    let line = &mut color[start..(start + 32).min(area.w)];
                    for (i, pixel) in line.iter_mut().enumerate() {
                        let mask = std::mem::take(pixel);
                        if mask == 0 {
                            continue;
                        }
                        let x = start + i;
                        if x != next_column || mask != run_mask {
                            run(out, run_mask, run_length)?;
                            run(out, 0, x - next_column)?;
                            run_mask = mask;
                            run_length = 0;
                        }
                        run_length += 1;
                        next_column = x + 1;
                    }
                }
                run(out, run_mask, run_length)?;
            }
            out.push(b'$');
        }
    }
    out.extend_from_slice(b"\x1b\\");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_runs_cross_block_boundaries_and_skip_blank_columns() {
        let mut frame = Frame {
            w: 72,
            h: 6,
            rgb: vec![0; 72 * 6 * 3],
        };
        for (columns, rows) in [(1..7, 0..1), (29..36, 0..2), (36..38, 2..3), (66..67, 5..6)] {
            for y in rows {
                let start = (y * frame.w + columns.start) * 3;
                frame.rgb[start..start + columns.len() * 3].fill(255);
            }
        }
        let mut output = Vec::new();
        draw(&mut output, &frame, frame.w, frame.h, frame.rect()).unwrap();
        assert!(output.ends_with(b"#1?!6@!22?!7BCC!28?_$\x1b\\"));
    }

    #[test]
    fn grayscale_ramp_uses_each_available_sixel_intensity() {
        let f = Frame {
            w: 256,
            h: 1,
            rgb: (0..=255).flat_map(|v| [v; 3]).collect(),
        };
        let mut out = Vec::new();
        draw(&mut out, &f, f.w, 1, f.rect()).unwrap();
        let s = std::str::from_utf8(&out).unwrap();
        for pct in 0..=100 {
            assert!(s.contains(&format!(";2;{pct};{pct};{pct}")));
        }
    }

    #[test]
    fn preserves_nearby_theme_colors_and_a_rare_pixel() {
        let f = Frame {
            w: 256,
            h: 64,
            rgb: (0..256 * 64)
                .flat_map(|i| match i {
                    137 => [240, 63, 19],
                    i if i % 4 == 0 => [28, 34, 44],
                    _ => [18, 22, 32],
                })
                .collect(),
        };
        let mut output = Vec::new();
        draw(&mut output, &f, f.w, f.h, f.rect()).unwrap();
        let s = std::str::from_utf8(&output).unwrap();
        assert!(s.contains("#0;2;7;9;13#0"));
        assert!(s.contains(";2;11;13;17"));
        assert!(s.contains(";2;94;25;7"));
    }
}
