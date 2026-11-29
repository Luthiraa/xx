mod capture;
mod comms;
mod peer;
mod pixels;
mod render;
mod session;
mod stream;
mod ui;
mod voice;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use peer::{Host, Invite};
use pixels::{Content, Frame, Rect};
use render::Mode;
use std::{io::IsTerminal, sync::Arc, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    time::{self, Instant, timeout},
};
use ui::{Input, Ui};

#[derive(Parser)]
#[command(
    name = "xx",
    version,
    about = "Private terminal chat, voice calls and screen sharing"
)]
struct Cli {
    #[arg(long, value_enum, global = true, default_value = "auto")]
    renderer: Mode,
    #[command(subcommand)]
    cmd: Option<Action>,
}
#[derive(Subcommand)]
enum Action {
    /// Open a private chat with optional voice.
    Chat(Listen),
    /// Select a terminal window and invite one viewer.
    Share(Share),
    /// Join using a private invitation from the hidden prompt or piped stdin.
    Join,
    /// List the window IDs available for sharing.
    Windows,
    /// Run both encrypted endpoints locally with an animated test image.
    Demo {
        /// Animation rate in frames per second (1–240).
        #[arg(long, default_value_t = capture::DEFAULT_FPS, value_parser = capture::parse_fps)]
        fps: u32,
    },
}
#[derive(Args)]
struct Share {
    /// Choose a rectangle in a local pixel preview.
    #[arg(long, conflicts_with = "crop")]
    pane: bool,
    /// Fixed pane rectangle in capture pixels, X,Y,W,H.
    #[arg(long)]
    crop: Option<Rect>,
    /// Select a window ID from xx windows.
    #[arg(long)]
    window: Option<String>,
    #[command(flatten)]
    network: Listen,
    /// Maximum capture rate in frames per second (1–240).
    #[arg(long, default_value_t = capture::DEFAULT_FPS, value_parser = capture::parse_fps)]
    fps: u32,
    /// Optimize continuous video playback in the selected window or pane.
    #[arg(long, conflicts_with = "lossless")]
    video: bool,
    /// Preserve every source pixel, including during photographic motion.
    #[arg(long)]
    lossless: bool,
    /// Maximum capture dimension in pixels (smaller sources retain their native size).
    #[arg(long, default_value_t = DEFAULT_EDGE, value_parser = clap::value_parser!(u32).range(64..=pixels::MAX as i64))]
    edge: u32,
}

const DEFAULT_LISTEN: &str = "0.0.0.0:0";
const DEFAULT_EDGE: u32 = pixels::MAX as u32;

#[derive(Args)]
struct Listen {
    /// Direct TCP listener.
    #[arg(long, default_value = DEFAULT_LISTEN)]
    listen: String,
    /// Address to put in the invitation, HOST or HOST:PORT.
    #[arg(long)]
    advertise: Option<String>,
}

async fn invite(
    ui: &mut Ui,
    input: &mut Input,
    network: Listen,
    chat: bool,
) -> Result<tokio_rustls::server::TlsStream<TcpStream>> {
    let listener = TcpListener::bind(network.listen)
        .await
        .context("opening the direct TCP listener")?;
    let address = peer::advertised(listener.local_addr()?, network.advertise.as_deref())?;
    let (host, title) = if chat {
        (Host::chat(address)?, "Invite someone to chat")
    } else {
        (Host::new(address)?, "Waiting for one viewer")
    };
    ui.page(title, &format!("  Send this invitation privately. The other person can join with xx join.\r\n\r\n{}\r\n\r\n  q  cancel", host.ticket.encode()))?;
    tokio::select! {
        result = host.accept(listener) => result,
        quit = input.quit() => { quit?; Err(ui::Quit.into()) },
    }
}

async fn chat_session(
    ui: &mut Ui,
    input: &mut Input,
    tls: tokio_rustls::TlsStream<TcpStream>,
) -> Result<()> {
    let (local, wire) = comms::channels(voice::Format::Chat);
    let screen = session::Screen::new(ui, session::Role::Chat, true)?;
    tokio::select! {
        result = comms::chat(tls, wire) => peer_ended(result),
        result = session::controls(&screen, input, local) => result,
    }
}

