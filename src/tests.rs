use super::*;
use crate::pixels::Patch;
use crate::voice::Format::{Chat, Screen};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex},
    sync::watch as channel,
};
use tokio_rustls::rustls::ProtocolVersion;

fn wave(t: f64) -> Frame {
    wave_frame(&wave_background(640, 300), t)
}

#[test]
fn high_refresh_cli() {
    assert!(matches!(
        Cli::try_parse_from(["xx", "share"]).unwrap().cmd,
        Some(Action::Share(Share { edge: 3840, .. }))
    ));
    assert!(Cli::try_parse_from(["xx", "share", "--edge", "3841"]).is_err());
    assert!(Cli::try_parse_from(["xx", "share", "--video", "--lossless"]).is_err());
    for command in ["share", "demo"] {
        for (args, expected) in [
            (vec![], 120),
            (vec!["--fps", "1"], 1),
            (vec!["--fps", "240"], 240),
        ] {
            let cli = Cli::try_parse_from(["xx", command].into_iter().chain(args)).unwrap();
            match cli.cmd.unwrap() {
                Action::Share(Share { fps, .. }) | Action::Demo { fps } => {
                    assert_eq!(fps, expected)
                }
                _ => unreachable!(),
            }
        }
        for value in ["0", "241"] {
            assert!(Cli::try_parse_from(["xx", command, "--fps", value]).is_err());
        }
    }
}

#[test]
fn encoder_compares_only_the_selected_pane() -> Result<()> {
    let first = wave(0.);
    let pane: Rect = "57,29,87,65".parse()?;
    let mut encoder = crate::pixels::Encoder::new();
    let mut canvas = Frame::default();
    canvas.apply(
        &encoder
            .update(&first, &Frame::default(), pane, true)?
            .unwrap(),
    )?;
    let mut next = first.clone();
    for y in pane.y..pane.y + pane.h {
        next.rgb[(y * next.w + pane.x - 1) * 3] ^= 255;
        next.rgb[(y * next.w + pane.x + pane.w) * 3] ^= 255;
    }
    assert!(encoder.update(&next, &first, pane, true)?.is_none());
    for (x, y) in [(pane.x, pane.y), (pane.x + pane.w - 1, pane.y + pane.h - 1)] {
        let prev = next.clone();
        next.rgb[(y * next.w + x) * 3] ^= 255;
        let p = encoder.update(&next, &prev, pane, true)?.unwrap();
        assert_eq!(p.r.y, y - pane.y);
        assert!(p.r.inside(pane.w, pane.h) && p.r.h == 1 && p.r.w <= 16);
        canvas.apply(&p)?;
        assert_eq!(canvas.rgb, next.crop(pane)?.rgb);
    }
    Ok(())
}

#[tokio::test]
async fn scroll_prediction_is_lossless_in_both_directions() -> Result<()> {
    let mut initial = wave(0.);
    let mut seed = 11u32;
    for byte in &mut initial.rgb {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *byte = (seed >> 24) as u8;
    }
    let pane: Rect = "15,17,530,251".parse()?;
    let mut encoder = crate::pixels::Encoder::new();
    for shift in [-19i16, 13] {
        let mut next = initial.clone();
        let row_bytes = next.w * 3;
        next.rgb
            .rotate_left((isize::from(shift).rem_euclid(next.h as isize) as usize) * row_bytes);
        // Scrolling can also reveal new text and move a cursor.
        next.rgb[(82 * next.w + 35) * 3] ^= 127;
        let mut canvas = initial.crop(pane)?;
        let patch = encoder.update(&next, &initial, pane, true)?.unwrap();
        assert_eq!(patch.shift, shift);
        let legacy = encoder.update(&next, &initial, pane, false)?.unwrap();
        assert_eq!(legacy.shift, 0);
        assert!(patch.data.len() < legacy.data.len() / 4);
        let mut wire = Vec::new();
        patch.send(&mut wire).await?;
        let p = Patch::read(&mut &wire[..], false).await?.unwrap();
        assert!(Frame::default().apply(&p).is_err());
        canvas.apply(&p)?;
        assert_eq!(canvas.rgb, next.crop(pane)?.rgb);
        let mut d = crate::render::Renderer::new(Mode::Kitty);
        let size = termina::WindowSize {
            cols: 80,
            rows: 24,
            pixel_width: None,
            pixel_height: None,
        };
        d.draw(&mut std::io::sink(), size, &initial.crop(pane)?, None)?;
        let mut actual = Vec::new();
        d.draw(&mut actual, size, &canvas, Some(&p))?;
        let mut raw = Vec::new();
        d.draw(&mut raw, size, &canvas, Some(&legacy))?;
        assert_eq!(actual, raw);
        // An invalid displacement is rejected before the payload reaches the decoder.
        wire[16..18].copy_from_slice(&i16::MIN.to_be_bytes());
        assert!(Patch::read(&mut &wire[..], false).await.is_err());
    }
    Ok(())
}

