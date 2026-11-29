use anyhow::{Result, bail, ensure};
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use std::io::Write;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

mod motion;
pub const MAX: usize = 3840;
pub const LEGACY_MAX: usize = 2560;
const JPEG_FLAG: u32 = 1 << 27;
const SCROLL_FLAG: u32 = 1 << 31;
const ZSTD_FLAG: u32 = 1 << 30;
const TILE_FLAG: u32 = 1 << 29;
const SPATIAL_FLAG: u32 = 1 << 28;
const TILE_W: usize = 64;
const TILE_H: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}
impl Rect {
    pub fn tiles(self, tile_w: usize, tile_h: usize) -> impl Iterator<Item = Rect> {
        (0..self.h).step_by(tile_h).flat_map(move |y| {
            (0..self.w).step_by(tile_w).map(move |x| Rect {
                x: self.x + x,
                y: self.y + y,
                w: tile_w.min(self.w - x),
                h: tile_h.min(self.h - y),
            })
        })
    }

    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            w: (self.x + self.w).max(other.x + other.w) - x,
            h: (self.y + self.h).max(other.y + other.h) - y,
        }
    }

    pub fn inside(self, w: usize, h: usize) -> bool {
        self.w > 0
            && self.h > 0
            && self.x.checked_add(self.w).is_some_and(|v| v <= w)
            && self.y.checked_add(self.h).is_some_and(|v| v <= h)
    }
}
impl std::str::FromStr for Rect {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let v = s
            .split(',')
            .map(str::parse)
            .collect::<Result<Vec<usize>, _>>()?;
        let [x, y, w, h] = v[..] else {
            bail!("expected X,Y,W,H")
        };
        let r = Self { x, y, w, h };
        ensure!(r.inside(MAX, MAX), "crop outside supported dimensions");
        Ok(r)
    }
}
#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}
impl Frame {
    pub fn rect(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: self.w,
            h: self.h,
        }
    }
    fn row(&self, y: usize, x: usize, w: usize) -> &[u8] {
        let i = (y * self.w + x) * 3;
        &self.rgb[i..i + w * 3]
    }
    // PNG and Zstandard both take a packed image. A full-width band is
    // already contiguous; cropped tiles reuse the caller's packing buffer.
    pub fn region_pixels<'a>(&'a self, area: Rect, packed: &'a mut Vec<u8>) -> &'a [u8] {
        let bytes = area.w * area.h * 3;
        if area.w == self.w {
            let start = area.y * self.w * 3;
            return &self.rgb[start..start + bytes];
        }
        packed.clear();
        packed.reserve(bytes);
        for y in area.y..area.y + area.h {
            packed.extend_from_slice(self.row(y, area.x, area.w));
        }
        packed
    }
    pub fn crop(&self, r: Rect) -> Result<Self> {
        ensure!(
            r.inside(self.w, self.h),
            "pane lies outside the captured window"
        );
        let mut rgb = Vec::with_capacity(r.w * r.h * 3);
        for y in r.y..r.y + r.h {
            rgb.extend_from_slice(self.row(y, r.x, r.w))
        }
        Ok(Self {
            w: r.w,
            h: r.h,
            rgb,
        })
    }
    pub fn changed(&self, prev: &Self, view: Rect) -> Option<Rect> {
        if (self.w, self.h) != (prev.w, prev.h) {
            return Some(view);
        }
        let same_rows = |y, count| {
            let start = (y * self.w + view.x) * 3;
            let bytes = start..start + count * view.w * 3;
            self.rgb[bytes.clone()] == prev.rgb[bytes]
        };
        let (mut top, mut bottom) = (view.y, view.y + view.h);
        if view.w == self.w {
            // Whole-width rows are contiguous even when the view is vertically cropped.
            const ROWS: usize = 16;
            while bottom - top >= ROWS && same_rows(top, ROWS) {
                top += ROWS;
            }
            while bottom - top >= ROWS && same_rows(bottom - ROWS, ROWS) {
                bottom -= ROWS;
            }
        }
        while top < bottom && same_rows(top, 1) {
            top += 1;
        }
        if top == bottom {
            return None;
        }
        while bottom > top + 1 && same_rows(bottom - 1, 1) {
            bottom -= 1;
        }
        // Once changes reach both edges, the remaining interior rows cannot enlarge the box.
        const PIXELS: usize = 16;
        let (mut left, mut right) = (view.w, 0);
        for y in top..bottom {
            let a = self.row(y, view.x, view.w);
            let b = prev.row(y, view.x, view.w);
            if a[..left * 3] != b[..left * 3] {
                left = a
                    .chunks(3 * PIXELS)
                    .zip(b.chunks(3 * PIXELS))
                    .position(|(a, b)| a != b)
                    .unwrap()
                    * PIXELS;
            }
            if a[right * 3..] != b[right * 3..] {
                let found = a
                    .rchunks(3 * PIXELS)
                    .zip(b.rchunks(3 * PIXELS))
                    .position(|(a, b)| a != b)
                    .unwrap();
                right = view.w - found * PIXELS;
            }
            if left == 0 && right == view.w {
                break;
            }
        }
        Some(Rect {
            x: view.x + left,
            y: top,
            w: right - left,
            h: bottom - top,
        })
    }
    pub fn encode(&self, r: Rect) -> Result<Patch> {
        Encoder::new().patch(self, self.rect(), r, None, 0)
    }
    pub fn apply(&mut self, p: &Patch) -> Result<()> {
        let r = p.r;
        if (self.w, self.h) != (p.w, p.h) {
            ensure!(
                p.shift == 0
                    && p.tiles.is_none()
                    && r == Rect {
                        x: 0,
                        y: 0,
                        w: p.w,
                        h: p.h
                    },
                "missing initial full frame"
            );
            self.w = p.w;
            self.h = p.h;
            self.rgb.resize(p.w * p.h * 3, 0);
        }
        if p.jpeg {
            return motion::decode(p, self);
        }
        let bytes = r.w * r.h * 3;
        if let Some(filter) = p.tiles {
            return self.apply_tiles(p, filter);
        }
        if p.zstd && p.shift != 0 {
            return self.apply_copied_rows(p);
        }
        let inflate = |dest: &mut [u8]| -> Result<()> {
            if p.zstd {
                return decode_zstd(&p.data, dest);
            }
            let mut z = Decompress::new(true);
            let status = z.decompress(&p.data, dest, FlushDecompress::Finish)?;
            ensure!(
                status == Status::StreamEnd
                    && z.total_in() == p.data.len() as u64
                    && z.total_out() == bytes as u64,
                "invalid compressed pixels"
            );
            Ok(())
        };
        if r.w == self.w && p.shift == 0 {
            let start = r.y * self.w * 3;
            inflate(&mut self.rgb[start..start + bytes])?;
        } else {
            let mut scratch = vec![0; bytes];
            inflate(&mut scratch)?;
            if p.shift != 0 {
                // Read every reference from the previous canvas before changing any row.
                for (y, row) in scratch.chunks_exact_mut(r.w * 3).enumerate() {
                    if let Some(reference) = reference_row(y, r.h, p.shift) {
                        for (pixel, base) in row.iter_mut().zip(self.row(r.y + reference, r.x, r.w))
                        {
                            *pixel ^= base;
                        }
                    }
                }
            }
            for (row, src) in scratch.chunks_exact(r.w * 3).enumerate() {
                let start = ((r.y + row) * self.w + r.x) * 3;
                self.rgb[start..start + src.len()].copy_from_slice(src);
            }
        }
        Ok(())
    }

    fn apply_tiles(&mut self, p: &Patch, filter: TileFilter) -> Result<()> {
        let mask = tile_mask_len(p.r);
        ensure!(p.data.len() > mask, "missing tile data");
        let tiles: Vec<_> = p.changed_tiles().unwrap().collect();
        let bytes: usize = tiles.iter().map(|r| r.w * r.h * 3).sum();
        ensure!(bytes > 0, "empty tile update");
        let mut deltas = vec![0; bytes];
        decode_zstd(&p.data[mask..], &mut deltas)?;
        let mut offset = 0;
        if filter == TileFilter::Spatial {
            visit_subplanes(&tiles, self.w, |pixel, anchor| {
                let mut gbr: [u8; 3] = deltas[offset..offset + 3].try_into().unwrap();
                offset += 3;
                if pixel != anchor {
                    let base = green_differences(&self.rgb[anchor..]);
                    for i in 0..3 {
                        gbr[i] = gbr[i].wrapping_add(base[i]);
                    }
                }
                let [red, green, blue] = gbr;
                self.rgb[pixel..pixel + 3].copy_from_slice(&[
                    red.wrapping_add(green),
                    green,
                    blue.wrapping_add(green),
                ]);
            });
            return Ok(());
        }
        for tile in tiles {
            for y in tile.y..tile.y + tile.h {
                let start = (y * self.w + tile.x) * 3;
                let row = &mut self.rgb[start..start + tile.w * 3];
                for (out, &delta) in row.iter_mut().zip(&deltas[offset..]) {
                    *out = out.wrapping_add(delta);
                }
                offset += row.len();
            }
        }
        Ok(())
    }

    fn apply_copied_rows(&mut self, p: &Patch) -> Result<()> {
        let r = p.r;
        let mask_len = r.h.div_ceil(8);
        ensure!(p.data.len() > mask_len, "missing scroll data");
        let mut count = 0;
        for y in 0..r.h {
            if p.changed_scroll_row(y) {
                count += 1;
            } else {
                ensure!(
                    reference_row(y, r.h, p.shift).is_some(),
                    "missing exposed row"
                );
            }
        }
        let stride = r.w * 3;
        let mut literals = vec![0; count * stride];
        decode_zstd(&p.data[mask_len..], &mut literals)?;
        // Move rows in scroll order, preserving each source until its last use.
        let distance = usize::from(p.shift.unsigned_abs());
        if r.w == self.w {
            let source = r.y + if p.shift > 0 { distance } else { 0 };
            let dest = r.y + if p.shift < 0 { distance } else { 0 };
            self.rgb.copy_within(
                source * stride..(source + r.h - distance) * stride,
                dest * stride,
            );
        } else {
            for i in 0..r.h {
                let y = if p.shift > 0 { i } else { r.h - 1 - i };
                if !p.changed_scroll_row(y) {
                    let reference = reference_row(y, r.h, p.shift).unwrap();
                    let from = ((r.y + reference) * self.w + r.x) * 3;
                    let to = ((r.y + y) * self.w + r.x) * 3;
                    self.rgb.copy_within(from..from + stride, to);
                }
            }
        }
        let mut rows = literals.chunks_exact(stride);
        for y in 0..r.h {
            if p.changed_scroll_row(y) {
                let dest = ((r.y + y) * self.w + r.x) * 3;
                self.rgb[dest..dest + stride].copy_from_slice(rows.next().unwrap());
            }
        }
        Ok(())
    }
}

