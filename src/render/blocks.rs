use crate::pixels::{Frame, Rect};
use std::io::{Result, Write};

type Rgb = [u8; 3];

fn cell(colors: [Rgb; 4]) -> (char, Rgb, Rgb) {
    if colors.iter().all(|&c| c == colors[0]) {
        return ('▀', colors[0], colors[0]);
    }
    // A text cell has one foreground and one background. These seven glyphs
    // cover all two-color partitions of its quadrants (up to swapping colors).
    let glyphs = ['▘', '▝', '▀', '▖', '▌', '▞', '▛'];
    let mut best = ('▀', colors[0], colors[3]);
    let mut least_error = u32::MAX;
    for (mask, glyph) in (1u8..=7).zip(glyphs) {
        let group = |i: usize| usize::from(mask & (1 << i) != 0);
        let mut sums = [[0u16; 3]; 2];
        let mut counts = [0u16; 2];
        for (i, rgb) in colors.iter().enumerate() {
            let group = group(i);
            counts[group] += 1;
            for (sum, &v) in sums[group].iter_mut().zip(rgb) {
                *sum += u16::from(v);
            }
        }
        let means = [0, 1].map(|g| sums[g].map(|v| ((v + counts[g] / 2) / counts[g]) as u8));
        let mut error = 0;
        for (i, rgb) in colors.iter().enumerate() {
            for (&value, mean) in rgb.iter().zip(means[group(i)]) {
                error += u32::from(value.abs_diff(mean)).pow(2);
            }
        }
        if error < least_error {
            best = (glyph, means[1], means[0]);
            least_error = error;
            if error == 0 {
                break;
            }
        }
    }
    best
}

pub(super) fn draw(out: &mut Vec<u8>, frame: &Frame, bounds: Rect, cells: Rect) -> Result<()> {
    let area = Rect {
        x: 2 * cells.x,
        y: 2 * cells.y,
        w: 2 * cells.w,
        h: 2 * cells.h,
    };
    let tile = super::sample::resize(frame, 2 * bounds.w, 2 * bounds.h, area);
    for (row, pair) in tile
        .rgb
        .as_chunks::<3>()
        .0
        .chunks_exact(tile.w * 2)
        .enumerate()
    {
        write!(
            out,
            "\x1b[{};{}H",
            bounds.y + cells.y + row + 1,
            bounds.x + cells.x + 1
        )?;
        let (upper, lower) = pair.split_at(tile.w);
        let (mut fg, mut bg) = (None, None);
        for (top, bottom) in upper.chunks_exact(2).zip(lower.chunks_exact(2)) {
            let (glyph, front, back) = cell([top[0], top[1], bottom[0], bottom[1]]);
            if fg != Some(front) {
                let [r, g, b] = front;
                write!(out, "\x1b[38;2;{r};{g};{b}m")?;
                fg = Some(front);
            }
            if bg != Some(back) {
                let [r, g, b] = back;
                write!(out, "\x1b[48;2;{r};{g};{b}m")?;
                bg = Some(back);
            }
            write!(out, "{glyph}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_and_diagonal_edges_survive_in_one_cell() {
        let (ink, paper) = ([13, 45, 84], [230, 245, 255]);
        assert_eq!(cell([ink, paper, ink, paper]), ('▌', ink, paper));
        assert_eq!(cell([paper, ink, ink, paper]), ('▞', ink, paper));
    }

    #[test]
    fn downsampling_preserves_thin_strokes_between_sample_centers() {
        let mut frame = Frame {
            w: 16,
            h: 8,
            rgb: vec![0; 16 * 8 * 3],
        };
        for y in 0..8 {
            frame.rgb[(y * 16 + 2) * 3..(y * 16 + 3) * 3].fill(255);
        }
        let bounds = Rect {
            x: 3,
            y: 2,
            w: 1,
            h: 1,
        };
        let mut out = Vec::new();
        draw(
            &mut out,
            &frame,
            bounds,
            Rect {
                x: 0,
                y: 0,
                ..bounds
            },
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "\x1b[3;4H\x1b[38;2;32;32;32m\x1b[48;2;0;0;0m▌"
        );
    }
}
