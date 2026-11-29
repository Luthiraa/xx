use crate::stream::{TIMEOUT, read_bytes, write_bytes};
use crate::voice::Format;
use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, split},
    sync::{mpsc, watch},
    time::timeout,
};

pub const MAX_CHAT_BYTES: usize = 2048;
#[cfg(test)]
pub const VOICE_BYTES: usize = Format::Screen.bytes();
const MAX_AUDIO_AGE: Duration = Duration::from_millis(80);
const HEADER: usize = 3;
const PACKET: usize = 16 * 1024;
const SCREEN: u8 = 0;
const CHAT: u8 = 1;
const VOICE: u8 = 2;
const MIC: u8 = 3;
const KEEPALIVE: u8 = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Chat(String),
    Voice(Vec<u8>),
    Mic(bool),
}

pub fn chat_char(c: char) -> bool {
    !c.is_control()
        && !matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn valid_chat(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_CHAT_BYTES && text.chars().all(chat_char)
}

#[derive(Clone, Copy, Default)]
struct Microphone {
    on: bool,
    generation: u64,
}

pub struct Outgoing {
    pub format: Format,
    chat: mpsc::Sender<String>,
    voice: mpsc::Sender<(u64, Instant, Vec<u8>)>,
    mic: watch::Sender<Microphone>,
}

impl Outgoing {
    pub fn try_send(&self, message: Message) -> Result<()> {
        match message {
            Message::Mic(on) => {
                ensure!(!self.mic.is_closed(), "session closed");
                // A second "on" can represent a mute/unmute coalesced by the peer.
                self.mic.send_modify(|mic| {
                    mic.on = on;
                    mic.generation = mic.generation.wrapping_add(1);
                });
                Ok(())
            }
            Message::Voice(samples) => {
                ensure!(samples.len() == self.format.bytes(), "invalid voice block");
                self.queue_audio(|| samples)
            }
            Message::Chat(text) => {
                ensure!(valid_chat(&text), "invalid chat message");
                self.chat.try_send(text).map_err(|e| match e {
                    mpsc::error::TrySendError::Full(_) => anyhow::anyhow!("chat queue is busy"),
                    mpsc::error::TrySendError::Closed(_) => anyhow::anyhow!("session closed"),
                })
            }
        }
    }

    fn queue_audio(&self, block: impl FnOnce() -> Vec<u8>) -> Result<()> {
        let mic = *self.mic.borrow();
        if mic.on {
            match self.voice.try_reserve() {
                Ok(slot) => slot.send((mic.generation, Instant::now(), block())),
                Err(mpsc::error::TrySendError::Closed(_)) => bail!("session closed"),
                Err(mpsc::error::TrySendError::Full(_)) => {}
            }
        }
        Ok(())
    }
}

pub struct Incoming {
    chat: mpsc::Receiver<String>,
    voice: mpsc::Receiver<(u64, Instant, Vec<u8>)>,
    mic: watch::Receiver<Microphone>,
}

impl Incoming {
    pub async fn recv(&mut self) -> Option<Message> {
        loop {
            tokio::select! {
                biased;
                change = self.mic.changed() => {
                    change.ok()?;
                    return Some(Message::Mic(self.mic.borrow_and_update().on));
                }
                text = self.chat.recv() => return text.map(Message::Chat),
                packet = self.voice.recv() => {
                    let (generation, queued, samples) = packet?;
                    if generation == self.mic.borrow().generation && queued.elapsed() < MAX_AUDIO_AGE {
                        return Some(Message::Voice(samples));
                    }
                }
            }
        }
    }
}

pub struct Local {
    pub outgoing: Outgoing,
    pub incoming: Incoming,
    pub redraw: watch::Sender<()>,
}

pub struct Wire {
    outgoing: Incoming,
    incoming: Outgoing,
    pub(crate) redraw: watch::Receiver<()>,
}

fn queue(format: Format) -> (Outgoing, Incoming) {
    let (chat, messages) = mpsc::channel(32);
    let (voice, samples) = mpsc::channel(4);
    let (mic, state) = watch::channel(Microphone::default());
    (
        Outgoing {
            format,
            chat,
            voice,
            mic,
        },
        Incoming {
            chat: messages,
            voice: samples,
            mic: state,
        },
    )
}

pub fn channels() -> (Local, Wire) {
    channels_for(Format::Screen)
}

fn channels_for(format: Format) -> (Local, Wire) {
    let (outgoing, from_local) = queue(format);
    let (to_local, incoming) = queue(format);
    let (redraw, redraws) = watch::channel(());
    (
        Local {
            outgoing,
            incoming,
            redraw,
        },
        Wire {
            outgoing: from_local,
            incoming: to_local,
            redraw: redraws,
        },
    )
}

pub fn chat_channels() -> (Local, Wire) {
    channels_for(Format::Chat)
}

pub async fn chat<S: AsyncRead + AsyncWrite + Unpin>(
    tls: tokio_rustls::TlsStream<S>,
    wire: Wire,
) -> Result<()> {
    multiplex(tls, None, wire).await
}

pub(crate) async fn session<F: Future<Output = Result<()>>>(
    tls: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    wire: Wire,
    pixels: impl FnOnce(DuplexStream) -> F,
) -> Result<()> {
    let (screen, transport) = tokio::io::duplex(64 * 1024);
    // Keep audio and TLS I/O running while a terminal draws or the sender encodes.
    let mut worker = tokio::task::JoinSet::new();
    worker.spawn(multiplex(tls, Some(transport), wire));
    tokio::select! {
        result = worker.join_next() => result.expect("transport task exists")?,
        result = pixels(screen) => result,
    }
}

// Both directions use the same record layout inside the authenticated TLS stream.
// Split large screen frames so chat and audio can pass between video chunks.
async fn multiplex(
    tls: impl AsyncRead + AsyncWrite + Unpin,
    video: Option<DuplexStream>,
    mut wire: Wire,
) -> Result<()> {
    let (mut tls_read, mut tls_write) = split(tls);
    let chat_only = video.is_none();
    let (mut video_read, mut video_write) = video.map(split).unzip();
    let receive = async {
        let mut payload = vec![0; PACKET - HEADER];
        loop {
            let mut header = [0; HEADER];
            read_bytes(&mut tls_read, &mut header).await?;
            let [kind, high, low] = header;
            let n = usize::from(u16::from_be_bytes([high, low]));
            ensure!(
                match kind {
                    SCREEN => !chat_only && (1..=payload.len()).contains(&n),
                    KEEPALIVE => chat_only && n == 0,
                    CHAT => (1..=MAX_CHAT_BYTES).contains(&n),
                    VOICE => n == wire.incoming.format.bytes(),
                    MIC => n == 1,
                    _ => false,
                },
                "invalid session record"
            );
            read_bytes(&mut tls_read, &mut payload[..n]).await?;
            match kind {
                KEEPALIVE => (),
                SCREEN => write_bytes(video_write.as_mut().unwrap(), &payload[..n]).await?,
                VOICE => {
                    let _ = wire.incoming.queue_audio(|| payload[..n].to_vec());
                }
                CHAT => {
                    let text = std::str::from_utf8(&payload[..n])?;
                    ensure!(valid_chat(text), "invalid chat message");
                    // A full inbox applies backpressure if a peer floods chat.
                    let send = wire.incoming.chat.send(text.to_owned());
                    let _ = timeout(TIMEOUT, send).await?;
                }
                MIC => {
                    ensure!(payload[0] <= 1, "invalid microphone status");
                    let _ = wire.incoming.try_send(Message::Mic(payload[0] == 1));
                }
                _ => unreachable!(),
            }
        }
    };
    let transmit = async {
        let mut record = vec![0; PACKET];
        let mut heartbeat = tokio::time::interval(Duration::from_secs(2));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let (kind, n) = tokio::select! {
                Some(message) = wire.outgoing.recv() => {
                    let (kind, data): (u8, &[u8]) = match &message {
                        Message::Chat(text) => (CHAT, text.as_bytes()),
                        Message::Voice(samples) => (VOICE, samples),
                        Message::Mic(on) => (MIC, if *on { &[1] } else { &[0] }),
                    };
                    record[HEADER..HEADER + data.len()].copy_from_slice(data);
                    (kind, data.len())
                }
                _ = heartbeat.tick(), if chat_only => (KEEPALIVE, 0),
                n = async { video_read.as_mut().unwrap().read(&mut record[HEADER..]).await }, if !chat_only => {
                    let n = n?;
                    if n == 0 { return Ok(()); }
                    (SCREEN, n)
                }
            };
            record[0] = kind;
            record[1..HEADER].copy_from_slice(&(n as u16).to_be_bytes());
            write_bytes(&mut tls_write, &record[..HEADER + n]).await?;
            timeout(TIMEOUT, tls_write.flush()).await??;
        }
    };
    tokio::select! {
        result = receive => result,
        result = transmit => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_mute_cycle_discards_old_audio_even_when_updates_coalesce() -> Result<()> {
        let (out, mut input) = queue(Format::Screen);
        out.try_send(Message::Mic(true))?;
        assert_eq!(input.recv().await, Some(Message::Mic(true)));
        out.try_send(Message::Voice(vec![1; VOICE_BYTES]))?;
        out.try_send(Message::Mic(false))?;
        out.try_send(Message::Mic(true))?;
        out.try_send(Message::Voice(vec![2; VOICE_BYTES]))?;
        assert_eq!(input.recv().await, Some(Message::Mic(true)));
        assert!(
            matches!(input.recv().await, Some(Message::Voice(data)) if data == [2; VOICE_BYTES])
        );
        out.try_send(Message::Voice(vec![3; VOICE_BYTES]))?;
        out.try_send(Message::Mic(true))?;
        out.try_send(Message::Voice(vec![4; VOICE_BYTES]))?;
        assert_eq!(input.recv().await, Some(Message::Mic(true)));
        assert!(
            matches!(input.recv().await, Some(Message::Voice(data)) if data == [4; VOICE_BYTES])
        );
        Ok(())
    }

    #[tokio::test]
    async fn chat_and_mute_survive_a_full_voice_queue() -> Result<()> {
        let (out, mut input) = queue(Format::Screen);
        out.try_send(Message::Mic(true))?;
        assert_eq!(input.recv().await, Some(Message::Mic(true)));
        for _ in 0..100 {
            out.try_send(Message::Voice(vec![0; VOICE_BYTES]))?;
        }
        assert!(out.try_send(Message::Voice(vec![0; 1])).is_err());
        for bad in ["\x1b[2J", "a\nb", "x\u{202e}y", " "] {
            assert!(out.try_send(Message::Chat(bad.into())).is_err());
        }
        out.try_send(Message::Mic(false))?;
        out.try_send(Message::Chat("still here".into()))?;
        assert_eq!(input.recv().await, Some(Message::Mic(false)));
        assert_eq!(input.recv().await, Some(Message::Chat("still here".into())));
        while out.try_send(Message::Chat("queued".into())).is_ok() {}
        out.try_send(Message::Mic(true))?;
        assert_eq!(input.recv().await, Some(Message::Mic(true)));
        out.try_send(Message::Mic(false))?;
        assert_eq!(input.recv().await, Some(Message::Mic(false)));
        Ok(())
    }

    #[tokio::test]
    async fn invalid_session_records_are_rejected_before_delivery() -> Result<()> {
        for bytes in [
            &[SCREEN, 0, 0][..],
            &[CHAT, 255, 255],
            &[VOICE, 0, 1],
            &[CHAT, 0, 1, 0xff],
            &[CHAT, 0, 1, 0x1b],
            &[MIC, 0, 1, 2],
            &[255, 0, 0],
        ] {
            let (mut peer, input) = tokio::io::duplex(64);
            let (_screen, video) = tokio::io::duplex(64);
            let (_ui, wire) = channels();
            peer.write_all(bytes).await?;
            assert!(
                timeout(Duration::from_secs(1), multiplex(input, Some(video), wire))
                    .await?
                    .is_err()
            );
        }
        Ok(())
    }
}
