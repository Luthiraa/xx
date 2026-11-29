use crate::{
    comms, peer,
    pixels::{Content, Frame, Patch, Rect},
};
use anyhow::{Context, Result, ensure};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::watch,
    time::{self, Instant, timeout},
};

pub(crate) const TIMEOUT: Duration = Duration::from_secs(12);
pub type Frames = watch::Receiver<Option<Arc<Frame>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PixelFormat {
    Basic,
    Scroll,
    Zstd,
    Uhd,
}

impl PixelFormat {
    fn negotiated(protocol: Option<&[u8]>) -> Self {
        match protocol {
            Some(peer::UHD_PROTOCOL) => Self::Uhd,
            Some(peer::COMMS_PROTOCOL | peer::PIXEL_PROTOCOL) => Self::Zstd,
            Some(peer::SCROLL_PROTOCOL) => Self::Scroll,
            _ => Self::Basic,
        }
    }
}

async fn timed_io<T>(io: impl Future<Output = std::io::Result<T>>) -> std::io::Result<T> {
    use std::{future::poll_fn, pin::pin, task::Poll};
    let mut io = pin!(io);
    // Buffered TLS and local pipes usually complete immediately. Only start a
    // timer if this transfer actually needs to wait for more data or space.
    match poll_fn(|cx| Poll::Ready(io.as_mut().poll(cx))).await {
        Poll::Ready(result) => result,
        Poll::Pending => timeout(TIMEOUT, io).await?,
    }
}

// A frame can take minutes on a slow uplink. Restart the stall deadline after
// each successful transfer, while keeping the frame and record size limits.
pub(crate) async fn read_bytes(
    input: &mut (impl AsyncRead + Unpin),
    mut bytes: &mut [u8],
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let n = timed_io(input.read(bytes)).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        bytes = &mut bytes[n..];
    }
    Ok(())
}

