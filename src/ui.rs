use crate::{
    peer::Invite,
    pixels::{Frame, Rect},
    render::{CLEAR, MINT, Mode, RESET, Renderer, cell, viewport},
};
use anyhow::{Context, Result, bail};
use std::{io::Write, time::Duration};
use termina::{
    Event, PlatformTerminal, Terminal, WindowSize,
    event::{KeyCode, KeyEventKind, Modifiers, MouseButton, MouseEventKind},
};
use tokio::sync::mpsc;
use unicode_width::UnicodeWidthChar;

fn fit_line(text: &str, columns: usize) -> &str {
    let mut used = 0;
    for (i, c) in text.char_indices() {
        let width = c.width().unwrap_or(0);
        if used + width > columns {
            return &text[..i];
        }
        used += width;
    }
    text
}

pub struct Ui {
    term: PlatformTerminal,
    pub renderer: Renderer,
    zoom: Option<Zoom>,
}
pub struct Input(mpsc::Receiver<Event>);
const RESTORE: &str =
    "\x1b[?2026l\x1b[?1000l\x1b[?1002l\x1b[?1006l\x1b[?2004l\x1b[0m\x1b[?25h\x1b[?1049l";
#[derive(Debug)]
pub struct Quit;
impl std::fmt::Display for Quit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session closed")
    }
}
impl std::error::Error for Quit {}
impl Drop for Ui {
    fn drop(&mut self) {
        let _ = self.renderer.clear(&mut self.term);
        let _ = write!(self.term, "{RESTORE}");
        let _ = self.term.flush();
        let _ = self.term.enter_cooked_mode();
    }
}
impl Ui {
    pub fn open(mode: Mode) -> Result<(Self, Input)> {
        let mut term = PlatformTerminal::new().context("open xx in an interactive terminal")?;
        term.enter_raw_mode()?;
        let mut ui = Self {
            term,
            renderer: Renderer::new(mode),
            zoom: None,
        };
        ui.term.set_panic_hook(|out| {
            let _ = out.write_all(RESTORE.as_bytes());
        });
        write!(ui.term, "\x1b[?1049h\x1b[?25l\x1b[?2004h{CLEAR}")?;
        ui.term.flush()?;
        let reader = ui.term.event_reader();
        let (tx, rx) = mpsc::channel(64);
        std::thread::spawn(move || {
            while let Ok(e) = reader.read(|_| true) {
                if tx.blocking_send(e).is_err() {
                    break;
                }
            }
        });
        Ok((ui, Input(rx)))
    }
    pub(crate) fn size(&self) -> Result<WindowSize> {
        let mut s = self.term.get_dimensions()?;
        if s.cols == 0 {
            s.cols = 80
        }
        if s.rows == 0 {
            s.rows = 24
        }
        Ok(self.renderer.window_size(s))
    }
    pub fn page(&mut self, title: &str, body: &str) -> Result<()> {
        write!(
            self.term,
            "{CLEAR}\r\n  {MINT}xx{RESET}   {title}\r\n\r\n{body}"
        )?;
        self.term.flush()?;
        Ok(())
    }
    pub fn clear_view(&mut self) -> Result<()> {
        if let Some(zoom) = &mut self.zoom {
            zoom.shown = None;
        }
        self.renderer.clear(&mut self.term)?;
        write!(self.term, "\x1b[?25l")?;
        self.term.flush()?;
        Ok(())
    }

    pub fn session_panel(&mut self, lines: &[String], title: &str, footer: &str) -> Result<()> {
        let s = self.size()?;
        write!(self.term, "\x1b[?25l{CLEAR}")?;
        for (row, line) in lines
            .iter()
            .take(s.rows.saturating_sub(2).into())
            .enumerate()
        {
            let line = fit_line(line, usize::from(s.cols.saturating_sub(1)));
            write!(self.term, "\x1b[{};1H{line}", row + 2)?;
        }
        self.bar(s, title, footer)?;
        self.term.flush()?;
        Ok(())
    }