#[test]
fn lossless_bounded_updates() -> Result<()> {
    let mut first = wave(0.);
    let mut canvas = Frame::default();
    canvas.apply(&first.encode(first.rect())?)?;
    assert_eq!(canvas.rgb, first.rgb);
    assert!(canvas.changed(&first, canvas.rect()).is_none());
    for i in 0..64 {
        let at = (53 + i * 963) % first.rgb.len();
        first.rgb[at] ^= 255;
        let r = first.changed(&canvas, first.rect()).unwrap();
        assert_eq!(r.h, 1);
        assert!(r.w <= 32);
        let p = first.encode(r)?;
        canvas.apply(&p)?;
        assert_eq!(canvas.rgb, first.rgb);
    }
    let mut p = first.encode(first.rect())?;
    p.data.pop();
    assert!(canvas.apply(&p).is_err());
    let mut p = first.encode(first.rect())?;
    p.r = Rect {
        x: 0,
        y: 0,
        w: 1,
        h: 1,
    };
    assert!(canvas.apply(&p).is_err());
    assert!("35,20,15,7".parse::<Rect>().is_ok());
    assert!("1,0,0,10".parse::<Rect>().is_err());
    Ok(())
}

#[tokio::test]
async fn pinned_identity_and_viewer_credential() -> Result<()> {
    let host = Host::new("[::1]:4321".into())?;
    let s = host.ticket.encode();
    assert_eq!(Invite::parse(&s)?.encode(), s);
    for i in [0, 60] {
        let (token, part) = s.rsplit_once('/').unwrap();
        let mut bytes = part.as_bytes().to_vec();
        bytes[i] = if bytes[i] == b'A' { b'B' } else { b'A' };
        let wrong = Invite::parse(&format!("{token}/{}", String::from_utf8(bytes)?))?;
        let (a, b) = duplex(65536);
        let (server, client) = tokio::join!(host.accept_stream(a), peer::connect(&wrong, b));
        assert!(server.is_err() && client.is_err());
    }
    Ok(())
}

