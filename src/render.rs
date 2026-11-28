use crate::pixels::{Frame, Patch, Rect};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::ValueEnum;
use std::{env, io::Write};
use termina::WindowSize;

#[derive(Clone, Copy, Debug, Default, ValueEnum, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Auto,
    Kitty,
    Iterm,
    Sixel,
    Blocks,
}
impl Mode {
    pub fn detect(self) -> Self {
        if self != Self::Auto {
            return self;
        }
        if env::var_os("TMUX").is_some() || env::var_os("STY").is_some() {
            return Self::Blocks;
        }
        let term = env::var("TERM").unwrap_or_default();
        if env::var_os("KITTY_WINDOW_ID").is_some() || term == "xterm-kitty" {
            return Self::Kitty;
        }
        if matches!(
            env::var("TERM_PROGRAM").as_deref(),
            Ok("iTerm.app" | "WezTerm")
        ) {
            return Self::Iterm;
        }
        if env::var_os("WT_SESSION").is_some() || term.contains("sixel") || term == "mlterm" {
            return Self::Sixel;
        }
        Self::Blocks
    }
}
pub fn cell(s: WindowSize) -> (usize, usize) {
    let w = s.pixel_width.unwrap_or(0) / s.cols.max(1);
    let h = s.pixel_height.unwrap_or(0) / s.rows.max(1);
    if w > 0 && h > 0 {
        (w.into(), h.into())
    } else {
        (8, 16)
    }
}
pub fn viewport(s: WindowSize, f: &Frame) -> Rect {
    let (cw, ch) = cell(s);
    let cols = usize::from(s.cols.max(1));
    let rows = usize::from(s.rows.saturating_sub(2).max(1));
    let scale = (cols as f64 * cw as f64 / f.w as f64).min(rows as f64 * ch as f64 / f.h as f64);
    let w = ((f.w as f64 * scale / cw as f64).round() as usize).clamp(1, cols);
    let h = ((f.h as f64 * scale / ch as f64).round() as usize).clamp(1, rows);
    Rect {
        x: (cols - w) / 2,
        y: 1 + (rows - h) / 2,
        w,
        h,
    }
}