async fn share(ui: &mut Ui, input: &mut Input, o: Share) -> Result<()> {
    let id = if let Some(id) = o.window {
        id
    } else {
        ui.page("Choose a terminal window", "  Loading windows…")?;
        let mut windows = tokio::select! {
            windows = capture::list() => windows?,
            quit = input.quit() => return quit,
        };
        if windows.first().is_some_and(|w| w.0 == "portal") {
            "portal".into()
        } else {
            let labels: Vec<_> = windows.iter().map(|(_, title)| title.as_str()).collect();
            let selected = ui
                .choose(
                    input,
                    "Choose a source window (keep xx in a separate window)",
                    &labels,
                )
                .await?;
            windows.swap_remove(selected).0
        }
    };
    ui.page(
        "Starting capture",
        "  Waiting for the selected window…    q  cancel",
    )?;
    let mut src = capture::start(id.clone(), o.fps, o.edge as usize);
    let mut frames = src.frames.clone();
    let first = tokio::select! {
        biased;
        result = &mut src.worker => return result?,
        frame = frames.wait_for(Option::is_some) => frame?.as_ref().unwrap().clone(),
        quit = input.quit() => return quit,
    };
    let bounds = first.rect();
    let crop = if o.pane {
        tokio::select! {
            result = ui.pane(input, &first) => Some(result?),
            result = &mut src.worker => return result?,
        }
    } else {
        o.crop
    };
    drop(first);
    if let Some(r) = crop {
        ensure!(
            r.inside(bounds.w, bounds.h),
            "crop exceeds the {} × {} px capture",
            bounds.w,
            bounds.h
        )
    }
    let peer = tokio::select! {
        result = invite(ui, input, o.network, false) => result?,
        backend = &mut src.worker => return backend?,
    };
    let name = crop
        .map(|r| format!("Pane {} × {} at ({}, {})", r.w, r.h, r.x, r.y))
        .unwrap_or_else(|| format!("Window {id}"));
    let enabled = peer::supports_comms(peer.get_ref().1.alpn_protocol());
    let (local, wire) = comms::channels(voice::Format::Screen);
    let screen = session::Screen::new(ui, session::Role::Sharing(&name), enabled)?;
    let stream = stream::send(
        peer,
        frames,
        crop.map(|r| (r, bounds)),
        o.fps,
        if o.video {
            Content::Video
        } else if o.lossless {
            Content::Lossless
        } else {
            Content::Auto
        },
        wire,
        |status| screen.borrow_mut().stats(status),
    );
    tokio::select! {
        result = stream => peer_ended(result),
        result = session::controls(&screen, input, local) => result,
        backend = &mut src.worker => backend?,
    }
}

async fn watch<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static>(
    ui: &mut Ui,
    input: &mut Input,
    peer: tokio_rustls::client::TlsStream<S>,
    role: session::Role<'_>,
) -> Result<()> {
    let enabled = peer::supports_comms(peer.get_ref().1.alpn_protocol());
    let (local, wire) = comms::channels(voice::Format::Screen);
    let screen = session::Screen::new(ui, role, enabled)?;
    let stream = stream::view(peer, wire, |frame, patch, status| {
        screen.borrow_mut().pixels(frame, patch, status)
    });
    tokio::select! {
        result = stream => peer_ended(result),
        result = session::controls(&screen, input, local) => result,
    }
}

async fn join(ui: &mut Ui, input: &mut Input, piped: Option<Invite>) -> Result<()> {
    let invite = if let Some(invite) = piped {
        invite
    } else {
        let mut hint =
            "  Paste the sender's complete xx:// invitation, then press Enter. Input is hidden.";
        loop {
            ui.page("Join a session", hint)?;
            if let Ok(invite) = Invite::parse(&input.invitation().await?) {
                break invite;
            }
            hint = "  Try again. Copy the whole xx:// invitation from the sender.\r\n  Paste it here and press Enter, or press Esc to cancel.";
        }
    };
    ui.page(
        "Connecting directly",
        &format!("  {}    q  cancel", invite.addr),
    )?;
    let connect = async {
        let socket = timeout(Duration::from_secs(8), TcpStream::connect(&invite.addr)).await??;
        socket.set_nodelay(true)?;
        peer::connect(&invite, socket).await
    };
    let peer = tokio::select! {
        result = connect => result.context("connecting to sender")?,
        quit = input.quit() => return quit,
    };
    if peer.get_ref().1.alpn_protocol() == Some(peer::CHAT_PROTOCOL) {
        chat_session(ui, input, peer.into()).await
    } else {
        watch(ui, input, peer, session::Role::Viewer).await
    }
}

fn wave_background(w: usize, h: usize) -> Frame {
    let mut row = [12, 21, 28].repeat(w);
    for pixel in row.chunks_exact_mut(3).step_by(40) {
        pixel.copy_from_slice(&[26, 42, 50]);
    }
    let grid = [26, 42, 50].repeat(w);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        rgb.extend_from_slice(if y % 40 == 0 { &grid } else { &row });
    }
    Frame { w, h, rgb }
}

fn wave_frame(background: &Frame, t: f64) -> Frame {
    let mut frame = background.clone();
    let h = frame.h as f64;
    for x in 0..frame.w {
        let u = x as f64 * 640. / frame.w as f64;
        let a = h * (0.48 + 0.21 * (u / 54. - t * 1.5).sin() + 0.08 * (u / 19. + t).sin());
        let b = h * (0.52 + 0.16 * (u / 75. + t * 0.9).sin());
        for (center, radius, color) in [(b, 1.7, [125, 142, 245]), (a, 2.2, [110, 234, 184])] {
            let radius = radius * h / 300.;
            for y in (center - radius).ceil() as usize..(center + radius).ceil() as usize {
                let i = (y * frame.w + x) * 3;
                frame.rgb[i..i + 3].copy_from_slice(&color);
            }
        }
    }
    frame
}