#[test]
fn piped_invitation_handles_windows_line_endings_and_rejects_extra_text() -> Result<()> {
    let ticket = Host::new("192.0.2.1:4321".into())?.ticket.encode();
    let (prefix, token) = ticket.rsplit_once('/').unwrap();
    let wrapped = format!("{prefix}/{}\r\n  {}\r\n", &token[..54], &token[54..]);
    assert_eq!(Invite::from_stdin(wrapped.as_bytes())?.encode(), ticket);
    for invalid in [
        String::new(),
        ticket[..ticket.len() - 1].into(),
        format!("{ticket}\r\n{ticket}"),
        format!("{ticket}{}", " ".repeat(Invite::MAX_INPUT)),
    ] {
        assert!(Invite::from_stdin(invalid.as_bytes()).is_err());
    }
    Ok(())
}
#[tokio::test(start_paused = true)]
async fn direct_chat_authenticates_and_stays_live_without_a_screen() -> Result<()> {
    let host = Host::chat("127.0.0.1:4321".into())?;
    let (a, b) = duplex(4096);
    let (sender, client) = tokio::join!(host.accept_stream(a), peer::connect(&host.ticket, b));
    let (sender, client) = (sender?, client?);
    assert_eq!(
        sender.get_ref().1.alpn_protocol(),
        Some(peer::CHAT_PROTOCOL)
    );
    assert_eq!(
        client.get_ref().1.protocol_version(),
        Some(ProtocolVersion::TLSv1_3)
    );
    let (mut one, host_wire) = comms::channels(Chat);
    let (mut two, client_wire) = comms::channels(Chat);
    let host_task = tokio::spawn(comms::chat(sender.into(), host_wire));
    let client_task = tokio::spawn(comms::chat(client.into(), client_wire));
    // More than one inactivity deadline passes while the peers have nothing to say.
    time::sleep(stream::TIMEOUT * 3).await;
    for (out, dest) in [
        (&one.outgoing, &mut two.incoming),
        (&two.outgoing, &mut one.incoming),
    ] {
        let text = String::from("hello 👋");
        out.try_send(comms::Message::Chat(text.clone()))?;
        assert_eq!(
            timeout(Duration::from_secs(2), dest.recv()).await?,
            Some(comms::Message::Chat(text))
        );
    }
    for (out, dest) in [
        (&one.outgoing, &mut two.incoming),
        (&two.outgoing, &mut one.incoming),
    ] {
        out.try_send(comms::Message::Mic(true))?;
        assert_eq!(dest.recv().await, Some(comms::Message::Mic(true)));
        let capture: Vec<u8> = (0..crate::voice::Format::Chat.bytes())
            .map(|i| i as u8)
            .collect();
        out.try_send(comms::Message::Voice(capture.clone()))?;
        assert_eq!(dest.recv().await, Some(comms::Message::Voice(capture)));
        assert!(
            out.try_send(comms::Message::Voice(vec![0; comms::VOICE_BYTES]))
                .is_err()
        );
    }
    client_task.abort();
    assert!(timeout(Duration::from_secs(2), host_task).await??.is_err());
    // A screen-only client cannot consume a chat session as a video stream.
    let (a, b) = duplex(4096);
    let (host_result, old_client) = tokio::join!(
        host.accept_stream(a),
        peer::connect_with_protocols(&host.ticket, b, vec![peer::COMMS_PROTOCOL.to_vec()])
    );
    assert!(host_result.is_err() && old_client.is_err());
    Ok(())
}
async fn connected_pair(
    protocol: &[u8],
) -> Result<(
    tokio_rustls::server::TlsStream<DuplexStream>,
    tokio_rustls::client::TlsStream<DuplexStream>,
)> {
    let host = Host::new("127.0.0.1:4321".into())?;
    let (a, b) = duplex(128 * 1024);
    let (server, client) = tokio::join!(
        host.accept_stream(a),
        peer::connect_with_protocols(&host.ticket, b, vec![protocol.to_vec()])
    );
    Ok((server?, client?))
}