// Round outwards so all cells sampling the changed source pixels get repainted.
fn dirty_cells(bounds: Rect, frame: &Frame, area: Rect) -> Rect {
    let x = area.x * bounds.w / frame.w;
    let y = area.y * bounds.h / frame.h;
    Rect {
        x,
        y,
        w: ((area.x + area.w) * bounds.w).div_ceil(frame.w) - x,
        h: ((area.y + area.h) * bounds.h).div_ceil(frame.h) - y,
    }
}
const ID: u32 = 7812401;
pub const CLEAR: &str = "\x1b[2J\x1b[H";
pub const MINT: &str = "\x1b[1;38;2;115;236;189m";
pub const RESET: &str = "\x1b[0m";
pub struct Renderer {
    pub mode: Mode,
    layout: Option<(WindowSize, usize, usize)>,
    buf: Vec<u8>,
    kitty_compose: bool,
    scratch_frame: bool,
}
impl Renderer {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode: mode.detect(),
            layout: None,
            buf: Vec::new(),
            // Native kitty exports KITTY_PUBLIC_KEY since 0.26, after frame composition in 0.22.
            kitty_compose: env::var_os("KITTY_WINDOW_ID").is_some()
                && env::var_os("KITTY_PUBLIC_KEY").is_some()
                && env::var_os("TMUX").is_none()
                && env::var_os("STY").is_none(),
            scratch_frame: false,
        }
    }
    pub fn clear(&mut self, out: &mut impl Write) -> Result<()> {
        if self.mode == Mode::Kitty {
            write!(out, "\x1b_Ga=d,d=I,i={ID},q=2\x1b\\")?
        }
        self.layout = None;
        out.write_all(CLEAR.as_bytes())?;
        Ok(())
    }
    pub fn draw(
        &mut self,
        out: &mut impl Write,
        size: WindowSize,
        f: &Frame,
        patch: Option<&Patch>,
    ) -> Result<bool> {
        self.draw_damage(out, size, f, patch.map(|p| p.r), patch)
    }

    pub fn draw_region(
        &mut self,
        out: &mut impl Write,
        size: WindowSize,
        f: &Frame,
        region: Rect,
    ) -> Result<bool> {
        self.draw_damage(out, size, f, Some(region), None)
    }

    fn draw_damage(
        &mut self,
        out: &mut impl Write,
        size: WindowSize,
        f: &Frame,
        damage: Option<Rect>,
        patch: Option<&Patch>,
    ) -> Result<bool> {
        if f.w == 0 {
            return Ok(false);
        }
        let layout = (size, f.w, f.h);
        let resized = self.layout != Some(layout);
        if !resized && damage.is_none() {
            return Ok(false);
        }
        self.layout = Some(layout);
        self.buf.clear();
        if resized {
            self.buf.extend_from_slice(CLEAR.as_bytes())
        }
        let b = viewport(size, f);
        let changed = damage.filter(|_| !resized).unwrap_or_else(|| f.rect());
        let split = patch
            .filter(|_| !resized && self.mode != Mode::Iterm)
            .and_then(split_tile_damage);
        let regions = split
            .as_ref()
            .map_or(std::slice::from_ref(&changed), |r| r.as_slice());
        let move_to = |out: &mut Vec<u8>, x: usize, y: usize| {
            write!(out, "\x1b[{};{}H", b.y + y + 1, b.x + x + 1)
        };
        match self.mode {
            Mode::Kitty => {
                self.buf.extend_from_slice(b"\x1b[?2026h");
                if resized {
                    self.scratch_frame = false;
                }
                let scroll =
                    patch.filter(|p| self.kitty_compose && !resized && p.zstd && p.shift != 0);
                if let Some((p, strips)) = scroll.and_then(|p| scroll_strips(p).map(|s| (p, s))) {
                    if !self.scratch_frame {
                        write!(
                            self.buf,
                            "\x1b_Ga=f,i={ID},s=1,v=1,f=24,z=-1,q=2;AAAA\x1b\\"
                        )?;
                        self.scratch_frame = true;
                    }
                    // Kitty disallows overlapping copies within a single animation frame.
                    // Stage the surviving rows in frame 2, then put them back into the root.
                    let src_y = p.r.y + usize::from(p.shift.max(0) as u16);
                    let dst_y = p.r.y + usize::from((-p.shift).max(0) as u16);
                    let h = p.r.h - usize::from(p.shift.unsigned_abs());
                    let (x, w) = (p.r.x, p.r.w);
                    write!(
                        self.buf,
                        "\x1b_Ga=c,i={ID},r=1,c=2,X={x},Y={src_y},w={w},h={h},C=1,q=2\x1b\\\x1b_Ga=c,i={ID},r=2,c=1,x={x},y={dst_y},w={w},h={h},C=1,q=2\x1b\\"
                    )?;
                    for strip in strips {
                        kitty_image(&mut self.buf, b, false, strip, &f.encode(strip)?.data)?;
                    }
                } else if let Some(regions) = split {
                    for region in regions {
                        kitty_image(&mut self.buf, b, false, region, &f.encode(region)?.data)?;
                    }
                } else {
                    if resized {
                        move_to(&mut self.buf, 0, 0)?;
                    }
                    let reencoded;
                    let pixels = match patch {
                        Some(p) if !p.zstd && p.shift == 0 && p.r == changed => &p.data,
                        _ => {
                            reencoded = f.encode(changed)?;
                            &reencoded.data
                        }
                    };
                    kitty_image(&mut self.buf, b, resized, changed, pixels)?;
                }
                self.buf.extend_from_slice(b"\x1b[?2026l");
            }
            Mode::Iterm => iterm(&mut self.buf, f, b, changed)?,
            Mode::Sixel => {
                let (cw, ch) = cell(size);
                let known_cells = size.pixel_width.map(usize::from)
                    == Some(usize::from(size.cols) * cw)
                    && size.pixel_height.map(usize::from) == Some(usize::from(size.rows) * ch)
                    && size.cols > 0
                    && size.rows > 0;
                let full = f.rect();
                for &region in if known_cells {
                    regions
                } else {
                    std::slice::from_ref(&full)
                } {
                    let cells = dirty_cells(b, f, region);
                    move_to(&mut self.buf, cells.x, cells.y)?;
                    let area = Rect {
                        x: cells.x * cw,
                        y: cells.y * ch,
                        w: cells.w * cw,
                        h: cells.h * ch,
                    };
                    sixel(&mut self.buf, f, b.w * cw, b.h * ch, area)?;
                }
            }
            Mode::Blocks | Mode::Auto => {
                for &region in regions {
                    let cells = dirty_cells(b, f, region);
                    for row in cells.y..cells.y + cells.h {
                        move_to(&mut self.buf, cells.x, row)?;
                        let (mut fg, mut bg) = (None, None);
                        for col in cells.x..cells.x + cells.w {
                            let x = (2 * col + 1) * f.w / (2 * b.w);
                            let pixel = |half| {
                                let y = (4 * row + 2 * half + 1) * f.h / (4 * b.h);
                                let i = (y * f.w + x) * 3;
                                &f.rgb[i..i + 3]
                            };
                            let (a, c) = (pixel(0usize), pixel(1usize));
                            if fg != Some(a) {
                                write!(self.buf, "\x1b[38;2;{};{};{}m", a[0], a[1], a[2])?;
                                fg = Some(a)
                            }
                            if bg != Some(c) {
                                write!(self.buf, "\x1b[48;2;{};{};{}m", c[0], c[1], c[2])?;
                                bg = Some(c)
                            }
                            self.buf.extend_from_slice("▀".as_bytes())
                        }
                    }
                }
                self.buf.extend_from_slice(RESET.as_bytes())
            }
        }
        out.write_all(&self.buf)?;
        Ok(resized)
    }
}

