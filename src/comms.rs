use anyhow::{Result, bail, ensure};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, split},
    sync::{mpsc, watch},
    time::timeout,
};

pub const MAX_CHAT_BYTES: usize = 2048;
// 20 ms of little-endian signed 16-bit mono PCM at 16 kHz.
pub const VOICE_BYTES: usize = 640;
const MAX_AUDIO_AGE: Duration = Duration::from_millis(160);
const HEADER: usize = 3;
const PACKET: usize = 16 * 1024;
const SCREEN: u8 = 0;
const CHAT: u8 = 1;
const VOICE: u8 = 2;
const MIC: u8 = 3;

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

#[derive(Clone)]
pub struct Outgoing {
    chat: mpsc::Sender<String>,
    voice: mpsc::Sender<(Instant, Vec<u8>)>,
    mic: watch::Sender<bool>,
}

impl Outgoing {
    pub fn try_send(&self, message: Message) -> Result<()> {
        match message {
            Message::Mic(on) => self
                .mic
                .send(on)
                .map_err(|_| anyhow::anyhow!("session closed")),
            Message::Voice(samples) => {
                ensure!(samples.len() == VOICE_BYTES, "invalid voice block");
                if !*self.mic.borrow() {
                    return Ok(());
                }
                // Dropping late audio keeps the control queue available to chat and mute.
                match self.voice.try_send((Instant::now(), samples)) {
                    Err(mpsc::error::TrySendError::Closed(_)) => bail!("session closed"),
                    _ => Ok(()),
                }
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
}

pub struct Incoming {
    chat: mpsc::Receiver<String>,
    voice: mpsc::Receiver<(Instant, Vec<u8>)>,
    mic: watch::Receiver<bool>,
}

impl Incoming {
    pub async fn recv(&mut self) -> Option<Message> {
        loop {
            tokio::select! {
                biased;
                change = self.mic.changed() => {
                    change.ok()?;
                    let on = *self.mic.borrow_and_update();
                    if !on {
                        while self.voice.try_recv().is_ok() {}
                    }
                    return Some(Message::Mic(on));
                }
                text = self.chat.recv() => return text.map(Message::Chat),
                packet = self.voice.recv() => {
                    let (queued, samples) = packet?;
                    if queued.elapsed() < MAX_AUDIO_AGE {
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

fn queue() -> (Outgoing, Incoming) {
    let (chat, messages) = mpsc::channel(32);
    let (voice, samples) = mpsc::channel(4);
    let (mic, state) = watch::channel(false);
    (
        Outgoing { chat, voice, mic },
        Incoming {
            chat: messages,
            voice: samples,
            mic: state,
        },
    )
}

pub fn channels() -> (Local, Wire) {
    let (outgoing, from_local) = queue();
    let (to_local, incoming) = queue();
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

pub(crate) async fn session<F: Future<Output = Result<()>>>(
    tls: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    wire: Wire,
    pixels: impl FnOnce(DuplexStream) -> F,
) -> Result<()> {
    let (screen, transport) = tokio::io::duplex(64 * 1024);
    // Keep audio and TLS I/O running while a terminal draws or the sender encodes.
    let mut worker = tokio::task::JoinSet::new();
    worker.spawn(multiplex(tls, transport, wire));
    tokio::select! {
        result = worker.join_next() => result.expect("transport task exists")?,
        result = pixels(screen) => result,
    }
}

// Both directions use the same record layout inside the authenticated TLS stream.
// Split large screen frames so chat and audio can pass between video chunks.
async fn multiplex(
    tls: impl AsyncRead + AsyncWrite + Unpin,
    video: DuplexStream,
    mut wire: Wire,
) -> Result<()> {
    let (mut tls_read, mut tls_write) = split(tls);
    let (mut video_read, mut video_write) = split(video);
    let receive = async {
        let mut payload = vec![0; PACKET - HEADER];
        loop {
            let mut header = [0; HEADER];
            let (kind, n) = timeout(crate::stream::TIMEOUT, async {
                tls_read.read_exact(&mut header).await?;
                let [kind, high, low] = header;
                let n = usize::from(u16::from_be_bytes([high, low]));
                ensure!(
                    match kind {
                        SCREEN => (1..=payload.len()).contains(&n),
                        CHAT => (1..=MAX_CHAT_BYTES).contains(&n),
                        VOICE => n == VOICE_BYTES,
                        MIC => n == 1,
                        _ => false,
                    },
                    "invalid session record"
                );
                tls_read.read_exact(&mut payload[..n]).await?;
                Ok::<_, anyhow::Error>((kind, n))
            })
            .await??;
            match kind {
                SCREEN => video_write.write_all(&payload[..n]).await?,
                VOICE => {
                    if *wire.incoming.mic.borrow() {
                        let _ = wire
                            .incoming
                            .try_send(Message::Voice(payload[..n].to_vec()));
                    }
                }
                CHAT => {
                    let text = std::str::from_utf8(&payload[..n])?;
                    ensure!(valid_chat(text), "invalid chat message");
                    // A full inbox applies backpressure if a peer floods chat.
                    let send = wire.incoming.chat.send(text.to_owned());
                    let _ = timeout(crate::stream::TIMEOUT, send).await?;
                }
                MIC => {
                    ensure!(payload[0] <= 1, "invalid microphone status");
                    let _ = wire.incoming.mic.send(payload[0] == 1);
                }
                _ => unreachable!(),
            }
        }
    };
    let transmit = async {
        let mut record = vec![0; PACKET];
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
                n = video_read.read(&mut record[HEADER..]) => {
                    let n = n?;
                    if n == 0 { return Ok(()); }
                    (SCREEN, n)
                }
            };
            record[0] = kind;
            record[1..HEADER].copy_from_slice(&(n as u16).to_be_bytes());
            timeout(crate::stream::TIMEOUT, async {
                tls_write.write_all(&record[..HEADER + n]).await?;
                tls_write.flush().await
            })
            .await??;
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
    async fn chat_and_mute_survive_a_full_voice_queue() -> Result<()> {
        let (out, mut input) = queue();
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
                timeout(Duration::from_secs(1), multiplex(input, video, wire))
                    .await?
                    .is_err()
            );
        }
        Ok(())
    }
}