#[tokio::test]
async fn encrypted_crop_and_disconnect() -> Result<()> {
    for host_ends in [false, true] {
        let (server, client) = connected_pair(peer::COMMS_PROTOCOL).await?;
        assert_eq!(
            client.get_ref().1.alpn_protocol(),
            Some(peer::COMMS_PROTOCOL)
        );
        assert_eq!(
            client.get_ref().1.protocol_version(),
            Some(ProtocolVersion::TLSv1_3)
        );
        let f = wave(0.);
        let mut next = f.clone();
        next.rgb[(41 * f.w + 80) * 3] ^= 255;
        let crop: Rect = "21,32,180,120".parse()?;
        let bounds = f.rect();
        let expected = [f.crop(crop)?, next.crop(crop)?];
        let (tx, rx) = channel::channel(Some(Arc::new(f)));
        let server = tokio::spawn(stream::send(
            server,
            rx,
            Some((crop, bounds)),
            60,
            Content::Auto,
            comms::channels(Screen).1,
            |_| Ok(()),
        ));
        let mut count = 0;
        let mut tx = Some(tx);
        let end = timeout(
            Duration::from_secs(2),
            stream::view(client, comms::channels(Screen).1, |f, p, _| {
                if let Some(p) = p {
                    ensure!(
                        f.rgb == expected[count].rgb,
                        "different pixels from selected pane"
                    );
                    count += 1;
                    if count == 1 {
                        tx.as_ref()
                            .unwrap()
                            .send_replace(Some(Arc::new(next.clone())));
                    } else {
                        assert!(p.r.w <= 32 && p.r.h == 1);
                        if host_ends {
                            tx.take();
                        } else {
                            anyhow::bail!("viewer quit")
                        }
                    }
                }
                Ok(())
            }),
        )
        .await?;
        assert!(end.is_err());
        assert_eq!(count, 2);
        assert!(timeout(Duration::from_secs(1), server).await??.is_err());
    }
    Ok(())
}
#[tokio::test(start_paused = true)]
async fn paused_video_restores_the_exact_frame_without_another_capture() -> Result<()> {
    let source = Arc::new(wave(0.));
    let (_capture, frames) = channel::channel(Some(source.clone()));
    let (server, client) = connected_pair(peer::UHD_PROTOCOL).await?;
    let sender = tokio::spawn(stream::send(
        server,
        frames,
        None,
        120,
        Content::Video,
        comms::channels(Screen).1,
        |_| Ok(()),
    ));
    let mut seen = 0;
    let result = stream::view(client, comms::channels(Screen).1, |frame, patch, _| {
        if let Some(p) = patch {
            seen += 1;
            if seen == 1 {
                assert!(p.jpeg);
            } else {
                assert!(!p.jpeg && frame.rgb == source.rgb);
                anyhow::bail!("refreshed");
            }
        }
        Ok(())
    })
    .await;
    sender.abort();
    assert_eq!(result.unwrap_err().to_string(), "refreshed");
    Ok(())
}

#[tokio::test]
async fn slow_viewer_skips_stale_frames() -> Result<()> {
    let f = wave(0.);
    let (tx, rx) = channel::channel(Some(Arc::new(f)));
    let (a, mut b) = connected_pair(peer::PIXEL_PROTOCOL).await?;
    let server = tokio::spawn(stream::send(
        a,
        rx,
        None,
        60,
        Content::Auto,
        comms::channels(Screen).1,
        |_| Ok(()),
    ));
    let mut canvas = Frame::default();
    for i in 1..=2 {
        canvas.apply(&Patch::read(&mut b, false).await?.unwrap())?;
        tx.send_replace(Some(Arc::new(wave(f64::from(i)))));
    }
    let latest = wave(7.);
    tx.send_replace(Some(Arc::new(latest.clone())));
    assert!(
        timeout(Duration::from_millis(50), b.read_u8())
            .await
            .is_err()
    );
    b.write_u8(1).await?;
    b.flush().await?;
    canvas.apply(&Patch::read(&mut b, false).await?.unwrap())?;
    assert_eq!(canvas.rgb, latest.rgb);
    drop(b);
    assert!(server.await?.is_err());
    Ok(())
}

#[tokio::test]
async fn loopback_single_use() -> Result<()> {
    let ln = match TcpListener::bind("127.0.0.1:0").await {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("TCP listener unavailable here: {e}");
            return Ok(());
        }
        r => r?,
    };
    let addr = ln.local_addr()?;
    let host = Host::new(addr.to_string())?;
    let stalled = TcpStream::connect(addr).await?;
    let raw = TcpStream::connect(addr).await?;
    let (s, c) = tokio::join!(host.accept(ln), peer::connect(&host.ticket, raw));
    let mut s = s?;
    let mut c = c?;
    assert!(TcpStream::connect(addr).await.is_err());
    s.write_all(b"pixel").await?;
    s.flush().await?;
    let mut data = [0; 5];
    c.read_exact(&mut data).await?;
    assert_eq!(&data, b"pixel");
    drop(stalled);
    Ok(())
}