fn iterm(out: &mut Vec<u8>, f: &Frame, b: Rect, changed: Rect) -> Result<()> {
    let changed_cells = dirty_cells(b, f, changed);
    let mut tile_w = iterm_tile_cells(b.w, f.w);
    let mut tile_h = iterm_tile_cells(b.h, f.h);
    let right = changed_cells.x + changed_cells.w;
    let bottom = changed_cells.y + changed_cells.h;
    // A full upload is cheaper for dense motion. Smaller updates overwrite
    // fixed tiles; doubling the grid limits PNG count and retained images.
    if changed.w * changed.h * 2 >= f.w * f.h {
        (tile_w, tile_h) = (b.w, b.h);
    } else {
        while (right.div_ceil(tile_w) - changed_cells.x / tile_w)
            * (bottom.div_ceil(tile_h) - changed_cells.y / tile_h)
            > 8
        {
            tile_w = (tile_w * 2).min(b.w);
            tile_h = (tile_h * 2).min(b.h);
        }
    }
    let mut rgb = Vec::new();
    for row in changed_cells.y / tile_h..bottom.div_ceil(tile_h) {
        let y = row * tile_h;
        let h = tile_h.min(b.h - y);
        for col in changed_cells.x / tile_w..right.div_ceil(tile_w) {
            let x = col * tile_w;
            let w = tile_w.min(b.w - x);
            let area = Rect {
                x: x * f.w / b.w,
                y: y * f.h / b.h,
                w: w * f.w / b.w,
                h: h * f.h / b.h,
            };
            let start = area.y * f.w * 3;
            let rows = &f.rgb[start..start + area.h * f.w * 3];
            let data = if area.w == f.w {
                rows
            } else {
                rgb.clear();
                rgb.reserve(area.w * area.h * 3);
                for row in rows.chunks_exact(f.w * 3) {
                    rgb.extend_from_slice(&row[area.x * 3..(area.x + area.w) * 3]);
                }
                &rgb
            };
            write!(out, "\x1b[{};{}H", b.y + y + 1, b.x + x + 1)?;
            write!(
                out,
                "\x1b]1337;File=inline=1;width={w};height={h};preserveAspectRatio=0:"
            )?;
            let mut encoded = base64::write::EncoderWriter::new(&mut *out, &STANDARD);
            let mut png = png::Encoder::new(&mut encoded, area.w as u32, area.h as u32);
            png.set_color(png::ColorType::Rgb);
            png.set_depth(png::BitDepth::Eight);
            png.set_compression(png::Compression::Fastest);
            let mut writer = png.write_header()?;
            writer.write_image_data(data)?;
            writer.finish()?;
            encoded.finish()?.push(7);
        }
    }
    Ok(())
}