    pub fn chat_panel(
        &mut self,
        lines: &[(&str, &str)],
        title: &str,
        footer: &str,
        draft: &str,
    ) -> Result<()> {
        let s = self.size()?;
        write!(self.term, "\x1b[?25l{CLEAR}")?;
        let cols = usize::from(s.cols.saturating_sub(1));
        if lines.is_empty() && s.rows >= 4 {
            let hint = fit_line("  Connected. Type a message below.", cols);
            write!(self.term, "\x1b[2;1H\x1b[2m{hint}{RESET}")?;
        }
        let start = usize::from(s.rows.saturating_sub(1)).saturating_sub(lines.len());
        for (row, &(who, text)) in lines.iter().enumerate() {
            let line = format!("{who:>4}  {text}");
            let color = if who == "Peer" || who == "Demo" {
                "\x1b[38;2;140;208;255m"
            } else {
                ""
            };
            write!(
                self.term,
                "\x1b[{};1H{color}{}{RESET}",
                start + row,
                fit_line(&line, cols)
            )?;
        }
        self.bar(s, title, footer)?;
        self.write_draft(s, draft)?;
        self.term.flush()?;
        Ok(())
    }

    pub fn chat_input(&mut self, draft: &str) -> Result<()> {
        self.write_draft(self.size()?, draft)?;
        self.term.flush()?;
        Ok(())
    }

    fn write_draft(&mut self, s: WindowSize, draft: &str) -> Result<()> {
        if s.rows < 3 || s.cols < 4 {
            return Ok(());
        }
        let mut cells = 0;
        let mut start = draft.len();
        for (i, c) in draft.char_indices().rev() {
            cells += c.width().unwrap_or(0);
            if cells > usize::from(s.cols.saturating_sub(4)) {
                break;
            }
            start = i;
        }
        write!(
            self.term,
            "\x1b[{};1H\x1b[2K{MINT} › {RESET}{}\x1b[?25h",
            s.rows - 1,
            &draft[start..]
        )?;
        Ok(())
    }

    pub fn session_bars(&mut self, title: &str, footer: &str) -> Result<()> {
        self.bar(self.size()?, title, footer)?;
        self.term.flush()?;
        Ok(())
    }
    fn bar(&mut self, s: WindowSize, title: &str, footer: &str) -> Result<()> {
        let cols = usize::from(s.cols.saturating_sub(1));
        write!(
            self.term,
            "\x1b[1;1H\x1b[2K{MINT}{}{RESET}\x1b[{};1H\x1b[2K\x1b[2m{}{RESET}",
            fit_line(title, cols),
            s.rows,
            fit_line(footer, cols)
        )?;
        Ok(())
    }
    pub fn zoomed(&self) -> bool {
        self.zoom.is_some()
    }

    pub fn toggle_zoom(&mut self) {
        self.zoom = if self.zoomed() {
            None
        } else {
            Some(Zoom::default())
        };
    }

    pub fn pan(&mut self, dx: i8, dy: i8) -> bool {
        let Some(zoom) = &mut self.zoom else {
            return false;
        };
        zoom.x = zoom
            .x
            .saturating_add_signed(isize::from(dx) * zoom.image.w.div_ceil(3) as isize);
        zoom.y = zoom
            .y
            .saturating_add_signed(isize::from(dy) * zoom.image.h.div_ceil(3) as isize);
        true
    }

