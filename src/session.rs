use crate::{
    comms::{self, Local, Message},
    pixels::{Frame, Patch},
    ui::{Input, Ui},
    voice::{Microphone, Speaker},
};
use anyhow::Result;
use std::{cell::RefCell, collections::VecDeque};
use termina::{
    Event,
    event::{KeyCode, KeyEventKind, Modifiers},
};
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy)]
pub enum Role<'a> {
    Chat,
    Sharing(&'a str),
    Viewer,
    Demo,
}

pub struct Screen<'a> {
    ui: &'a mut Ui,
    role: Role<'a>,
    enabled: bool,
    chat: bool,
    draft: String,
    history: VecDeque<(&'static str, String)>,
    unread: usize,
    scroll: usize,
    mic: &'static str,
    speaker: bool,
    peer_mic: bool,
    stats: String,
    notice: String,
    title: String,
    footer: String,
}

impl<'a> Screen<'a> {
    pub fn new(ui: &'a mut Ui, role: Role<'a>, enabled: bool) -> Result<RefCell<Self>> {
        ui.clear_view()?;
        let mut screen = Self {
            ui,
            role,
            enabled,
            chat: matches!(role, Role::Chat),
            draft: String::new(),
            history: VecDeque::new(),
            unread: 0,
            scroll: 0,
            mic: "off",
            speaker: false,
            peer_mic: false,
            stats: String::new(),
            notice: String::new(),
            title: String::new(),
            footer: String::new(),
        };
        screen.refresh()?;
        Ok(RefCell::new(screen))
    }

    fn labels(&mut self) {
        let name = match (self.chat, self.role) {
            (_, Role::Chat) => "DIRECT CHAT",
            (true, Role::Demo) => "CHAT · LOCAL PREVIEW",
            (true, _) => "CHAT",
            (_, Role::Sharing(_)) => "SHARING",
            (_, Role::Viewer) => "LIVE",
            (_, Role::Demo) => "LOCAL PREVIEW",
        };
        self.title = format!(" xx   {name}   ·   TLS 1.3");
        if self.notice.is_empty() {
            if !self.chat && !self.stats.is_empty() {
                self.title.push_str("   ");
                self.title.push_str(&self.stats);
            }
        } else {
            self.title.push_str("   ");
            self.title.push_str(&self.notice);
        }
        let sound_state = if self.speaker { "on" } else { "off" };
        self.footer = if self.chat {
            let escape = if matches!(self.role, Role::Chat) {
                "end"
            } else {
                "back"
            };
            format!(" Enter send   Esc {escape}")
        } else if !self.enabled {
            " q Disconnect   Peer supports screen sharing only".to_owned()
        } else {
            let count = if self.unread == 0 {
                String::new()
            } else {
                format!(" ({})", self.unread)
            };
            format!(" c Chat{count}")
        };
        if self.enabled && !matches!(self.role, Role::Demo) {
            let (mic, sound) = if self.chat { ("F2", "F3") } else { ("m", "s") };
            self.footer += &format!("   {mic} Mic {}   {sound} Sound {sound_state}", self.mic);
        }
        if self.enabled && !self.chat {
            self.footer.push_str("   q End");
        }
        if self.peer_mic {
            self.title.push_str("   Peer mic LIVE");
        }
        if self.chat {
            self.footer.push_str("   PgUp/PgDn history");
        }
    }

    fn refresh(&mut self) -> Result<()> {
        self.labels();
        if self.chat {
            let s = self.ui.size()?;
            let width = usize::from(s.cols).saturating_sub(8).max(1);
            let rows = usize::from(s.rows.saturating_sub(3));
            let mut lines = Vec::new();
            // Only wrap messages that can be visible at this scroll position.
            for &(who, ref message) in self.history.iter().rev() {
                let start = lines.len();
                wrap(message, width, &mut lines);
                lines[start].0 = who;
                lines[start..].reverse();
                if lines.len() >= rows.saturating_add(self.scroll) {
                    break;
                }
            }
            self.scroll = self.scroll.min(lines.len().saturating_sub(rows));
            let mut visible: Vec<_> = lines.into_iter().skip(self.scroll).take(rows).collect();
            visible.reverse();
            self.ui
                .chat_panel(&visible, &self.title, &self.footer, &self.draft)
        } else if let Role::Sharing(name) = self.role {
            self.ui.session_panel(
                &[
                    String::new(),
                    format!("  {name}"),
                    String::from("  You can work in the source window."),
                ],
                &self.title,
                &self.footer,
            )
        } else {
            self.ui.session_bars(&self.title, &self.footer)
        }
    }

