use crate::pixels::{Frame, Rect};
use rayon::prelude::*;

// Source pixels and destination pixels share an integer grid. The weights
// sum to src when shrinking, or one for a point sample when enlarging.
#[derive(Clone, Copy)]
struct Coverage {
    first: usize,
    last: usize,
    first_weight: u32,
    last_weight: u32,
}

impl Coverage {
    fn at(pixel: usize, src: usize, dst: usize) -> Self {
        if dst >= src {
            let index = (2 * pixel + 1) * src / (2 * dst);
            return Self {
                first: index,
                last: index,
                first_weight: 1,
                last_weight: 1,
            };
        }
        let start = pixel * src;
        let end = start + src;
        let first = start / dst;
        let last = (end - 1) / dst;
        Self {
            first,
            last,
            first_weight: ((first + 1) * dst - start) as u32,
            last_weight: (end - last * dst) as u32,
        }
    }

    fn weight(self, index: usize, whole: usize) -> u32 {
        if index == self.first {
            self.first_weight
        } else if index == self.last {
            self.last_weight
        } else {
            whole as u32
        }
    }
}

pub(crate) fn resize(f: &Frame, w: usize, h: usize, area: Rect) -> Frame {
    let xs: Vec<_> = (area.x..area.x + area.w)
        .map(|x| Coverage::at(x, f.w, w))
        .collect();
    let weight = (if w < f.w { f.w } else { 1 }) as u32 * (if h < f.h { f.h } else { 1 }) as u32;
    let pixels = f.rgb.as_chunks::<3>().0;
    let mut out = vec![0; area.w * area.h * 3];
    let stride = area.w * 3;
    let fill = |out: &mut [u8], start: usize| {
        let mut sums = vec![[0u32; 3]; area.w];
        let mut filtered = sums.clone();
        let mut cached = usize::MAX;
        for (i, dest) in out.chunks_exact_mut(stride).enumerate() {
            let y = area.y + start + i;
            let rows = Coverage::at(y, f.h, h);
            for sy in rows.first..=rows.last {
                if cached != sy {
                    let row = &pixels[sy * f.w..(sy + 1) * f.w];
                    for (result, &columns) in filtered.iter_mut().zip(&xs) {
                        let slice = &row[columns.first..=columns.last];
                        *result = slice[0].map(|v| u32::from(v) * columns.first_weight);
                        if slice.len() > 1 {
                            let last = slice.len() - 1;
                            for c in 0..3 {
                                result[c] += u32::from(slice[last][c]) * columns.last_weight;
                            }
                            for pixel in &slice[1..last] {
                                for c in 0..3 {
                                    result[c] += u32::from(pixel[c]) * w as u32;
                                }
                            }
                        }
                    }
                    cached = sy;
                }
                let wy = rows.weight(sy, h);
                if sy == rows.first {
                    for (sum, pixel) in sums.iter_mut().zip(&filtered) {
                        *sum = pixel.map(|v| v * wy);
                    }
                } else {
                    for (sum, pixel) in sums.iter_mut().zip(&filtered) {
                        for c in 0..3 {
                            sum[c] += pixel[c] * wy;
                        }
                    }
                }
            }
            for (pixel, sum) in dest.as_chunks_mut::<3>().0.iter_mut().zip(&sums) {
                *pixel = sum.map(|v| ((v + weight / 2) / weight) as u8);
            }
        }
    };
    if area.w * area.h >= 300_000 {
        out.par_chunks_mut(32 * stride)
            .enumerate()
            .for_each(|(i, dest)| fill(dest, i * 32));
    } else {
        fill(&mut out, 0);
    }
    Frame {
        w: area.w,
        h: area.h,
        rgb: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_thin_strokes_and_samples_partial_damage_at_its_original_position() {
        // At half scale nearest-neighbor alone selects only the dark columns.
        let f = Frame {
            w: 12,
            h: 6,
            rgb: (0..72)
                .flat_map(|n| [if n % 2 == 0 { 255 } else { 0 }; 3])
                .collect(),
        };
        let half = resize(
            &f,
            6,
            3,
            Rect {
                x: 0,
                y: 0,
                w: 6,
                h: 3,
            },
        );
        assert!(half.rgb.iter().all(|&v| v == 128));
        let stripe = Frame {
            w: 3,
            h: 1,
            rgb: vec![0, 0, 0, 120, 120, 120, 240, 240, 240],
        };
        assert_eq!(
            resize(
                &stripe,
                2,
                1,
                Rect {
                    x: 0,
                    y: 0,
                    w: 2,
                    h: 1
                }
            )
            .rgb,
            [40, 40, 40, 200, 200, 200]
        );
        let varied = Frame {
            w: 12,
            h: 6,
            rgb: (0..216).map(|v| ((v * 53) % 251) as u8).collect(),
        };
        // Exercise fractional reduction, enlargement and mixed axes.
        for (w, h) in [(7, 4), (18, 10), (7, 9), (17, 4)] {
            let all = resize(&varied, w, h, Rect { x: 0, y: 0, w, h });
            for area in [
                Rect {
                    x: 1,
                    y: 1,
                    w: 3,
                    h: 2,
                },
                Rect {
                    x: w - 1,
                    y: h - 1,
                    w: 1,
                    h: 1,
                },
            ] {
                assert_eq!(all.crop(area).unwrap().rgb, resize(&varied, w, h, area).rgb);
            }
        }
    }
}