    pub fn view(
        &mut self,
        f: &Frame,
        p: Option<&crate::pixels::Patch>,
        title: &str,
        footer: &str,
        update: bool,
    ) -> Result<()> {
        let s = self.size()?;
        let layout = if let Some(zoom) = &mut self.zoom
            && f.w > 0
        {
            match zoom.update(f, s, self.renderer.mode, p.map(|patch| patch.r)) {
                Some(region) => {
                    self.renderer
                        .draw_region(&mut self.term, s, &zoom.image, region)?
                }
                None => self.renderer.draw(&mut self.term, s, &zoom.image, None)?,
            }
        } else {
            self.renderer.draw(&mut self.term, s, f, p)?
        };
        if layout || update {
            self.bar(s, title, footer)?
        }
        self.term.flush()?;
        Ok(())
    }
    pub async fn choose(
        &mut self,
        input: &mut Input,
        title: &str,
        items: &[impl AsRef<str>],
    ) -> Result<usize> {
        if items.is_empty() {
            bail!("no visible windows found")
        }
        let mut sel: usize = 0;
        loop {
            let s = self.size()?;
            let rows = usize::from(s.rows.saturating_sub(8).max(1)).min(items.len());
            let start = sel.saturating_sub(rows / 2).min(items.len() - rows);
            let mut body = String::new();
            for (i, label) in items.iter().enumerate().skip(start).take(rows) {
                let name: String = label
                    .as_ref()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(s.cols.saturating_sub(6) as usize)
                    .collect();
                if i == sel {
                    body += &format!("  {MINT}▸ {name}{RESET}\r\n")
                } else {
                    body += &format!("    {name}\r\n")
                }
            }
            body += "\r\n  ↑ ↓  select     enter  open     q  quit";
            self.page(title, &body)?;
            match input.key().await? {
                KeyCode::Down | KeyCode::Char('j') => sel = (sel + 1) % items.len(),
                KeyCode::Up | KeyCode::Char('k') => sel = (sel + items.len() - 1) % items.len(),
                KeyCode::Enter => return Ok(sel),
                KeyCode::Char('q') => return Err(Quit.into()),
                _ => {}
            }
        }
    }
    pub async fn pane(&mut self, input: &mut Input, f: &Frame) -> Result<Rect> {
        write!(self.term, "\x1b[?1002h\x1b[?1006h")?;
        let selected = self.select_pane(input, f).await;
        write!(self.term, "\x1b[?1002l\x1b[?1006l")?;
        self.renderer.clear(&mut self.term)?;
        self.term.flush()?;
        selected
    }

    async fn select_pane(&mut self, input: &mut Input, source: &Frame) -> Result<Rect> {
        let mut selection = PaneSelection::default();
        let mut preview = source.clone();
        let mut painted = None;
        let mut borders = Vec::new();
        let mut next_draw = tokio::time::Instant::now();
        loop {
            let size = self.size()?;
            let bounds = viewport(size, source);
            let mark = selection.area();
            let ready = selection.end.is_some();
            let state = (size, mark, ready);
            let hint = if ready {
                "[Reset]  [Share]   Enter share   r reset   q cancel"
            } else if mark.is_some() {
                "[Reset]  Click opposite corner   r reset   q cancel"
            } else {
                "[Reset]  Drag or click two corners   q cancel"
            };
            if painted != Some(state) && tokio::time::Instant::now() >= next_draw {
                let resized = painted.is_none_or(|(old, _, _)| old != size);
                let mut dirty = std::mem::take(&mut borders);
                for &edge in &dirty {
                    paint_pane_edge(&mut preview, source, edge, false);
                }
                if let Some(area) = mark {
                    let blocks = self.renderer.mode == Mode::Blocks;
                    let pen_w = source.w.div_ceil(bounds.w * if blocks { 1 } else { 4 });
                    let pen_h = source.h.div_ceil(bounds.h * if blocks { 2 } else { 8 });
                    borders = pane_edges(area, pen_w, pen_h);
                    for &edge in &borders {
                        paint_pane_edge(&mut preview, source, edge, true);
                        if !dirty.contains(&edge) {
                            dirty.push(edge);
                        }
                    }
                }
                if resized {
                    self.renderer.draw(&mut self.term, size, &preview, None)?;
                } else {
                    if self.renderer.mode == Mode::Iterm {
                        dirty = dirty.into_iter().reduce(Rect::union).into_iter().collect();
                    } else if self.renderer.mode == Mode::Sixel
                        && (size.pixel_width.is_none() || size.pixel_height.is_none())
                    {
                        dirty.truncate(1);
                    }
                    for edge in dirty {
                        self.renderer
                            .draw_region(&mut self.term, size, &preview, edge)?;
                    }
                }
                self.bar(size, " xx   SELECT PANE", hint)?;
                self.term.flush()?;
                painted = Some(state);
                next_draw = tokio::time::Instant::now() + Duration::from_millis(16);
            }
            let event = if painted == Some(state) {
                input.event().await?
            } else {
                tokio::select! {
                    biased;
                    _ = tokio::time::sleep_until(next_draw) => continue,
                    event = input.event() => event?,
                }
            };
            match event {
                Event::Key(k) => match k.code {
                    KeyCode::Char('q' | 'Q') => return Err(Quit.into()),
                    KeyCode::Char('r' | 'R') => selection = PaneSelection::default(),
                    KeyCode::Enter if ready => return Ok(mark.unwrap()),
                    _ => {}
                },
                Event::Mouse(m) => {
                    let size = self.size()?;
                    let bounds = viewport(size, source);
                    let (x, y) = (usize::from(m.column), usize::from(m.row));
                    let down = m.kind == MouseEventKind::Down(MouseButton::Left);
                    if down && y + 1 == usize::from(size.rows) {
                        let hit = |label: &str| {
                            x < usize::from(size.cols.saturating_sub(1))
                                && hint
                                    .find(label)
                                    .is_some_and(|start| (start..start + label.len()).contains(&x))
                        };
                        if hit("[Reset]") {
                            selection = PaneSelection::default();
                        } else if hit("[Share]") && ready {
                            return Ok(mark.unwrap());
                        }
                        continue;
                    }
                    let inside = (bounds.x..bounds.x + bounds.w).contains(&x)
                        && (bounds.y..bounds.y + bounds.h).contains(&y);
                    if down && inside {
                        selection.press(pane_cell(source, bounds, x, y));
                    } else if selection.pressed
                        && matches!(
                            m.kind,
                            MouseEventKind::Drag(MouseButton::Left)
                                | MouseEventKind::Up(MouseButton::Left)
                        )
                    {
                        selection.extend(pane_cell(source, bounds, x, y));
                        selection.pressed = m.kind == MouseEventKind::Drag(MouseButton::Left);
                    }
                }
                _ => {}
            }
        }
    }
}