    pub fn stats(&mut self, label: String) -> Result<()> {
        self.stats = label;
        if !self.chat {
            self.refresh()?;
        }
        Ok(())
    }

    pub fn pixels(
        &mut self,
        frame: &Frame,
        patch: Option<&Patch>,
        status: Option<String>,
    ) -> Result<()> {
        let changed = status.is_some();
        if let Some(label) = status {
            self.stats = label;
        }
        if !self.chat {
            if changed {
                self.labels();
            }
            self.ui
                .view(frame, patch, &self.title, &self.footer, changed)?;
        }
        Ok(())
    }

    fn save(&mut self, who: &'static str, text: &str) {
        if self.history.len() == 64 {
            self.history.pop_front();
        }
        self.history.push_back((who, text.to_owned()));
    }

    fn edit(&mut self, c: char) {
        if comms::chat_char(c) && self.draft.len() + c.len_utf8() <= comms::MAX_CHAT_BYTES {
            self.draft.push(c);
        }
    }

    fn error(&mut self, e: anyhow::Error) {
        self.notice = format!("{e:#}")
            .chars()
            .filter(|&c| comms::chat_char(c))
            .take(512)
            .collect();
    }
}

fn wrap<'a>(s: &'a str, width: usize, lines: &mut Vec<(&'static str, &'a str)>) {
    let (mut start, mut used) = (0, 0);
    for (i, c) in s.char_indices() {
        let cells = c.width().unwrap_or(0);
        if used > 0 && used + cells > width {
            lines.push(("", &s[start..i]));
            (start, used) = (i, 0);
        }
        used += cells;
    }
    lines.push(("", &s[start..]));
}