async fn demo(ui: &mut Ui, input: &mut Input, fps: u32) -> Result<()> {
    let host = Host::new("127.0.0.1:1".into())?;
    let ticket = host.ticket.clone();
    let (a, b) = tokio::io::duplex(128 * 1024);
    let background = wave_background(1920, 1080);
    let (tx, frames) = tokio::sync::watch::channel(Some(Arc::new(wave_frame(&background, 0.))));
    let mut workers = tokio::task::JoinSet::new();
    workers.spawn(async move {
        let peer = host.accept_stream(a).await?;
        let (mut local, wire) = comms::channels(voice::Format::Screen);
        let echo = async {
            while let Some(message) = local.incoming.recv().await {
                if let comms::Message::Chat(_) = message {
                    local.outgoing.try_send(message)?;
                }
            }
            Ok(())
        };
        tokio::select! {
            r = stream::send(peer, frames, None, fps, Content::Auto, wire, |_| Ok(())) => r,
            r = echo => r,
        }
    });
    workers.spawn(async move {
        let period = Duration::from_secs_f64(1. / f64::from(fps));
        let start = Instant::now();
        let mut tick = time::interval_at(start + period, period);
        tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if tx
                .send(Some(Arc::new(wave_frame(
                    &background,
                    start.elapsed().as_secs_f64(),
                ))))
                .is_err()
            {
                return Ok(());
            }
        }
    });
    let viewer = async {
        watch(
            ui,
            input,
            peer::connect(&ticket, b).await?,
            session::Role::Demo,
        )
        .await
    };
    tokio::select! {
        r = workers.join_next() => r.context("preview worker exited")??,
        r = viewer => r,
    }
}

async fn app(cli: Cli, piped: Option<Invite>) -> Result<()> {
    if matches!(cli.cmd, Some(Action::Windows)) {
        for (id, title) in capture::list().await? {
            println!("{id:12} {}", title.replace(char::is_control, " "))
        }
        return Ok(());
    }
    ensure!(
        std::io::stdout().is_terminal(),
        "open xx in an interactive terminal"
    );
    let (mut ui, mut input) = Ui::open(cli.renderer)?;
    let action = if let Some(a) = cli.cmd {
        a
    } else {
        let labels = [
            "Start a chat",
            "Join with an invitation",
            "Share a window",
            "Share a pane",
            "Local pixel preview",
        ];
        let network = Listen {
            listen: DEFAULT_LISTEN.into(),
            advertise: None,
        };
        match ui.choose(&mut input, "Chat and calls", &labels).await? {
            0 => Action::Chat(network),
            1 => Action::Join,
            i @ 2..=3 => Action::Share(Share {
                pane: i == 3,
                crop: None,
                window: None,
                network,
                fps: capture::DEFAULT_FPS,
                edge: DEFAULT_EDGE,
                lossless: false,
                video: false,
            }),
            _ => Action::Demo {
                fps: capture::DEFAULT_FPS,
            },
        }
    };
    match action {
        Action::Chat(network) => {
            let tls = invite(&mut ui, &mut input, network, true).await?;
            chat_session(&mut ui, &mut input, tls.into()).await
        }
        Action::Share(o) => share(&mut ui, &mut input, o).await,
        Action::Join => join(&mut ui, &mut input, piped).await,
        Action::Demo { fps } => demo(&mut ui, &mut input, fps).await,
        Action::Windows => unreachable!(),
    }
}

async fn interrupted() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut hup = signal(SignalKind::hangup())?;
        let mut term = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = hup.recv() => Ok(()),
            _ = term.recv() => Ok(()),
        }
    }
    #[cfg(windows)]
    {
        tokio::signal::ctrl_c().await
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "_capture") {
        return capture::native(&args[2..]);
    }
    let cli = Cli::parse_from(args);
    let stdin = std::io::stdin();
    let piped = if matches!(cli.cmd, Some(Action::Join)) && !stdin.is_terminal() {
        Some(Invite::from_stdin(stdin.lock())?)
    } else {
        None
    };
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async {
            tokio::select! {
                result = app(cli, piped) => result,
                result = interrupted() => Ok(result?),
            }
        })
}

fn peer_ended(result: Result<()>) -> Result<()> {
    if let Err(e) = &result
        && e.downcast_ref::<std::io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
            )
        })
    {
        return Ok(());
    }
    result
}

fn main() {
    if let Err(e) = run() {
        if e.is::<ui::Quit>() {
            return;
        }
        eprintln!("xx   {}", format!("{e:#}").replace(char::is_control, " "));
        std::process::exit(1)
    }
}

#[cfg(test)]
mod tests;