// Keep a crop of the decoded frame so a moving cursor only copies its dirty rows.
#[derive(Default)]
struct Zoom {
    x: usize,
    y: usize,
    shown: Option<Rect>,
    image: Frame,
}

impl Zoom {
    fn update(
        &mut self,
        source: &Frame,
        size: WindowSize,
        mode: Mode,
        damage: Option<Rect>,
    ) -> Option<Rect> {
        let (cw, ch) = cell(size);
        let mut width = usize::from(size.cols.max(1)) * cw;
        let mut height = usize::from(size.rows.saturating_sub(2).max(1)) * ch;
        if mode == Mode::Blocks {
            // Two quadrants on each axis. Respect the physical aspect of a text cell.
            width = width * 2 / cw.max(ch);
            height = height * 2 / cw.max(ch);
        }
        let w = width.clamp(1, source.w.div_ceil(2));
        let h = height.clamp(1, source.h.div_ceil(2));
        self.x = self.x.min(source.w - w);
        self.y = self.y.min(source.h - h);
        let area = Rect {
            x: self.x,
            y: self.y,
            w,
            h,
        };
        let dirty = if self.shown == Some(area) {
            let change = damage?;
            let x = change.x.max(area.x);
            let y = change.y.max(area.y);
            let right = (change.x + change.w).min(area.x + w);
            let bottom = (change.y + change.h).min(area.y + h);
            if right <= x || bottom <= y {
                return None;
            }
            Rect {
                x,
                y,
                w: right - x,
                h: bottom - y,
            }
        } else {
            self.image.w = w;
            self.image.h = h;
            self.image.rgb.resize(w * h * 3, 0);
            self.shown = Some(area);
            area
        };
        let local = Rect {
            x: dirty.x - area.x,
            y: dirty.y - area.y,
            ..dirty
        };
        for row in 0..dirty.h {
            let src = ((row + dirty.y) * source.w + dirty.x) * 3;
            let dst = ((row + local.y) * w + local.x) * 3;
            self.image.rgb[dst..dst + dirty.w * 3]
                .copy_from_slice(&source.rgb[src..src + dirty.w * 3]);
        }
        Some(local)
    }
}