// The protocol places PNGs at whole cells. Snap each tile to boundaries that
// are also whole source pixels, keeping the scale identical to the full image.
fn iterm_tile_cells(cells: usize, pixels: usize) -> usize {
    let (mut a, mut b) = (cells, pixels);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let pixels_per_group = pixels / a;
    cells / a * (32 / pixels_per_group).max(1)
}

// A terminal edit has its own compositing cost. Split large, scattered tile
// updates only when a pair of bounding boxes saves substantial pixel work.
fn split_tile_damage(p: &Patch) -> Option<[Rect; 2]> {
    let tiles = p.changed_tiles()?;
    if p.r.w * p.r.h < 256 * 256 {
        return None;
    }
    let mut buckets = [[None::<Rect>; 8]; 2];
    for tile in tiles {
        for (axis, (offset, extent)) in [(tile.y - p.r.y, p.r.h), (tile.x - p.r.x, p.r.w)]
            .into_iter()
            .enumerate()
        {
            let bucket = ((offset + 1) * 8).div_ceil(extent) - 1;
            let entry = &mut buckets[axis][bucket];
            *entry = Some(entry.map_or(tile, |old| old.union(tile)));
        }
    }
    let mut best = None;
    let mut cost = p.r.w * p.r.h * 3 / 4;
    for bins in buckets {
        for cut in 1..bins.len() {
            let (left, right) = bins.split_at(cut);
            let bounds = |bins: &[Option<Rect>]| bins.iter().flatten().copied().reduce(Rect::union);
            if let (Some(a), Some(b)) = (bounds(left), bounds(right)) {
                let area = a.w * a.h + b.w * b.h;
                if area < cost {
                    cost = area;
                    best = Some([a, b]);
                }
            }
        }
    }
    best
}

// Keep a sparse correction in a few horizontal strips. A busy frame is cheaper
// to upload once than to ask the terminal to update its backing image repeatedly.
fn scroll_strips(p: &Patch) -> Option<Vec<Rect>> {
    let mut strips: Vec<Rect> = Vec::new();
    for y in 0..p.r.h {
        if !p.changed_scroll_row(y) {
            continue;
        }
        let top = p.r.y + y;
        if let Some(last) = strips.last_mut()
            && top <= last.y + last.h + 8
        {
            last.h = top + 1 - last.y;
        } else if strips.len() < 4 {
            strips.push(Rect {
                y: top,
                h: 1,
                ..p.r
            });
        } else {
            return None;
        }
    }
    let changed: usize = strips.iter().map(|r| r.h).sum();
    (changed * 4 <= p.r.h).then_some(strips)
}

fn kitty_image(out: &mut Vec<u8>, bounds: Rect, root: bool, r: Rect, pixels: &[u8]) -> Result<()> {
    let mut cmd = if root {
        format!("a=T,i={ID},p=1,c={},r={},C=1", bounds.w, bounds.h)
    } else {
        format!("a=f,i={ID},r=1,x={},y={}", r.x, r.y)
    };
    cmd += &format!(",f=24,o=z,s={},v={},", r.w, r.h);
    let mut chunks = pixels.chunks(3072).peekable();
    while let Some(chunk) = chunks.next() {
        write!(
            out,
            "\x1b_G{cmd}q=2,m={};",
            u8::from(chunks.peek().is_some())
        )?;
        let start = out.len();
        out.resize(start + chunk.len().div_ceil(3) * 4, 0);
        STANDARD.encode_slice(chunk, &mut out[start..])?;
        out.extend_from_slice(b"\x1b\\");
        // Kitty reads the edited frame number on the final chunk as well.
        if root {
            cmd.clear();
        }
    }
    Ok(())
}

