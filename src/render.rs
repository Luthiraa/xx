mod blocks;
mod sample;
pub(crate) use sample::resize;
mod sixel;

use crate::pixels::{Frame, Patch, Rect};
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use clap::ValueEnum;
use rayon::prelude::*;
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
fn windows_terminal() -> bool {
    env::var_os("WT_SESSION").is_some()
        && env::var_os("TMUX").is_none()
        && env::var_os("STY").is_none()
        && env::var_os("KITTY_WINDOW_ID").is_none()
        && !matches!(
            env::var("TERM_PROGRAM").as_deref(),
            Ok("vscode" | "WezTerm" | "iTerm.app" | "Apple_Terminal" | "ghostty" | "mintty")
        )
}
impl Mode {
    fn detect(self) -> Self {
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
        if windows_terminal() || term.contains("sixel") || term == "mlterm" {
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
    kitty_scaled: bool,
    kitty_remote: bool,
    scratch_frame: bool,
    windows_sixel: bool,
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
            kitty_scaled: false,
            kitty_remote: ["SSH_CONNECTION", "SSH_TTY", "TMUX", "STY"]
                .iter()
                .any(|k| env::var_os(k).is_some()),
            windows_sixel: windows_terminal(),
        }
    }
    pub fn window_size(&self, mut s: WindowSize) -> WindowSize {
        if self.mode == Mode::Sixel && self.windows_sixel {
            // Windows Terminal's SIXEL grid is independent of font size and DPI.
            // Win32 reports text dimensions only, including through ConPTY.
            s.pixel_width = s.cols.checked_mul(10);
            s.pixel_height = s.rows.checked_mul(20);
        }
        s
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
        region: Option<Rect>,
    ) -> Result<bool> {
        self.draw_damage(out, size, f, region, None)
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
                let (cw, ch) = cell(size);
                let w = (b.w * cw).min(f.w);
                let h = (b.h * ch).min(f.h);
                let moving = patch.is_some_and(|p| p.jpeg);
                let scaled = moving && (w, h) != (f.w, f.h);
                let replace = resized || scaled != self.kitty_scaled;
                self.kitty_scaled = scaled;
                if replace {
                    self.scratch_frame = false;
                    move_to(&mut self.buf, 0, 0)?;
                }
                let scroll =
                    patch.filter(|p| self.kitty_compose && !replace && p.zstd && p.shift != 0);
                let corrections;
                let repaint = if let Some(p) = scroll
                    && let Some(strips) = scroll_strips(p)
                {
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
                    corrections = strips;
                    corrections.as_slice()
                } else if replace {
                    corrections = vec![f.rect()];
                    corrections.as_slice()
                } else {
                    regions
                };
                for &region in repaint {
                    if moving {
                        let view = Rect { x: 0, y: 0, w, h };
                        let reduced;
                        let image = if scaled {
                            reduced = sample::resize(f, w, h, view);
                            &reduced
                        } else {
                            f
                        };
                        let compressed;
                        let pixels = if self.kitty_remote {
                            compressed = image.encode(view)?;
                            &compressed.data
                        } else {
                            &image.rgb
                        };
                        kitty_image(&mut self.buf, b, replace, view, pixels, self.kitty_remote)?;
                        continue;
                    }
                    let reencoded;
                    let pixels = match patch {
                        Some(p) if !p.zstd && !p.jpeg && p.shift == 0 && p.r == region => &p.data,
                        _ => {
                            reencoded = f.encode(region)?;
                            &reencoded.data
                        }
                    };
                    kitty_image(&mut self.buf, b, replace, region, pixels, true)?;
                }
                self.buf.extend_from_slice(b"\x1b[?2026l");
            }
            Mode::Iterm => {
                if let Some(data) = patch.and_then(Patch::motion_image) {
                    move_to(&mut self.buf, 0, 0)?;
                    let (cw, ch) = cell(size);
                    let (w, h) = (b.w * cw, b.h * ch);
                    // A small terminal would decode the full UHD image again just to shrink it.
                    // Keep the full canvas for zoom, and pass through 1:1 motion untouched.
                    if size.pixel_width.is_some_and(|v| v > 0)
                        && size.pixel_height.is_some_and(|v| v > 0)
                        && w * 2 <= f.w
                        && h * 2 <= f.h
                    {
                        let fitted = sample::resize(f, w, h, Rect { x: 0, y: 0, w, h });
                        let jpeg = turbojpeg::compress(
                            turbojpeg::Image {
                                pixels: &fitted.rgb[..],
                                width: w,
                                height: h,
                                pitch: w * 3,
                                format: turbojpeg::PixelFormat::RGB,
                            },
                            95,
                            turbojpeg::Subsamp::None,
                        )?;
                        inline_image(&mut self.buf, b.w, b.h, &jpeg)?;
                    } else {
                        inline_image(&mut self.buf, b.w, b.h, data)?;
                    }
                } else {
                    iterm(&mut self.buf, f, b, changed)?;
                }
            }
            Mode::Sixel => {
                let (cw, ch) = cell(size);
                let known_cells = size.pixel_width.map(usize::from)
                    == Some(usize::from(size.cols) * cw)
                    && size.pixel_height.map(usize::from) == Some(usize::from(size.rows) * ch)
                    && size.cols > 0
                    && size.rows > 0;
                let full = f.rect();
                let mut repaint = if known_cells {
                    regions
                } else {
                    std::slice::from_ref(&full)
                };
                let scroll = patch.filter(|p| {
                    self.windows_sixel && known_cells && !resized && p.zstd && p.shift != 0
                });
                let strips;
                if let Some((copy, corrections)) = scroll.and_then(|p| sixel_copy(b, f, p)) {
                    self.buf.extend_from_slice(copy.as_bytes());
                    strips = corrections;
                    repaint = &strips;
                }
                for &region in repaint {
                    let cells = dirty_cells(b, f, region);
                    // Windows Terminal commits each raster as RGB. Local palettes
                    // keep one region's gradients from exhausting another's colors.
                    let (tw, th) = if self.windows_sixel && known_cells {
                        (48, 12)
                    } else {
                        (cells.w, cells.h)
                    };
                    let draw = |out: &mut Vec<u8>, tile: Rect| -> std::io::Result<()> {
                        move_to(out, tile.x, tile.y)?;
                        let area = Rect {
                            x: tile.x * cw,
                            y: tile.y * ch,
                            w: tile.w * cw,
                            h: tile.h * ch,
                        };
                        sixel::draw(out, f, b.w * cw, b.h * ch, area)
                    };
                    if (cells.w > tw || cells.h > th) && cells.w * cw * cells.h * ch >= 160_000 {
                        let tiles: Vec<_> = cells.tiles(tw, th).collect();
                        let rasters: Result<Vec<_>> = tiles
                            .par_iter()
                            .map(|&tile| {
                                let mut buf = Vec::new();
                                draw(&mut buf, tile)?;
                                Ok(buf)
                            })
                            .collect();
                        for raster in rasters? {
                            self.buf.extend_from_slice(&raster);
                        }
                    } else {
                        for tile in cells.tiles(tw, th) {
                            draw(&mut self.buf, tile)?;
                        }
                    }
                }
            }
            Mode::Blocks | Mode::Auto => {
                for &region in regions {
                    let cells = dirty_cells(b, f, region);
                    blocks::draw(&mut self.buf, f, b, cells)?;
                }
                self.buf.extend_from_slice(RESET.as_bytes())
            }
        }
        out.write_all(&self.buf)?;
        Ok(resized)
    }
}