#[derive(Default)]
struct PaneSelection {
    anchor: Option<Rect>,
    end: Option<Rect>,
    pressed: bool,
}

impl PaneSelection {
    fn press(&mut self, cell: Rect) {
        self.pressed = true;
        if self.anchor.is_none() || self.end.is_some() {
            self.anchor = Some(cell);
            self.end = None;
        } else {
            self.extend(cell);
        }
    }

    fn extend(&mut self, cell: Rect) {
        self.end = (self.anchor != Some(cell)).then_some(cell);
    }

    fn area(&self) -> Option<Rect> {
        let first = self.anchor?;
        Some(first.union(self.end.unwrap_or(first)))
    }
}

// A terminal cell covers a range of source pixels. Store that range so a terminal
// resize can redraw both corners without changing the pixels the user selected.
fn pane_cell(frame: &Frame, bounds: Rect, x: usize, y: usize) -> Rect {
    let col = x.saturating_sub(bounds.x).min(bounds.w - 1);
    let row = y.saturating_sub(bounds.y).min(bounds.h - 1);
    let x = col * frame.w / bounds.w;
    let y = row * frame.h / bounds.h;
    Rect {
        x,
        y,
        w: ((col + 1) * frame.w / bounds.w - x).max(1),
        h: ((row + 1) * frame.h / bounds.h - y).max(1),
    }
}

fn pane_edges(area: Rect, width: usize, height: usize) -> Vec<Rect> {
    let w = width.min(area.w);
    let h = height.min(area.h);
    let mut edges = vec![Rect { h, ..area }];
    if area.h > h {
        edges.push(Rect {
            y: area.y + area.h - h,
            h,
            ..area
        });
    }
    if area.h > 2 * h {
        let side = Rect {
            w,
            y: area.y + h,
            h: area.h - 2 * h,
            ..area
        };
        edges.push(side);
        if area.w > w {
            edges.push(Rect {
                x: area.x + area.w - w,
                ..side
            });
        }
    }
    edges
}

fn paint_pane_edge(preview: &mut Frame, source: &Frame, edge: Rect, highlight: bool) {
    for y in edge.y..edge.y + edge.h {
        let start = (y * source.w + edge.x) * 3;
        let range = start..start + edge.w * 3;
        let src = &source.rgb[range.clone()];
        let dst = &mut preview.rgb[range];
        if highlight {
            for (rgb, out) in src
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<3>().0)
            {
                // Keep the edge visible against both light and dark windows.
                *out = if u16::from(rgb[0]) + 2 * u16::from(rgb[1]) + u16::from(rgb[2]) < 512 {
                    [115, 255, 189]
                } else {
                    [9, 39, 29]
                };
            }
        } else {
            dst.copy_from_slice(src);
        }
    }
}