fn decode_zstd(data: &[u8], dest: &mut [u8]) -> Result<()> {
    // The one-shot decoder uses dest as its window. Only a single frame with
    // this exact content size is valid, including for sparse updates.
    ensure!(
        zstd::zstd_safe::get_frame_content_size(data).ok() == Some(Some(dest.len() as u64))
            && zstd::zstd_safe::find_frame_compressed_size(data) == Ok(data.len()),
        "invalid Zstandard frame"
    );
    ensure!(
        zstd::bulk::decompress_to_buffer(data, dest)? == dest.len(),
        "invalid Zstandard pixels"
    );
    Ok(())
}

fn tile_mask_len(r: Rect) -> usize {
    (r.w.div_ceil(TILE_W) * r.h.div_ceil(TILE_H)).div_ceil(8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TileFilter {
    Temporal,
    Spatial,
}

fn green_differences(rgb: &[u8]) -> [u8; 3] {
    [
        rgb[0].wrapping_sub(rgb[1]),
        rgb[1],
        rgb[2].wrapping_sub(rgb[1]),
    ]
}

// Visit the top-left pixels of every 2×2 block first. The other three planes
// can then reference these already decoded anchors, including at odd edges.
fn visit_subplanes(tiles: &[Rect], width: usize, mut visit: impl FnMut(usize, usize)) {
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        for tile in tiles {
            for y in (tile.y + dy..tile.y + tile.h).step_by(2) {
                for x in (tile.x + dx..tile.x + tile.w).step_by(2) {
                    let pixel = (y * width + x) * 3;
                    visit(pixel, pixel - (dy * width + dx) * 3);
                }
            }
        }
    }
}

fn prefer_spatial(tiles: &[Rect], frame: &Frame, old: &Frame) -> bool {
    let (mut temporal, mut spatial, mut changed, mut samples) = (0u64, 0u64, 0, 0);
    for tile in tiles {
        for y in (tile.y + 1..tile.y + tile.h).step_by(8) {
            for x in (tile.x + 1..tile.x + tile.w).step_by(16) {
                let i = (y * frame.w + x) * 3;
                let anchor = i - (frame.w + 1) * 3;
                let row = &frame.rgb[i..i + 3];
                changed += usize::from(row != &old.rgb[i..i + 3]);
                samples += 1;
                for (c, &value) in row.iter().enumerate() {
                    temporal += u64::from(value.abs_diff(old.rgb[i + c]));
                    spatial += u64::from(value.abs_diff(frame.rgb[anchor + c]));
                }
            }
        }
    }
    changed * 10 > samples && temporal * 2 > spatial * 3
}

fn temporally_correlated(frame: &Frame, previous: &Frame, r: Rect) -> bool {
    let mut similar = 0;
    let mut sampled = 0;
    for y in (r.y..r.y + r.h).step_by((r.h / 12).max(1)) {
        let row = frame.row(y, r.x, r.w);
        let old = previous.row(y, r.x, r.w);
        for x in (0..r.w).step_by((r.w / 23).max(1)) {
            let i = x * 3;
            similar += usize::from((0..3).all(|c| row[i + c].abs_diff(old[i + c]) <= 8));
            sampled += 1;
        }
    }
    similar * 2 > sampled
}

fn reference_row(row: usize, height: usize, shift: i16) -> Option<usize> {
    let reference = row.checked_add_signed(isize::from(shift))?;
    (reference < height).then_some(reference)
}

// Probe a few changed scanlines for a common vertical displacement. A poor match
// affects compression only. The residual contains every pixel that disagrees.
fn scroll_shift(frame: &Frame, previous: &Frame, r: Rect) -> i16 {
    if r.h < 32 || r.w * r.h < 65536 {
        return 0;
    }
    // Search from the middle out so an exposed band at either end cannot dominate.
    let mut probes = [(0, &[][..]); 9];
    let mut count = 0;
    for n in [5, 3, 7, 1, 9, 2, 8, 4, 6] {
        let y = n * r.h / 10 + n % 3;
        let line = frame.row(r.y + y, r.x, r.w);
        if line != previous.row(r.y + y, r.x, r.w) {
            probes[count] = (y, line);
            count += 1;
        }
    }
    let probes = &probes[..count];
    if count < 3 {
        return 0;
    }
    for &(y, line) in probes.iter().take(3) {
        // Bound the work for repeated blank lines. Every proposed shift still
        // has to match three quarters of the overlapping sample rows.
        let candidates = (1..=r.h as i16 / 2)
            .flat_map(|distance| [distance, -distance])
            .filter(|&shift| {
                reference_row(y, r.h, shift)
                    .is_some_and(|p| line == previous.row(r.y + p, r.x, r.w))
            })
            .take(4);
        for shift in candidates {
            let (mut matches, mut overlap) = (0, 0);
            for &(index, row) in probes {
                if let Some(p) = reference_row(index, r.h, shift) {
                    overlap += 1;
                    matches += usize::from(row == previous.row(r.y + p, r.x, r.w));
                }
            }
            if matches >= 3 && matches * 4 >= overlap * 3 {
                return shift;
            }
        }
    }
    0
}

// Large updates negotiate Zstandard. A scroll sends a row mask and replacement
// rows. Same-position updates send a tile mask with temporal or spatial prediction.
struct HdEncoder {
    compressor: zstd::bulk::Compressor<'static>,
    rows: Vec<u8>,
}

impl HdEncoder {
    fn encode(
        &mut self,
        frame: &Frame,
        area: Rect,
        previous: Option<&Frame>,
        patch: &mut Patch,
    ) -> Result<()> {
        patch.zstd = true;
        self.rows.clear();
        if let Some(old) = previous.filter(|_| patch.shift != 0) {
            patch.data.resize(area.h.div_ceil(8), 0);
            for y in 0..area.h {
                let row = frame.row(area.y + y, area.x, area.w);
                if reference_row(y, area.h, patch.shift)
                    .is_some_and(|reference| row == old.row(area.y + reference, area.x, area.w))
                {
                    continue;
                }
                patch.data[y / 8] |= 1 << (y % 8);
                self.rows.extend_from_slice(row);
            }
        } else if let Some(old) = previous.filter(|old| temporally_correlated(frame, old, area)) {
            patch.data.resize(tile_mask_len(area), 0);
            let mut changed = Vec::new();
            for (i, tile) in area.tiles(TILE_W, TILE_H).enumerate() {
                let lines = tile.y..tile.y + tile.h;
                if lines
                    .clone()
                    .all(|y| frame.row(y, tile.x, tile.w) == old.row(y, tile.x, tile.w))
                {
                    continue;
                }
                patch.data[i / 8] |= 1 << (i % 8);
                changed.push(tile);
            }
            if prefer_spatial(&changed, frame, old) {
                patch.tiles = Some(TileFilter::Spatial);
                visit_subplanes(&changed, frame.w, |pixel, anchor| {
                    let mut gbr = green_differences(&frame.rgb[pixel..]);
                    if pixel != anchor {
                        let base = green_differences(&frame.rgb[anchor..]);
                        for i in 0..3 {
                            gbr[i] = gbr[i].wrapping_sub(base[i]);
                        }
                    }
                    self.rows.extend_from_slice(&gbr);
                });
            } else {
                patch.tiles = Some(TileFilter::Temporal);
                for tile in changed {
                    for y in tile.y..tile.y + tile.h {
                        let row = frame.row(y, tile.x, tile.w);
                        let base = old.row(y, tile.x, tile.w);
                        self.rows
                            .extend(row.iter().zip(base).map(|(&a, &b)| a.wrapping_sub(b)));
                    }
                }
            }
        } else {
            patch.data = self
                .compressor
                .compress(frame.region_pixels(area, &mut self.rows))?;
            return Ok(());
        }
        patch
            .data
            .extend_from_slice(&self.compressor.compress(&self.rows)?);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Content {
    Auto,
    Video,
    Lossless,
}

pub struct Encoder {
    zlib: ZlibEncoder<Vec<u8>>,
    hd: Option<HdEncoder>,
    content: Content,
    pub needs_refresh: bool,
}
impl Encoder {
    pub fn new() -> Self {
        Self {
            zlib: ZlibEncoder::new(Vec::new(), Compression::fast()),
            hd: None,
            content: Content::Lossless,
            needs_refresh: false,
        }
    }

    pub fn with_zstd() -> Result<Self> {
        Ok(Self {
            hd: Some(HdEncoder {
                compressor: zstd::bulk::Compressor::new(1)?,
                rows: Vec::new(),
            }),
            ..Self::new()
        })
    }

    pub fn with_content(content: Content) -> Result<Self> {
        Ok(Self {
            content,
            ..Self::with_zstd()?
        })
    }

    pub fn refresh(&mut self, frame: &Frame, view: Rect) -> Result<Patch> {
        self.needs_refresh = false;
        self.patch(frame, view, view, None, 0)
    }

    pub fn update(
        &mut self,
        frame: &Frame,
        previous: &Frame,
        view: Rect,
        allow_scroll: bool,
    ) -> Result<Option<Patch>> {
        ensure!(
            view.inside(frame.w, frame.h),
            "pane lies outside the captured window"
        );
        let Some(area) = frame.changed(previous, view) else {
            return Ok(None);
        };
        let previous = (frame.rect() == previous.rect()).then_some(previous);
        let shift = previous
            .filter(|_| allow_scroll && self.content != Content::Video)
            .map_or(0, |old| scroll_shift(frame, old, area));
        let video = match self.content {
            Content::Lossless => false,
            Content::Video => true,
            Content::Auto => {
                shift == 0
                    && area.w * area.h >= 65536
                    && area.w * area.h * 2 >= view.w * view.h
                    && motion::photographic_change(frame, previous, area, self.needs_refresh)
            }
        };
        if video {
            let patch = motion::encode(frame, view)?;
            self.needs_refresh = true;
            return Ok(Some(patch));
        }
        // A lossless delta must never use a lossy frame as its reference.
        if self.needs_refresh {
            return self.refresh(frame, view).map(Some);
        }
        self.patch(frame, view, area, previous, shift).map(Some)
    }

    fn patch(
        &mut self,
        frame: &Frame,
        view: Rect,
        area: Rect,
        previous: Option<&Frame>,
        shift: i16,
    ) -> Result<Patch> {
        let mut patch = Patch {
            w: view.w,
            h: view.h,
            r: Rect {
                x: area.x - view.x,
                y: area.y - view.y,
                ..area
            },
            shift,
            jpeg: false,
            zstd: false,
            tiles: None,
            data: Vec::new(),
        };
        if let Some(hd) = &mut self.hd
            && area.w * area.h * 3 >= 32768
        {
            hd.encode(frame, area, previous, &mut patch)?;
            return Ok(patch);
        }
        if let Some(previous) = previous.filter(|_| shift != 0) {
            let mut delta = vec![0; area.w * 3];
            for y in 0..area.h {
                let row = frame.row(area.y + y, area.x, area.w);
                if let Some(reference) = reference_row(y, area.h, shift) {
                    let base = previous.row(area.y + reference, area.x, area.w);
                    for ((out, &a), &b) in delta.iter_mut().zip(row).zip(base) {
                        *out = a ^ b;
                    }
                    self.zlib.write_all(&delta)?;
                } else {
                    self.zlib.write_all(row)?;
                }
            }
        } else if area.w == frame.w {
            let start = area.y * frame.w * 3;
            self.zlib
                .write_all(&frame.rgb[start..start + area.w * area.h * 3])?;
        } else {
            for y in area.y..area.y + area.h {
                self.zlib.write_all(frame.row(y, area.x, area.w))?;
            }
        }
        patch.data = self.zlib.reset(Vec::new())?;
        // Some deflate implementations expand noisy HD frames beyond the legacy
        // receiver's size limit. Stored deflate blocks have bounded overhead.
        if patch.data.len() > area.w * area.h * 3 + 65536 {
            let mut stored = ZlibEncoder::new(Vec::new(), Compression::none());
            for y in area.y..area.y + area.h {
                stored.write_all(frame.row(y, area.x, area.w))?;
            }
            patch.data = stored.finish()?;
            patch.shift = 0;
        }
        Ok(patch)
    }
}
#[derive(Debug)]
pub struct Patch {
    pub w: usize,
    pub h: usize,
    pub r: Rect,
    pub shift: i16,
    pub zstd: bool,
    pub jpeg: bool,
    tiles: Option<TileFilter>,
    pub data: Vec<u8>,
}
impl Patch {
    pub fn motion_image(&self) -> Option<&[u8]> {
        motion::image(self)
    }

    pub fn changed_tiles(&self) -> Option<impl Iterator<Item = Rect> + '_> {
        self.tiles.map(|_| {
            self.r
                .tiles(TILE_W, TILE_H)
                .enumerate()
                .filter_map(move |(i, r)| (self.data[i / 8] & (1 << (i % 8)) != 0).then_some(r))
        })
    }

    pub fn changed_scroll_row(&self, row: usize) -> bool {
        self.data[row / 8] & (1 << (row % 8)) != 0
    }

    pub async fn send(&self, out: &mut (impl AsyncWrite + Unpin)) -> Result<()> {
        let mut head = [0; 18];
        let mut flags = if self.shift == 0 { 0 } else { SCROLL_FLAG };
        if self.jpeg {
            flags |= JPEG_FLAG;
        }
        if self.zstd {
            flags |= ZSTD_FLAG;
        }
        if self.tiles.is_some() {
            flags |= TILE_FLAG;
        }
        if self.tiles == Some(TileFilter::Spatial) {
            flags |= SPATIAL_FLAG;
        }
        head[..4].copy_from_slice(&(self.data.len() as u32 | flags).to_be_bytes());
        for (pair, v) in head[4..]
            .chunks_exact_mut(2)
            .zip([self.w, self.h, self.r.x, self.r.y, self.r.w, self.r.h])
        {
            pair.copy_from_slice(&(v as u16).to_be_bytes())
        }
        if self.shift != 0 {
            head[16..].copy_from_slice(&self.shift.to_be_bytes());
        }
        let n = if self.shift == 0 { 16 } else { 18 };
        crate::stream::write_bytes(out, &head[..n]).await?;
        crate::stream::write_bytes(out, &self.data).await?;
        tokio::time::timeout(crate::stream::TIMEOUT, out.flush()).await??;
        Ok(())
    }
    pub async fn read(input: &mut (impl AsyncRead + Unpin), uhd: bool) -> Result<Option<Self>> {
        let mut prefix = [0; 4];
        crate::stream::read_bytes(input, &mut prefix).await?;
        let header = u32::from_be_bytes(prefix);
        if header == 0 {
            return Ok(None);
        }
        let jpeg = header & JPEG_FLAG != 0;
        let limit = if uhd { MAX } else { LEGACY_MAX };
        ensure!(
            !jpeg || uhd && header & (SCROLL_FLAG | ZSTD_FLAG | TILE_FLAG | SPATIAL_FLAG) == 0,
            "invalid motion frame flags"
        );
        let zstd = header & ZSTD_FLAG != 0;
        let tiles = header & TILE_FLAG != 0;
        let spatial = header & SPATIAL_FLAG != 0;
        ensure!(!spatial || tiles, "invalid spatial filter");
        ensure!(
            !tiles || zstd && header & SCROLL_FLAG == 0,
            "invalid tile flags"
        );
        let n =
            (header & !(SCROLL_FLAG | ZSTD_FLAG | TILE_FLAG | SPATIAL_FLAG | JPEG_FLAG)) as usize;
        ensure!(n > 0 && n <= limit * limit * 4, "invalid frame size");
        let mut head = [0; 12];
        crate::stream::read_bytes(input, &mut head).await?;
        let [w, h, x, y, rw, rh] =
            std::array::from_fn(|i| u16::from_be_bytes([head[2 * i], head[2 * i + 1]]) as usize);
        let r = Rect { x, y, w: rw, h: rh };
        ensure!(
            w <= limit && h <= limit && r.inside(w, h) && (!jpeg || (rw, rh) == (w, h)),
            "invalid frame geometry"
        );
        let bytes = rw * rh * 3;
        let bound = if zstd {
            zstd::zstd_safe::compress_bound(bytes) + tile_mask_len(r).max(rh.div_ceil(8))
        } else {
            // Older senders can use nine-bit fixed Huffman literals for noisy RGB.
            bytes + bytes.div_ceil(8) + 65536
        };
        ensure!(n <= bound, "frame exceeds compressed size limit");
        let shift = if header & SCROLL_FLAG != 0 {
            let mut bytes = [0; 2];
            crate::stream::read_bytes(input, &mut bytes).await?;
            let shift = i16::from_be_bytes(bytes);
            ensure!(
                shift != 0 && usize::from(shift.unsigned_abs()) < rh,
                "invalid scroll displacement"
            );
            shift
        } else {
            0
        };
        let mut data = vec![0; n];
        crate::stream::read_bytes(input, &mut data).await?;
        Ok(Some(Self {
            w,
            h,
            r,
            shift,
            jpeg,
            zstd,
            tiles: tiles.then_some(if spatial {
                TileFilter::Spatial
            } else {
                TileFilter::Temporal
            }),
            data,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(w: usize, h: usize) -> Frame {
        let mut seed = 17u32;
        let rgb = (0..w * h * 3)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed >> 24) as u8
            })
            .collect();
        Frame { w, h, rgb }
    }
    async fn round_trip(p: &Patch) -> Result<Patch> {
        let mut wire = Vec::new();
        p.send(&mut wire).await?;
        Ok(Patch::read(&mut wire.as_slice(), true).await?.unwrap())
    }

    #[tokio::test]
    async fn motion_strips_form_one_jpeg_and_lossless_updates_restore_every_pixel() -> Result<()> {
        let f = Frame {
            w: 521,
            h: 409,
            rgb: (0..521 * 409)
                .flat_map(|i| {
                    let v = (i % 521 + i / 521) as u8;
                    [v, v.wrapping_mul(3), v.wrapping_add(67)]
                })
                .collect(),
        };
        let view: Rect = "9,8,501,385".parse()?;
        let pane = f.crop(view)?;
        let mut encoder = Encoder::with_content(Content::Auto)?;
        let first = encoder.update(&f, &Frame::default(), view, true)?.unwrap();
        assert!(first.jpeg && encoder.needs_refresh);
        let mut wire = Vec::new();
        first.send(&mut wire).await?;
        assert!(Patch::read(&mut wire.as_slice(), false).await.is_err());
        let mut patch = round_trip(&first).await?;
        let mut canvas = Frame::default();
        canvas.apply(&patch)?;
        let independent =
            turbojpeg::decompress(patch.motion_image().unwrap(), turbojpeg::PixelFormat::RGB)?;
        assert_eq!((independent.width, independent.height), (pane.w, pane.h));
        assert_eq!(canvas.rgb, independent.pixels);
        assert_ne!(canvas.rgb, pane.rgb);
        let mut text = f.clone();
        text.rgb[(20 * f.w + 15) * 3] ^= 127;
        let edit = encoder.update(&text, &f, view, true)?.unwrap();
        assert_eq!(edit.r, pane.rect());
        canvas.apply(&edit)?;
        assert!(!encoder.needs_refresh && canvas.rgb == text.crop(view)?.rgb);
        patch.data[..4].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(canvas.apply(&patch).is_err());
        Ok(())
    }

    #[test]
    fn large_scroll_transmits_only_the_new_band() -> Result<()> {
        let original = noise(641, 401);
        let stride = original.w * 3;
        let distance = 128;
        let mut encoder = Encoder::with_zstd()?;
        for shift in [distance as i16, -(distance as i16)] {
            let mut frame = original.clone();
            let offset = distance * stride;
            let end = frame.rgb.len() - offset;
            if shift > 0 {
                frame.rgb.copy_within(offset.., 0);
                frame.rgb[end..].fill(0);
            } else {
                frame.rgb.copy_within(..end, offset);
                frame.rgb[..offset].fill(0);
            }
            let patch = encoder
                .update(&frame, &original, frame.rect(), true)?
                .unwrap();
            assert_eq!(patch.shift, shift);
            assert!(patch.data.len() < 256);
            let mut decoded = original.clone();
            decoded.apply(&patch)?;
            assert_eq!(decoded.rgb, frame.rgb);
        }
        Ok(())
    }

    #[tokio::test]
    async fn hd_tiles_and_scroll_rows_round_trip_inside_a_pane() -> Result<()> {
        let original = noise(517, 263);
        let pane: Rect = "11,13,501,243".parse()?;
        let mut enc = Encoder::with_zstd()?;
        let mut restored = Frame::default();
        let first = enc.update(&original, &restored, pane, true)?.unwrap();
        assert!(first.zstd && first.tiles.is_none() && first.shift == 0);
        restored.apply(&round_trip(&first).await?)?;
        assert_eq!(restored.rgb, original.crop(pane)?.rgb);

        for shift in [-9_i16, 17] {
            let mut next = original.clone();
            let rotate = isize::from(shift).rem_euclid(next.h as isize) as usize * next.w * 3;
            next.rgb.rotate_left(rotate);
            next.rgb[(111 * next.w + 18) * 3] ^= 91;
            let scroll = round_trip(&enc.update(&next, &original, pane, true)?.unwrap()).await?;
            assert_eq!(scroll.shift, shift);
            assert!(scroll.zstd && scroll.tiles.is_none());
            let mut canvas = restored.clone();
            canvas.apply(&scroll)?;
            assert_eq!(canvas.rgb, next.crop(pane)?.rgb);
            let edge = if shift > 0 { scroll.r.h - 1 } else { 0 };
            let mut bad = scroll;
            bad.data[edge / 8] &= !(1 << (edge % 8));
            assert!(restored.apply(&bad).is_err());
        }

        let mut next = original.clone();
        for (x, y) in [(11, 13), (511, 255), (261, 141)] {
            next.rgb[(y * next.w + x) * 3 + 1] ^= 71;
        }
        let mut tiles = round_trip(&enc.update(&next, &original, pane, true)?.unwrap()).await?;
        assert!(tiles.zstd && tiles.tiles == Some(TileFilter::Temporal) && tiles.shift == 0);
        assert_eq!(tiles.changed_tiles().unwrap().count(), 3);
        assert!(Frame::default().apply(&tiles).is_err());
        restored.apply(&tiles)?;
        assert_eq!(restored.rgb, next.crop(pane)?.rgb);
        tiles.data.push(0);
        assert!(restored.apply(&tiles).is_err());
        tiles.data.truncate(1);
        assert!(restored.apply(&tiles).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn spatial_tiles_restore_odd_edges_and_color_wraparound() -> Result<()> {
        let pane: Rect = "5,7,315,195".parse()?;
        let original = Frame {
            w: 341,
            h: 217,
            rgb: vec![17; 341 * 217 * 3],
        };
        let mut next = original.clone();
        for y in 0..pane.h {
            for x in 0..pane.w {
                if (x / 2 + y / 2) % 3 == 0 {
                    let start = ((pane.y + y) * next.w + pane.x + x) * 3;
                    let color = [
                        (x / 2 + 200) as u8,
                        (y / 2 + 182) as u8,
                        (x / 2 + y / 2) as u8,
                    ];
                    next.rgb[start..start + 3].copy_from_slice(&color);
                }
            }
        }
        let mut enc = Encoder::with_zstd()?;
        let p = round_trip(&enc.update(&next, &original, pane, true)?.unwrap()).await?;
        assert_eq!(p.tiles, Some(TileFilter::Spatial));
        let mut canvas = original.crop(pane)?;
        canvas.apply(&p)?;
        assert_eq!(canvas.rgb, next.crop(pane)?.rgb);
        Ok(())
    }

    #[tokio::test]
    async fn noisy_hd_frames_fit_the_legacy_and_current_wire_limits() -> Result<()> {
        let f = noise(1280, 720);
        for mut encoder in [Encoder::new(), Encoder::with_zstd()?] {
            let p = encoder
                .update(&f, &Frame::default(), f.rect(), true)?
                .unwrap();
            assert!(p.data.len() <= f.rgb.len() + 65536);
            let mut decoded = Frame::default();
            decoded.apply(&round_trip(&p).await?)?;
            assert_eq!(decoded.rgb, f.rgb);
        }
        Ok(())
    }
}