fn sixel(out: &mut Vec<u8>, f: &Frame, w: usize, h: usize, area: Rect) -> Result<()> {
    write!(out, "\x1bP0;1;0q\"1;1;{};{}", area.w, area.h)?;
    let mut defined = [false; 216];
    let mut masks = vec![0u8; 216 * area.w];
    let samples: Vec<_> = (area.x..area.x + area.w)
        .map(|x| (2 * x + 1) * f.w / (2 * w))
        .collect();
    for y in (0..area.h).step_by(6) {
        let mut ends = [0; 216];
        for bit in 0..6.min(area.h - y) {
            let sy = (2 * (area.y + y + bit) + 1) * f.h / (2 * h);
            for (x, &sx) in samples.iter().enumerate() {
                let i = (sy * f.w + sx) * 3;
                let q = |n: usize| (usize::from(f.rgb[i + n]) + 25) / 51;
                let k = q(0) * 36 + q(1) * 6 + q(2);
                masks[k * area.w + x] |= 1 << bit;
                ends[k] = x + 1;
            }
        }
        for (k, end) in ends.into_iter().enumerate().filter(|&(_, end)| end != 0) {
            write!(out, "#{k}")?;
            if !defined[k] {
                write!(out, ";2;{};{};{}", k / 36 * 20, k / 6 % 6 * 20, k % 6 * 20)?;
                defined[k] = true
            }
            let line = &mut masks[k * area.w..k * area.w + end];
            let mut x = 0;
            while x < end {
                let start = x;
                let mask = line[x];
                while x < end && line[x] == mask {
                    x += 1
                }
                let n = x - start;
                if n > 3 {
                    write!(out, "!{n}")?;
                    out.push(mask + 63)
                } else {
                    out.extend(std::iter::repeat_n(mask + 63, n))
                }
            }
            line.fill(0);
            out.push(b'$');
        }
        if y + 6 < area.h {
            out.push(b'-')
        }
    }
    out.extend_from_slice(b"\x1b\\");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iterm_png_updates_restore_source_pixels_at_the_original_scale() -> Result<()> {
        use std::io::Cursor;

        let mut f = Frame {
            w: 640,
            h: 360,
            rgb: (0..640 * 360 * 3).map(|n| (n % 251) as u8).collect(),
        };
        let mut renderer = Renderer::new(Mode::Iterm);
        for cols in [64, 49] {
            let s = WindowSize {
                cols,
                rows: 20,
                pixel_width: Some(cols * 10),
                pixel_height: Some(400),
            };
            let bounds = viewport(s, &f);
            let mut canvas = vec![0; f.rgb.len()];
            for change in [
                f.rect(),
                Rect {
                    x: 58,
                    y: 57,
                    w: 8,
                    h: 9,
                },
                Rect {
                    x: 631,
                    y: 353,
                    w: 9,
                    h: 7,
                },
            ] {
                for y in change.y..change.y + change.h {
                    for x in change.x..change.x + change.w {
                        f.rgb[(y * f.w + x) * 3] ^= 231;
                    }
                }
                let mut output = Vec::new();
                renderer.draw_region(&mut output, s, &f, change)?;
                let mut uploads = 0;
                for command in std::str::from_utf8(&output)?.split("\x1b[") {
                    let Some((position, command)) =
                        command.split_once("H\x1b]1337;File=inline=1;width=")
                    else {
                        continue;
                    };
                    let (row, col) = position.split_once(';').unwrap();
                    let x = col.parse::<usize>()? - 1 - bounds.x;
                    let y = row.parse::<usize>()? - 1 - bounds.y;
                    let (cols, command) = command.split_once(";height=").unwrap();
                    let (rows, data) = command.split_once(";preserveAspectRatio=0:").unwrap();
                    let data = STANDARD.decode(data.strip_suffix('\x07').unwrap())?;
                    let mut png = png::Decoder::new(Cursor::new(data)).read_info()?;
                    let mut rgb = vec![0; png.output_buffer_size().unwrap()];
                    let info = png.next_frame(&mut rgb)?;
                    let w = info.width as usize;
                    let h = info.height as usize;
                    assert_eq!(w * bounds.w, cols.parse::<usize>()? * f.w);
                    assert_eq!(h * bounds.h, rows.parse::<usize>()? * f.h);
                    assert_eq!((x * f.w % bounds.w, y * f.h % bounds.h), (0, 0));
                    for (dy, row) in rgb.chunks_exact(w * 3).enumerate() {
                        let start = ((y * f.h / bounds.h + dy) * f.w + x * f.w / bounds.w) * 3;
                        canvas[start..start + row.len()].copy_from_slice(row);
                    }
                    uploads += 1;
                }
                if change == f.rect() {
                    assert_eq!(uploads, 1);
                }
                if cols == 64 && change.x == 58 {
                    assert_eq!(uploads, 4);
                }
                assert_eq!(canvas, f.rgb);
            }
        }
        Ok(())
    }

    #[test]
    fn distant_motion_is_repainted_in_small_regions() -> Result<()> {
        let old = Frame {
            w: 880,
            h: 420,
            rgb: vec![8; 880 * 420 * 3],
        };
        let mut next = old.clone();
        for (x, y) in [(30, 5), (810, 385)] {
            next.rgb[(y * next.w + x) * 3] ^= 55;
        }
        let mut encoder = crate::pixels::Encoder::with_zstd()?;
        let p = encoder.update(&next, &old, old.rect(), false)?.unwrap();
        let regions = split_tile_damage(&p).unwrap();
        let spans = |r: Rect, t: Rect| {
            r.x <= t.x && r.y <= t.y && r.x + r.w >= t.x + t.w && r.y + r.h >= t.y + t.h
        };
        assert!(
            p.changed_tiles()
                .unwrap()
                .all(|t| regions.iter().any(|&r| spans(r, t)))
        );
        assert!(regions.iter().map(|r| r.w * r.h).sum::<usize>() < 10000);
        let size = WindowSize {
            cols: 110,
            rows: 30,
            pixel_width: Some(880),
            pixel_height: Some(480),
        };
        for mode in [Mode::Sixel, Mode::Blocks] {
            let mut renderer = Renderer::new(mode);
            renderer.draw(&mut std::io::sink(), size, &old, None)?;
            let mut output = Vec::new();
            renderer.draw(&mut output, size, &next, Some(&p))?;
            let text = std::str::from_utf8(&output)?;
            if mode == Mode::Sixel {
                assert_eq!(text.matches("\x1bP0;1;0q").count(), 2);
            } else {
                assert!(text.matches('▀').count() < 150);
            }
        }
        Ok(())
    }

    #[test]
    fn kitty_scroll_preserves_margins_and_reuses_one_scratch_frame() -> Result<()> {
        let frame = Frame {
            w: 80,
            h: 100,
            rgb: vec![33; 80 * 100 * 3],
        };
        let area = Rect {
            x: 9,
            y: 7,
            w: 60,
            h: 80,
        };
        let size = WindowSize {
            cols: 20,
            rows: 12,
            pixel_width: None,
            pixel_height: None,
        };
        let mut renderer = Renderer::new(Mode::Kitty);
        renderer.kitty_compose = true;
        renderer.draw(&mut std::io::sink(), size, &frame, None)?;
        for shift in [3i16, -3] {
            let mut p = frame.encode(area)?;
            p.shift = shift;
            p.zstd = true;
            p.data = vec![0; 10];
            let exposed = if shift > 0 { 77..80 } else { 0..3 };
            for y in exposed {
                p.data[y / 8] |= 1 << (y % 8);
            }
            p.data[3] |= 1 << 4;
            let mut out = Vec::new();
            renderer.draw(&mut out, size, &frame, Some(&p))?;
            let output = std::str::from_utf8(&out)?;
            assert_eq!(
                output.matches("s=1,v=1,f=24,z=-1").count(),
                usize::from(shift > 0)
            );
            let (src, dst, edge) = if shift > 0 { (10, 7, 84) } else { (7, 10, 7) };
            assert!(output.contains(&format!("c=2,X=9,Y={src},w=60,h=77,")));
            assert!(output.contains(&format!("c=1,x=9,y={dst},w=60,h=77,")));
            assert!(output.contains(&format!("r=1,x=9,y={edge},")));
            assert!(output.contains("r=1,x=9,y=35,"));
            assert!(output.ends_with("\x1b[?2026l"));
            p.data.fill(255);
            assert!(scroll_strips(&p).is_none());
        }
        Ok(())
    }
}