#[test]
fn kitty_multichunk_edits_keep_the_root_frame() -> Result<()> {
    use crate::render::{Mode, Renderer};
    let mut f = wave(0.);
    let mut d = Renderer::new(Mode::Kitty);
    let mut out = Vec::new();
    let size = termina::WindowSize {
        cols: 80,
        rows: 24,
        pixel_width: Some(800),
        pixel_height: Some(480),
    };
    d.draw(&mut out, size, &f, Some(&f.encode(f.rect())?))?;
    let r = Rect {
        x: 2,
        y: 30,
        w: 500,
        h: 40,
    };
    let mut seed = 37u32;
    for byte in &mut f.rgb {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *byte = (seed >> 24) as u8;
    }
    let p = f.encode(r)?;
    assert!(p.data.len() > 3072);
    out.clear();
    d.draw(&mut out, size, &f, Some(&p))?;
    let output = std::str::from_utf8(&out)?;
    let chunks: Vec<_> = output.split("\x1b_G").skip(1).collect();
    assert!(chunks.len() > 1);
    for chunk in chunks {
        assert!(chunk.split(';').next().unwrap().contains(",r=1,x=2,y=30,"))
    }
    out.clear();
    d.draw(&mut out, size, &f, Some(&f.encode(f.rect())?))?;
    assert!(out.starts_with(b"\x1b[?2026h\x1b_Ga=f,"));
    Ok(())
}