pub(crate) async fn write_bytes(
    out: &mut (impl AsyncWrite + Unpin),
    mut bytes: &[u8],
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let n = timed_io(out.write(bytes)).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

struct SentFrame {
    started: Instant,
    was_idle: bool,
    bytes: usize,
}

// Allow a frame per capture period during a round trip, plus one being drawn.
// An ACK includes the viewer's render time, so rising ACK delay is also a
// signal to leave the next frame in the latest-only capture slot.
struct FrameWindow {
    pending: VecDeque<SentFrame>,
    limit: usize,
    baseline: Duration,
    period: Duration,
    last_backoff: Option<Instant>,
    next_increase: Option<Instant>,
}

impl FrameWindow {
    fn new(fps: u32) -> Self {
        Self {
            pending: VecDeque::new(),
            limit: 2,
            baseline: Duration::MAX,
            period: Duration::from_secs_f64(1.0 / f64::from(fps)),
            last_backoff: None,
            next_increase: None,
        }
    }

    fn note_sent(&mut self, started: Instant, bytes: usize) {
        self.pending.push_back(SentFrame {
            started,
            was_idle: self.pending.is_empty(),
            bytes,
        });
    }

    fn acknowledge(&mut self, now: Instant) -> Result<()> {
        let frame = self
            .pending
            .pop_front()
            .context("unexpected frame acknowledgement")?;
        let elapsed = now - frame.started;
        self.baseline = if frame.was_idle {
            elapsed
        } else {
            self.baseline.min(elapsed)
        };
        // ACKs for frames already in flight describe the same backlog.
        if self.last_backoff.is_some_and(|cut| frame.started < cut) {
            return Ok(());
        }
        // Large updates span several TLS records. Following congestion, probe
        // for more capacity once per round trip so video doesn't refill the queue in a burst.
        let large_update = frame.bytes >= 32 * 1024;
        if elapsed > self.baseline + (2 * self.period).max(self.baseline / 8) {
            let keep = self.limit as u128 * self.baseline.as_nanos() / elapsed.as_nanos();
            self.limit = keep.max(1) as usize;
            self.last_backoff = Some(now);
            self.next_increase = large_update.then_some(now + self.baseline);
        } else {
            let needed = 1 + self.baseline.as_nanos().div_ceil(self.period.as_nanos());
            let target = needed.clamp(2, 32) as usize;
            self.limit = self.limit.min(target);
            if frame.was_idle || !large_update {
                self.next_increase = None;
            }
            if self.limit < target && self.next_increase.is_none_or(|due| now >= due) {
                self.limit += 1;
                if let Some(due) = &mut self.next_increase {
                    *due = now + self.baseline;
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Stats {
    frames: u32,
    bytes: usize,
    size: (usize, usize),
}
impl Stats {
    fn add(&mut self, p: &Patch) {
        self.frames += 1;
        self.bytes += p.data.len() + 16 + 2 * usize::from(p.shift != 0);
        self.size = (p.w, p.h)
    }
    fn label(&mut self, elapsed: f64) -> String {
        let text = format!(
            "{} × {} px    {:.0} fps    {:.1} KiB/s",
            self.size.0,
            self.size.1,
            self.frames as f64 / elapsed,
            self.bytes as f64 / (1024. * elapsed)
        );
        self.frames = 0;
        self.bytes = 0;
        text
    }
}
pub async fn send<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    io: tokio_rustls::server::TlsStream<S>,
    frames: Frames,
    selection: Option<(Rect, Rect)>,
    fps: u32,
    content: Content,
    wire: comms::Wire,
    status: impl FnMut(String) -> Result<()>,
) -> Result<()> {
    let protocol = io.get_ref().1.alpn_protocol();
    let format = PixelFormat::negotiated(protocol);
    if peer::supports_comms(protocol) {
        comms::session(io, wire, |screen| {
            send_pixels(screen, frames, selection, fps, format, content, status)
        })
        .await
    } else {
        send_pixels(io, frames, selection, fps, format, content, status).await
    }
}

async fn send_pixels(
    io: impl AsyncRead + AsyncWrite + Unpin,
    mut frames: Frames,
    selection: Option<(Rect, Rect)>,
    fps: u32,
    format: PixelFormat,
    content: Content,
    mut status: impl FnMut(String) -> Result<()>,
) -> Result<()> {
    use crate::pixels::Encoder;
    let mut encoder = match format {
        PixelFormat::Uhd => Encoder::with_content(content)?,
        PixelFormat::Zstd => Encoder::with_zstd()?,
        _ => Encoder::new(),
    };
    let (mut input, mut out) = tokio::io::split(io);
    let mut previous = Arc::new(Frame::default());
    let mut last_view = previous.rect();
    let mut refresh_at = Instant::now();
    let mut flight = FrameWindow::new(fps);
    let (mut last_activity, mut last_tick) = (Instant::now(), Instant::now());
    let mut stats = Stats::default();
    let mut tick = time::interval_at(
        Instant::now() + Duration::from_secs(1),
        Duration::from_secs(1),
    );
    tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
    frames.mark_changed();
    loop {
        let can_send = flight.pending.len() < flight.limit;
        let patch = tokio::select! {
            result = input.read_u8() => {
                last_activity = Instant::now();
                match result? {
                    0 => {},
                    1 => flight.acknowledge(last_activity)?,
                    _ => anyhow::bail!("invalid viewer acknowledgement"),
                }
                continue;
            }
            _ = time::sleep_until(last_activity + TIMEOUT) => anyhow::bail!("viewer timed out"),
            result = frames.changed(), if can_send => {
                result.context("capture source closed")?;
                let Some(frame) = frames.borrow_and_update().clone() else { continue };
                let view = if let Some((region, source)) = selection {
                    ensure!(frame.rect() == source, "source dimensions changed; select the pane again");
                    region
                } else { frame.rect() };
                let (frame, view) = fit_peer(frame, view, format)?;
                let Some(patch) = encoder.update(&frame, &previous, view, format != PixelFormat::Basic)? else { continue };
                previous = frame;
                last_view = view;
                patch
            }
            _ = time::sleep_until(refresh_at), if flight.pending.is_empty() && encoder.needs_refresh => {
                if frames.has_changed()? { continue; }
                encoder.refresh(&previous, last_view)?
            }
            _ = tick.tick() => {
                timeout(TIMEOUT, async {
                    out.write_u32(0).await?;
                    out.flush().await
                }).await??;
                status(stats.label(last_tick.elapsed().as_secs_f64()))?;
                last_tick = Instant::now();
                continue;
            }
        };
        let sent = Instant::now();
        patch.send(&mut out).await?;
        last_activity = Instant::now();
        refresh_at = last_activity + Duration::from_millis(250);
        stats.add(&patch);
        flight.note_sent(sent, patch.data.len());
    }
}

// Apply the previous protocol's limit to the selected pane, in its own coordinates.
fn fit_peer(frame: Arc<Frame>, view: Rect, format: PixelFormat) -> Result<(Arc<Frame>, Rect)> {
    let edge = view.w.max(view.h);
    let limit = crate::pixels::LEGACY_MAX;
    if format == PixelFormat::Uhd || edge <= limit {
        return Ok((frame, view));
    }
    let pane = if view == frame.rect() {
        frame
    } else {
        Arc::new(frame.crop(view)?)
    };
    let area = Rect {
        x: 0,
        y: 0,
        w: (view.w * limit / edge).max(1),
        h: (view.h * limit / edge).max(1),
    };
    Ok((
        Arc::new(crate::render::resize(&pane, area.w, area.h, area)),
        area,
    ))
}

pub async fn view<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    io: tokio_rustls::client::TlsStream<S>,
    wire: comms::Wire,
    draw: impl FnMut(&Frame, Option<&Patch>, Option<String>) -> Result<()>,
) -> Result<()> {
    let protocol = io.get_ref().1.alpn_protocol();
    let format = PixelFormat::negotiated(protocol);
    let redraw = wire.redraw.clone();
    if peer::supports_comms(protocol) {
        comms::session(io, wire, |screen| view_pixels(screen, format, redraw, draw)).await
    } else {
        view_pixels(io, format, redraw, draw).await
    }
}

async fn view_pixels(
    io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    format: PixelFormat,
    mut redraw: watch::Receiver<()>,
    mut draw: impl FnMut(&Frame, Option<&Patch>, Option<String>) -> Result<()>,
) -> Result<()> {
    let (mut input, mut acknowledgements) = tokio::io::split(io);
    // Decrypt the next update while the terminal paints. Reserve space first so
    // a slow terminal can only have one extra update waiting in this process.
    let (updates, mut ready) = tokio::sync::mpsc::channel(1);
    let mut reader = tokio::task::JoinSet::new();
    reader.spawn(async move {
        while let Ok(slot) = updates.reserve().await {
            let patch = Patch::read(&mut input, format == PixelFormat::Uhd).await?;
            if let Some(p) = &patch {
                ensure!(
                    (!p.zstd || matches!(format, PixelFormat::Zstd | PixelFormat::Uhd))
                        && (p.shift == 0 || format != PixelFormat::Basic),
                    "unnegotiated pixel format"
                );
            }
            slot.send(patch);
        }
        Ok::<(), anyhow::Error>(())
    });
    let mut canvas = Frame::default();
    let mut stats = Stats::default();
    let mut last = Instant::now();
    let mut last_feedback = last;
    let mut redraw_open = true;
    loop {
        let ack = tokio::select! {
            update = ready.recv() => {
                let Some(patch) = update else { break };
                if let Some(p) = &patch {
                    canvas.apply(p)?;
                    stats.add(p);
                }
                let status = (last.elapsed() >= Duration::from_secs(1)).then(|| {
                    let label = stats.label(last.elapsed().as_secs_f64());
                    last = Instant::now();
                    label
                });
                draw(&canvas, patch.as_ref(), status)?;
                u8::from(patch.is_some())
            }
            result = redraw.changed(), if redraw_open => {
                redraw_open = result.is_ok();
                if redraw_open && canvas.w > 0 {
                    draw(&canvas, None, None)?;
                }
                continue;
            }
            // A sender may still be transferring the first large update.
            _ = time::sleep_until(last_feedback + TIMEOUT / 3) => 0,
        };
        timeout(TIMEOUT, async {
            acknowledgements.write_u8(ack).await?;
            acknowledgements.flush().await
        })
        .await??;
        last_feedback = Instant::now();
    }
    reader.join_next().await.context("viewer reader exited")??
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice;

    #[test]
    fn older_viewers_get_the_selected_pane_at_their_supported_size() -> Result<()> {
        let f = Arc::new(Frame {
            w: 3840,
            h: 100,
            rgb: vec![40; 3840 * 100 * 3],
        });
        let narrow: Rect = "3000,0,600,40".parse()?;
        let (same, view) = fit_peer(f.clone(), narrow, PixelFormat::Zstd)?;
        assert!(Arc::ptr_eq(&f, &same) && view == narrow);
        let wide: Rect = "48,10,3072,60".parse()?;
        let (small, view) = fit_peer(f.clone(), wide, PixelFormat::Zstd)?;
        assert_eq!(view, small.rect());
        assert_eq!((view.w, view.h), (2560, 50));
        assert!(small.rgb.iter().all(|&v| v == 40));
        let (uhd, view) = fit_peer(f.clone(), f.rect(), PixelFormat::Uhd)?;
        assert!(Arc::ptr_eq(&f, &uhd) && view == f.rect());
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn missing_frame_bytes_time_out_even_while_sending_keepalives() -> Result<()> {
        let (viewer, mut stalled_sender) = tokio::io::duplex(128);
        stalled_sender.write_u32(100).await?; // The rest of the frame header never arrives.
        let (_redraw, changes) = watch::channel(());
        let start = Instant::now();
        let err = view_pixels(viewer, PixelFormat::Zstd, changes, |_, _, _| Ok(()))
            .await
            .unwrap_err();
        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::TimedOut
        );
        assert!((TIMEOUT..TIMEOUT + Duration::from_secs(1)).contains(&start.elapsed()));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_large_frame_can_take_longer_than_the_idle_timeout() -> Result<()> {
        let mut state = 1u32;
        let frame = Arc::new(Frame {
            w: 160,
            h: 160,
            rgb: (0..160 * 160 * 3)
                .map(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    (state >> 24) as u8
                })
                .collect(),
        });
        let (_capture, frames) = watch::channel(Some(frame.clone()));
        let (sender, near) = tokio::io::duplex(4096);
        let (far, viewer) = tokio::io::duplex(4096);
        let (mut from_sender, mut to_sender) = tokio::io::split(near);
        let (mut from_viewer, mut to_viewer) = tokio::io::split(far);
        // Deliver 4 KiB/sec with a responsive return path, as on a slow uplink.
        let forward = async {
            let mut buf = [0; 4096];
            loop {
                let n = from_sender.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                time::sleep(Duration::from_secs(1)).await;
                to_viewer.write_all(&buf[..n]).await?;
            }
            std::io::Result::Ok(())
        };
        let (host_ui, host_wire) = comms::channels(voice::Format::Screen);
        let (viewer_ui, viewer_wire) = comms::channels(voice::Format::Screen);
        let (painted, mut frames_drawn) = tokio::sync::mpsc::channel(1);
        let start = Instant::now();
        tokio::select! {
            result = forward => anyhow::bail!("screen link ended: {result:?}"),
            result = tokio::io::copy(&mut from_viewer, &mut to_sender) => anyhow::bail!("return link ended: {result:?}"),
            result = comms::session(sender, host_wire, |io| send_pixels(io, frames, None, 120, PixelFormat::Zstd, Content::Auto, |_| Ok(()))) => anyhow::bail!("sender ended: {result:?}"),
            result = comms::session(viewer, viewer_wire, |io| view_pixels(io, PixelFormat::Zstd, viewer_ui.redraw.subscribe(), |received, patch, _| {
                if patch.is_some() {
                    ensure!(received.rgb == frame.rgb, "corrupt frame");
                    painted.try_send(())?;
                }
                Ok(())
            })) => anyhow::bail!("viewer ended: {result:?}"),
            Some(()) = frames_drawn.recv() => {}
            _ = time::sleep(Duration::from_secs(90)) => anyhow::bail!("frame stalled"),
        }
        drop(host_ui);
        assert!(start.elapsed() > TIMEOUT);
        Ok(())
    }

    #[test]
    fn queued_acknowledgements_cause_one_backoff() -> Result<()> {
        let mut window = FrameWindow::new(120);
        let start = Instant::now();
        window.note_sent(start, 100_000);
        window.note_sent(start + Duration::from_millis(8), 100_000);
        window.acknowledge(start + Duration::from_millis(80))?;
        window.note_sent(start + Duration::from_millis(80), 100_000);
        window.acknowledge(start + Duration::from_millis(128))?;
        let reduced = window.limit;
        assert_eq!(reduced, 2);
        window.note_sent(start + Duration::from_millis(129), 100_000);
        window.acknowledge(start + Duration::from_millis(205))?;
        assert_eq!(window.limit, reduced);
        window.note_sent(start + Duration::from_millis(205), 100_000);
        window.acknowledge(start + Duration::from_millis(213))?;
        assert_eq!(window.limit, 3);
        window.note_sent(start + Duration::from_millis(215), 100_000);
        window.acknowledge(start + Duration::from_millis(288))?;
        assert_eq!(window.limit, 3);
        window.acknowledge(start + Duration::from_millis(297))?;
        assert_eq!(window.limit, 4);
        Ok(())
    }

    #[test]
    fn frame_window_fills_a_long_link_and_shrinks_when_the_viewer_stalls() -> Result<()> {
        for (fps, tick_ms, expected_window) in [(120, 8, 11), (240, 4, 21)] {
            let mut window = FrameWindow::new(fps);
            let start = Instant::now();
            let rtt = Duration::from_millis(80);
            let mut steady_frames = 0;
            for ms in 0..1000 {
                let now = start + Duration::from_millis(ms);
                if window
                    .pending
                    .front()
                    .is_some_and(|frame| now - frame.started >= rtt)
                {
                    window.acknowledge(now)?;
                }
                if ms % tick_ms == 0 && window.pending.len() < window.limit {
                    window.note_sent(now, 1024);
                    steady_frames += usize::from(ms >= 600);
                }
            }
            assert_eq!(steady_frames, 400 / tick_ms as usize);
            assert_eq!(window.limit, expected_window);
            let stalled = start + Duration::from_secs(2);
            while !window.pending.is_empty() {
                window.acknowledge(stalled)?;
            }
            assert_eq!(window.limit, 1);
            window.note_sent(stalled, 1024);
            window.acknowledge(stalled + rtt)?;
            assert_eq!(window.limit, 2);
            assert!(window.acknowledge(stalled + rtt).is_err());
        }
        Ok(())
    }
}