// The network draw callback and terminal controls share one task. Every display
// borrow is synchronous, so waiting for a key or audio never holds the terminal.
pub async fn controls(
    screen: &RefCell<Screen<'_>>,
    input: &mut Input,
    mut local: Local,
) -> Result<()> {
    let enabled = screen.borrow().enabled;
    let mut inbox_open = enabled;
    let mut microphone: Option<Microphone> = None;
    let mut speaker: Option<Speaker> = None;
    let mut opening = None;
    let mut opening_speaker = None;
    let format = local.outgoing.format;
    loop {
        let event = tokio::select! {
            event = input.session_event() => event?,
            message = local.incoming.recv(), if inbox_open => {
                // The transport owns the disconnect result and any protocol error.
                let Some(message) = message else { inbox_open = false; continue; };
                let mut display = screen.borrow_mut();
                match message {
                    Message::Chat(s) => {
                        let who = if matches!(display.role, Role::Demo) { "Demo" } else { "Peer" };
                        display.save(who, &s);
                        if !display.chat { display.unread = display.unread.saturating_add(1); }
                    }
                    Message::Mic(live) => {
                        display.peer_mic = live;
                        if let Some(device) = &mut speaker { device.reset(); }
                    }
                    Message::Voice(samples) => {
                        let Some(device) = &mut speaker else { continue; };
                        if let Err(e) = device.play(samples) {
                            speaker = None;
                            display.speaker = false;
                            display.error(e);
                        } else { continue; }
                    }
                }
                display.refresh()?;
                continue;
            }
            device = async { opening.as_mut().unwrap().await }, if opening.is_some() => {
                opening = None;
                let mut display = screen.borrow_mut();
                match device {
                    Ok(mic) => {
                        match local.outgoing.try_send(Message::Mic(true)) {
                            Ok(()) => { microphone = Some(mic); display.mic = "LIVE"; }
                            Err(e) => { display.mic = "off"; display.error(e); }
                        }
                    }
                    Err(e) => { display.mic = "off"; display.error(e); }
                }
                display.refresh()?;
                continue;
            }
            device = async { opening_speaker.as_mut().unwrap().await }, if opening_speaker.is_some() => {
                opening_speaker = None;
                let mut display = screen.borrow_mut();
                match device {
                    Ok(device) => speaker = Some(device),
                    Err(e) => { display.speaker = false; display.error(e); }
                }
                display.refresh()?;
                continue;
            }
            error = async { speaker.as_mut().unwrap().stopped().await }, if speaker.is_some() => {
                speaker = None;
                let mut display = screen.borrow_mut();
                display.speaker = false;
                display.error(error);
                display.refresh()?;
                continue;
            }
            samples = async { microphone.as_mut().unwrap().next().await }, if microphone.is_some() => {
                match samples {
                    Ok(samples) => { local.outgoing.try_send(Message::Voice(samples))?; }
                    Err(e) => {
                        microphone = None;
                        local.outgoing.try_send(Message::Mic(false))?;
                        let mut display = screen.borrow_mut();
                        display.mic = "off";
                        display.error(e);
                        display.refresh()?;
                    }
                }
                continue;
            }
        };
        let mut display = screen.borrow_mut();
        let mut draft_changed = false;
        match event {
            Event::WindowResized(_) => {
                local.redraw.send_replace(());
            }
            Event::Paste(text) if display.chat => {
                draft_changed = true;
                for c in text.chars() {
                    display.edit(if c.is_whitespace() { ' ' } else { c });
                    if display.draft.len() == comms::MAX_CHAT_BYTES {
                        break;
                    }
                }
            }
            Event::Key(k) => {
                let toggle = k.kind == KeyEventKind::Press && k.modifiers.is_empty();
                match k.code {
                    KeyCode::Escape if matches!(display.role, Role::Chat) => return Ok(()),
                    KeyCode::Escape if display.chat => {
                        display.chat = false;
                        display.ui.clear_view()?;
                        local.redraw.send_replace(());
                    }
                    KeyCode::Char('q') | KeyCode::Escape if !display.chat && toggle => {
                        return Ok(());
                    }
                    KeyCode::Char('c') if !display.chat && enabled && toggle => {
                        display.chat = true;
                        display.unread = 0;
                        display.scroll = 0;
                        display.ui.clear_view()?;
                    }
                    KeyCode::Enter if display.chat => {
                        let text = display.draft.trim().to_owned();
                        if !text.is_empty() {
                            match local.outgoing.try_send(Message::Chat(text.clone())) {
                                Ok(()) => {
                                    display.save("You", &text);
                                    display.draft.clear();
                                    display.notice.clear();
                                    display.scroll = 0;
                                }
                                Err(e) => display.error(e),
                            }
                        }
                    }
                    KeyCode::Backspace if display.chat => {
                        display.draft.pop();
                        draft_changed = true;
                    }
                    KeyCode::PageUp | KeyCode::PageDown if display.chat => {
                        let rows = usize::from(display.ui.size()?.rows.saturating_sub(3).max(1));
                        display.scroll = if k.code == KeyCode::PageUp {
                            display.scroll.saturating_add(rows)
                        } else {
                            display.scroll.saturating_sub(rows)
                        };
                    }
                    KeyCode::Char('u')
                        if display.chat && k.modifiers.contains(Modifiers::CONTROL) =>
                    {
                        display.draft.clear();
                        draft_changed = true;
                    }
                    KeyCode::Char(c)
                        if display.chat
                            && !k.modifiers.intersects(Modifiers::CONTROL | Modifiers::ALT) =>
                    {
                        display.edit(c);
                        draft_changed = true;
                    }
                    KeyCode::Function(2) | KeyCode::Char('m')
                        if enabled && toggle && !matches!(display.role, Role::Demo) =>
                    {
                        display.notice.clear();
                        if opening.take().is_some() {
                            display.mic = "off";
                        } else if microphone.take().is_some() {
                            local.outgoing.try_send(Message::Mic(false))?;
                            display.mic = "off";
                        } else {
                            display.mic = "opening";
                            opening = Some(Box::pin(Microphone::open(format)));
                        }
                    }
                    KeyCode::Function(3) | KeyCode::Char('s')
                        if enabled && toggle && !matches!(display.role, Role::Demo) =>
                    {
                        display.notice.clear();
                        if opening_speaker.take().is_none() && speaker.take().is_none() {
                            opening_speaker = Some(Box::pin(Speaker::open(format)));
                        }
                        display.speaker = opening_speaker.is_some();
                    }
                    _ => continue,
                }
            }
            _ => continue,
        }
        if draft_changed {
            let display = &mut *display;
            display.ui.chat_input(&display.draft)?;
        } else {
            display.refresh()?;
        }
    }
}