#[test]
fn terminal_fallbacks_repaint_only_the_changed_cells() -> Result<()> {
    use crate::render::Renderer;
    let size = termina::WindowSize {
        cols: 8,
        rows: 6,
        pixel_width: Some(64),
        pixel_height: Some(96),
    };
    let initial = Frame {
        w: 64,
        h: 64,
        rgb: vec![0; 64 * 64 * 3],
    };
    let area: Rect = "24,16,8,16".parse()?;
    let mut next = initial.clone();
    for y in 16..32 {
        for x in 24..32 {
            next.rgb[(y * next.w + x) * 3] = 255;
        }
    }
    let patch = next.encode(area)?;
    for mode in [Mode::Sixel, Mode::Blocks] {
        let mut d = Renderer::new(mode);
        let mut out = Vec::new();
        d.draw(&mut out, size, &initial, None)?;
        out.clear();
        d.draw(&mut out, size, &next, Some(&patch))?;
        let s = std::str::from_utf8(&out)?;
        assert!(s.starts_with("\x1b[3;4H"));
        if mode == Mode::Sixel {
            assert!(s.contains("q\"1;1;8;16#0;2;100;0;0#0!8~$-#0!8~$-#0!8N$"));
        } else {
            assert!(s.contains("38;2;255;0;0m") && s.contains("48;2;255;0;0m"));
            assert_eq!(s.matches('▀').count(), 1);
        }
        let unknown = termina::WindowSize {
            pixel_width: None,
            pixel_height: None,
            ..size
        };
        d.draw(&mut out, unknown, &next, None)?;
        out.clear();
        d.draw(&mut out, unknown, &next, Some(&patch))?;
        if mode == Mode::Sixel {
            assert!(std::str::from_utf8(&out)?.contains("q\"1;1;64;64#"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn encrypted_chat_and_voice_during_an_idle_share() -> Result<()> {
    use comms::Message;
    let (server, client) = connected_pair(peer::COMMS_PROTOCOL).await?;
    let frame = Arc::new(wave(0.));
    let (_capture, frames) = channel::channel(Some(frame.clone()));
    let (mut host_ui, host_wire) = comms::channels(Screen);
    let (mut viewer_ui, viewer_wire) = comms::channels(Screen);
    let mut sender = tokio::task::JoinSet::new();
    sender.spawn(stream::send(
        server,
        frames,
        None,
        120,
        Content::Auto,
        host_wire,
        |_| Ok(()),
    ));
    let (paint, mut painted) = tokio::sync::mpsc::unbounded_channel();
    let mut viewer = tokio::task::JoinSet::new();
    viewer.spawn(stream::view(client, viewer_wire, move |f, p, _| {
        ensure!(f.rgb == frame.rgb, "screen pixels changed");
        paint.send(p.is_some())?;
        Ok(())
    }));
    timeout(Duration::from_secs(3), async {
        assert_eq!(painted.recv().await, Some(true));
        viewer_ui.redraw.send_replace(());
        assert_eq!(painted.recv().await, Some(false));
        for (origin, dest, name) in [
            (&host_ui.outgoing, &mut viewer_ui.incoming, "sender"),
            (&viewer_ui.outgoing, &mut host_ui.incoming, "viewer"),
        ] {
            let text = format!("hello from {name} 👋");
            let voice = vec![name.as_bytes()[0]; comms::VOICE_BYTES];
            origin.try_send(Message::Chat(text.clone()))?;
            assert_eq!(dest.recv().await, Some(Message::Chat(text)));
            origin.try_send(Message::Mic(true))?;
            assert_eq!(dest.recv().await, Some(Message::Mic(true)));
            origin.try_send(Message::Voice(voice.clone()))?;
            assert_eq!(dest.recv().await, Some(Message::Voice(voice)));
            origin.try_send(Message::Mic(false))?;
            assert_eq!(dest.recv().await, Some(Message::Mic(false)));
        }
        viewer.shutdown().await;
        assert!(sender.join_next().await.unwrap()?.is_err());
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "release benchmark: cargo test --release hd_cursor_latency -- --ignored --nocapture"]
async fn hd_cursor_latency() -> Result<()> {
    let mut off = wave_frame(&wave_background(1920, 1080), 0.);
    if let Some(path) = std::env::var_os("XX_BENCH_RGB") {
        let rgb = std::fs::read(path)?;
        ensure!(rgb.len() == off.rgb.len(), "expected 1920x1080 RGB input");
        off.rgb = rgb;
    }
    let mut on = off.clone();
    for y in 600..617 {
        let start = (y * on.w + 800) * 3;
        for value in &mut on.rgb[start..start + 9 * 3] {
            *value ^= 255;
        }
    }
    let frames = [Arc::new(off), Arc::new(on)];
    let (tx, rx) = channel::channel(Some(frames[0].clone()));
    let (server, client) = connected_pair(peer::COMMS_PROTOCOL).await?;
    let sender = tokio::spawn(stream::send(
        server,
        rx,
        None,
        120,
        Content::Auto,
        comms::channels(Screen).1,
        |_| Ok(()),
    ));
    let size = termina::WindowSize {
        cols: 192,
        rows: 56,
        pixel_width: Some(1920),
        pixel_height: Some(1120),
    };
    let mut renderer = render::Renderer::new(Mode::Iterm);
    let mut output = Vec::new();
    let mut samples = Vec::new();
    let mut bytes = 0;
    let mut start = Instant::now();
    let mut index = 0;
    let viewer = stream::view(client, comms::channels(Screen).1, |frame, patch, _| {
        if patch.is_none() {
            return Ok(());
        }
        output.clear();
        renderer.draw(&mut output, size, frame, patch)?;
        if index > 8 {
            samples.push(start.elapsed());
            bytes += output.len();
        }
        ensure!(frame.rgb == frames[index % 2].rgb, "wrong decoded pixels");
        if samples.len() == 100 {
            anyhow::bail!("benchmark complete");
        }
        index += 1;
        start = Instant::now();
        tx.send_replace(Some(frames[index % 2].clone()));
        Ok(())
    });
    let result = timeout(Duration::from_secs(15), viewer).await?;
    sender.abort();
    assert_eq!(result.unwrap_err().to_string(), "benchmark complete");
    samples.sort_unstable();
    println!(
        "1080p cursor, publish to iTerm command buffer: median {} us, p95 {} us, {} bytes/update",
        ((samples[49] + samples[50]) / 2).as_micros(),
        samples[94].as_micros(),
        bytes / samples.len()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "release benchmark: set XX_MOTION_RGB to consecutive packed RGB frames"]
async fn movie_throughput() -> Result<()> {
    use std::io::Read;
    let w: usize = std::env::var("XX_MOTION_WIDTH")
        .unwrap_or_else(|_| "3840".into())
        .parse()?;
    let h = w * 9 / 16;
    let mut input = std::fs::File::open(std::env::var("XX_MOTION_RGB")?)?;
    let mut source = Vec::new();
    for _ in 0..12 {
        let mut rgb = vec![0; w * h * 3];
        input.read_exact(&mut rgb)?;
        source.push(Arc::new(Frame { w, h, rgb }));
    }
    let legacy = std::env::var_os("XX_MOTION_LEGACY").is_some();
    let protocol = if legacy {
        peer::COMMS_PROTOCOL
    } else {
        peer::UHD_PROTOCOL
    };
    let (server, client) = connected_pair(protocol).await?;
    let (tx, rx) = channel::channel(Some(source[0].clone()));
    let sender = tokio::spawn(stream::send(
        server,
        rx,
        None,
        120,
        Content::Auto,
        comms::channels(Screen).1,
        |_| Ok(()),
    ));
    let size = termina::WindowSize {
        cols: (w / 10) as u16,
        rows: (h / 20 + 2) as u16,
        pixel_width: Some(w as u16),
        pixel_height: Some((h + 40) as u16),
    };
    let mode = match std::env::var("XX_MOTION_RENDERER").as_deref() {
        Ok("sixel") => Mode::Sixel,
        Ok("kitty") => Mode::Kitty,
        _ => Mode::Iterm,
    };
    let mut renderer = render::Renderer::new(mode);
    let mut output = Vec::new();
    let mut sizes = Vec::new();
    let mut samples = Vec::new();
    let mut start = Instant::now();
    let mut index = 0;
    let mut jpeg = 0;
    let mut error = 0_u64;
    let viewer = stream::view(client, comms::channels(Screen).1, |frame, patch, _| {
        let Some(p) = patch else { return Ok(()) };
        output.clear();
        renderer.draw(&mut output, size, frame, Some(p))?;
        let elapsed = start.elapsed();
        ensure!((frame.w, frame.h) == (w, h), "resolution changed");
        if index >= 4 {
            samples.push(elapsed);
            sizes.push(p.data.len());
            jpeg += usize::from(p.jpeg);
            let reference = &source[index % source.len()].rgb;
            for i in (0..reference.len()).step_by(499) {
                let diff = i32::from(frame.rgb[i]) - i32::from(reference[i]);
                error += (diff * diff) as u64;
            }
        }
        if samples.len() >= 48 {
            anyhow::bail!("benchmark complete");
        }
        index += 1;
        start = Instant::now();
        tx.send_replace(Some(source[index % source.len()].clone()));
        Ok(())
    });
    let result = timeout(Duration::from_secs(90), viewer).await?;
    sender.abort();
    assert_eq!(result.unwrap_err().to_string(), "benchmark complete");
    let fps = samples.len() as f64 / samples.iter().sum::<Duration>().as_secs_f64();
    samples.sort_unstable();
    let mse = error as f64 / ((w * h * 3).div_ceil(499) * samples.len()) as f64;
    assert!(mse < 64., "pixel error {mse}");
    println!(
        "{w}x{h} TLS to {mode:?} output, {fps:.1} fps sequential, median {:.2} ms, p95 {:.2} ms, {} bytes/frame, {jpeg}/{} JPEG frames, {:.1} dB RGB PSNR",
        samples[24].as_secs_f64() * 1e3,
        samples[45].as_secs_f64() * 1e3,
        sizes.iter().sum::<usize>() / sizes.len(),
        samples.len(),
        10. * (255_f64.powi(2) / mse).log10()
    );
    Ok(())
}