impl Input {
    async fn event(&mut self) -> Result<Event> {
        let e = self.session_event().await?;
        if matches!(&e, Event::Key(k) if k.code == KeyCode::Escape) {
            return Err(Quit.into());
        }
        Ok(e)
    }
    pub(crate) async fn session_event(&mut self) -> Result<Event> {
        loop {
            let e = self.0.recv().await.context("terminal closed")?;
            if let Event::Key(k) = &e {
                if k.kind == KeyEventKind::Release {
                    continue;
                }
                if k.code == KeyCode::Char('c') && k.modifiers.contains(Modifiers::CONTROL) {
                    return Err(Quit.into());
                }
            }
            return Ok(e);
        }
    }
    async fn key(&mut self) -> Result<KeyCode> {
        loop {
            if let Event::Key(k) = self.event().await? {
                return Ok(k.code);
            }
        }
    }
    pub async fn quit(&mut self) -> Result<()> {
        loop {
            if self.key().await? == KeyCode::Char('q') {
                return Ok(());
            }
        }
    }
    pub async fn invitation(&mut self) -> Result<String> {
        let mut s = String::new();
        loop {
            match self.event().await? {
                Event::Paste(v) => {
                    let text = v.trim();
                    if text.len() > Invite::MAX_INPUT - s.len() {
                        return Ok(String::new());
                    }
                    s.push_str(text);
                }
                Event::Key(k) => match k.code {
                    KeyCode::Enter => return Ok(s),
                    KeyCode::Backspace => {
                        s.pop();
                    }
                    KeyCode::Char(c)
                        if c.is_ascii_graphic()
                            && !k.modifiers.intersects(Modifiers::CONTROL | Modifiers::ALT) =>
                    {
                        s.push(c)
                    }
                    _ => {}
                },
                _ => {}
            }
            if s.len() > Invite::MAX_INPUT {
                return Ok(String::new());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_pans_and_repaints_only_visible_damage() -> Result<()> {
        let mut source = Frame {
            w: 12,
            h: 8,
            rgb: (0..96).flat_map(|i| [i; 3]).collect(),
        };
        let size = WindowSize {
            cols: 20,
            rows: 6,
            pixel_width: None,
            pixel_height: None,
        };
        let mut zoom = Zoom::default();
        let view = Rect {
            x: 0,
            y: 0,
            w: 6,
            h: 4,
        };
        assert_eq!(zoom.update(&source, size, Mode::Sixel, None), Some(view));
        assert_eq!(zoom.image.rgb, source.crop(view)?.rgb);
        zoom.x = usize::MAX;
        zoom.y = usize::MAX;
        zoom.update(&source, size, Mode::Sixel, None);
        let moved = Rect { x: 6, y: 4, ..view };
        assert_eq!(zoom.image.rgb, source.crop(moved)?.rgb);
        assert_eq!(zoom.update(&source, size, Mode::Sixel, Some(view)), None);
        let crossing = Rect {
            x: 5,
            y: 3,
            w: 2,
            h: 2,
        };
        source.rgb[(4 * source.w + 6) * 3] = 255;
        assert_eq!(
            zoom.update(&source, size, Mode::Sixel, Some(crossing)),
            Some(Rect {
                x: 0,
                y: 0,
                w: 1,
                h: 1
            })
        );
        assert_eq!(zoom.image.rgb, source.crop(moved)?.rgb);
        Ok(())
    }

    #[test]
    fn opposite_corners_select_source_pixels_in_either_direction() {
        let f = Frame {
            w: 1919,
            h: 1079,
            ..Frame::default()
        };
        let bounds = Rect {
            x: 4,
            y: 2,
            w: 100,
            h: 30,
        };
        let top = pane_cell(&f, bounds, 4, 2);
        let bottom = pane_cell(&f, bounds, 103, 31);
        let mut s = PaneSelection::default();
        s.press(bottom);
        s.extend(bottom);
        s.pressed = false;
        s.press(bottom);
        assert!(
            s.end.is_none(),
            "a double-click must leave the first corner pending"
        );
        s.press(top);
        assert_eq!(s.area(), Some(f.rect()));
        s = PaneSelection::default();
        s.press(top);
        s.extend(pane_cell(&f, bounds, 200, 70));
        assert_eq!(s.area(), Some(f.rect()), "a drag can end outside the image");
        s = PaneSelection::default();
        assert!(s.area().is_none() && !s.pressed);
    }

    #[test]
    fn resetting_the_outline_restores_the_full_preview() {
        let source = Frame {
            w: 23,
            h: 15,
            rgb: vec![255; 23 * 15 * 3],
        };
        let mut preview = source.clone();
        let area = Rect {
            x: 3,
            y: 1,
            w: 17,
            h: 11,
        };
        let edges = pane_edges(area, 2, 3);
        for &edge in &edges {
            paint_pane_edge(&mut preview, &source, edge, true);
        }
        for y in 0..source.h {
            for x in 0..source.w {
                let border = (3..20).contains(&x)
                    && (1..12).contains(&y)
                    && (!(5..18).contains(&x) || !(4..9).contains(&y));
                assert_eq!(preview.rgb[(y * source.w + x) * 3] != 255, border);
            }
        }
        for edge in edges {
            paint_pane_edge(&mut preview, &source, edge, false);
        }
        assert_eq!(preview.rgb, source.rgb);
    }
}