fn inline_image(out: &mut Vec<u8>, w: usize, h: usize, image: &[u8]) -> Result<()> {
    write!(
        out,
        "\x1b]1337;File=inline=1;width={w};height={h};size={};preserveAspectRatio=0:",
        image.len()
    )?;
    let start = out.len();
    out.resize(start + image.len().div_ceil(3) * 4, 0);
    STANDARD.encode_slice(image, &mut out[start..])?;
    out.push(7);
    Ok(())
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
    let mut image = Vec::new();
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
            let data = f.region_pixels(area, &mut rgb);
            write!(out, "\x1b[{};{}H", b.y + y + 1, b.x + x + 1)?;
            image.clear();
            let mut png = png::Encoder::new(&mut image, area.w as u32, area.h as u32);
            png.set_color(png::ColorType::Rgb);
            png.set_depth(png::BitDepth::Eight);
            png.set_compression(png::Compression::Fastest);
            let mut writer = png.write_header()?;
            writer.write_image_data(data)?;
            writer.finish()?;
            inline_image(out, w, h, &image)?;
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

// Windows Terminal copies the SIXEL image data along with cells in DECCRA.
// Fractional cell moves must be rasterized to preserve the original sampling.
fn sixel_copy(b: Rect, f: &Frame, p: &Patch) -> Option<(String, Vec<Rect>)> {
    let r = p.r;
    let dist = usize::from(p.shift.unsigned_abs());
    if !(dist * b.h).is_multiple_of(f.h) || dist >= r.h {
        return None;
    }
    let mut corrections = scroll_strips(p)?;
    // The copy includes whole cells around the changed bounds. Restore any
    // stationary pixels inside those border cells from the decoded frame.
    for (aligned, edge) in [
        ((r.x * b.w).is_multiple_of(f.w), Rect { w: 1, ..r }),
        (
            ((r.x + r.w) * b.w).is_multiple_of(f.w),
            Rect {
                x: r.x + r.w - 1,
                w: 1,
                ..r
            },
        ),
        ((r.y * b.h).is_multiple_of(f.h), Rect { h: 1, ..r }),
        (
            ((r.y + r.h) * b.h).is_multiple_of(f.h),
            Rect {
                y: r.y + r.h - 1,
                h: 1,
                ..r
            },
        ),
    ] {
        if !aligned {
            corrections.push(edge);
        }
    }
    let cells = dirty_cells(b, f, r);
    let top = b.y + cells.y + 1;
    let left = b.x + cells.x + 1;
    let right = left + cells.w - 1;
    let shift = dist * b.h / f.h;
    let src = if p.shift > 0 { top + shift } else { top };
    let dst = if p.shift > 0 { top } else { top + shift };
    let bottom = src + cells.h - shift - 1;
    Some((
        format!("\x1b[{src};{left};{bottom};{right};0;{dst};{left};0$v"),
        corrections,
    ))
}

fn kitty_image(
    out: &mut Vec<u8>,
    bounds: Rect,
    root: bool,
    r: Rect,
    pixels: &[u8],
    compressed: bool,
) -> Result<()> {
    let mut cmd = if root {
        format!("a=T,i={ID},p=1,c={},r={},C=1", bounds.w, bounds.h)
    } else {
        format!("a=f,i={ID},r=1,x={},y={}", r.x, r.y)
    };
    let compression = if compressed { ",o=z" } else { "" };
    cmd += &format!(",f=24{compression},s={},v={},", r.w, r.h);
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
                renderer.draw_region(&mut output, s, &f, Some(change))?;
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
                    let (rows, command) = command.split_once(";size=").unwrap();
                    let (size, data) = command.split_once(";preserveAspectRatio=0:").unwrap();
                    let data = STANDARD.decode(data.strip_suffix('\x07').unwrap())?;
                    assert_eq!(data.len(), size.parse::<usize>()?);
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
    fn windows_sixel_places_independently_colored_tiles_on_cell_boundaries() -> Result<()> {
        let mut renderer = Renderer::new(Mode::Sixel);
        renderer.windows_sixel = true;
        let size = renderer.window_size(WindowSize {
            cols: 80,
            rows: 26,
            pixel_width: None,
            pixel_height: None,
        });
        let f = Frame {
            w: 800,
            h: 480,
            rgb: (0..800 * 480)
                .flat_map(|i| match (i % 800 < 480, i / 800 < 240) {
                    (true, true) => [255, 0, 0],
                    (false, true) => [0, 255, 0],
                    (true, false) => [0, 0, 255],
                    (false, false) => [255; 3],
                })
                .collect(),
        };
        let mut out = Vec::new();
        renderer.draw(&mut out, size, &f, None)?;
        let s = std::str::from_utf8(&out)?;
        for (row, col, w, color) in [
            (2, 1, 480, "100;0;0"),
            (2, 49, 320, "0;100;0"),
            (14, 1, 480, "0;0;100"),
            (14, 49, 320, "100;100;100"),
        ] {
            assert!(s.contains(&format!(
                "\x1b[{row};{col}H\x1bP0;1;0q\"1;1;{w};240#0;2;{color}#0!{w}~"
            )));
        }
        assert_eq!(s.matches("\x1bP").count(), 4);
        Ok(())
    }

    #[test]
    fn windows_sixel_uses_virtual_cells_and_restores_scroll_edges() -> Result<()> {
        let mut renderer = Renderer::new(Mode::Sixel);
        renderer.windows_sixel = true;
        let size = renderer.window_size(WindowSize {
            cols: 8,
            rows: 12,
            pixel_width: None,
            pixel_height: None,
        });
        assert_eq!((size.pixel_width, size.pixel_height), (Some(80), Some(240)));
        let f = Frame {
            w: 80,
            h: 200,
            rgb: vec![0; 80 * 200 * 3],
        };
        let area = Rect {
            x: 2,
            y: 3,
            w: 74,
            h: 191,
        };
        let mut p = f.encode(area)?;
        p.zstd = true;
        renderer.draw(&mut std::io::sink(), size, &f, None)?;
        for shift in [20i16, -20] {
            p.shift = shift;
            p.data = vec![0; area.h.div_ceil(8)];
            let exposed = if shift > 0 { 171..191 } else { 0..20 };
            for y in exposed {
                p.data[y / 8] |= 1 << (y % 8);
            }
            let mut out = Vec::new();
            renderer.draw(&mut out, size, &f, Some(&p))?;
            let s = std::str::from_utf8(&out)?;
            let cmd = if shift > 0 {
                "\x1b[3;1;11;8;0;2;1;0$v"
            } else {
                "\x1b[2;1;10;8;0;3;1;0$v"
            };
            assert!(s.starts_with(cmd));
            for edge in [
                "\x1b[2;1H\x1bP0;1;0q\"1;1;10;200",
                "\x1b[2;8H\x1bP0;1;0q\"1;1;10;200",
                "\x1b[2;1H\x1bP0;1;0q\"1;1;80;20",
                "\x1b[11;1H\x1bP0;1;0q\"1;1;80;20",
            ] {
                assert!(s.contains(edge));
            }
        }
        p.shift = 1;
        let mut out = Vec::new();
        renderer.draw(&mut out, size, &f, Some(&p))?;
        assert!(!out.windows(2).any(|w| w == b"$v"));
        assert!(std::str::from_utf8(&out)?.contains("q\"1;1;80;200"));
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
