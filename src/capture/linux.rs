use super::*;
use ashpd::desktop::{
    PersistMode,
    screencast::{CursorMode, Screencast, SourceType},
};
use std::{
    env,
    os::fd::AsRawFd,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        composite::{ConnectionExt as _, Redirect},
        damage::{self, ConnectionExt as _, ReportLevel},
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, EventMask, ImageFormat,
            ImageOrder,
        },
    },
};

fn wayland() -> bool {
    env::var_os("WAYLAND_DISPLAY").is_some()
        || env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
}
pub async fn list() -> Result<Vec<(String, String)>> {
    if wayland() {
        return Ok(vec![(
            "portal".into(),
            "Choose a window in the system sharing prompt".into(),
        )]);
    }
    tokio::task::spawn_blocking(|| {
        let (c, screen) = x11rb::connect(None)?;
        let root = c.setup().roots[screen].root;
        let atom = |name: &[u8]| -> Result<u32> { Ok(c.intern_atom(false, name)?.reply()?.atom) };
        let ids = c
            .get_property(
                false,
                root,
                atom(b"_NET_CLIENT_LIST")?,
                AtomEnum::WINDOW,
                0,
                8192,
            )?
            .reply()?;
        let title = atom(b"_NET_WM_NAME")?;
        let utf8 = atom(b"UTF8_STRING")?;
        let mut windows = Vec::new();
        for id in ids.value32().into_iter().flatten() {
            let Ok(mut v) = c.get_property(false, id, title, utf8, 0, 512)?.reply() else {
                continue;
            };
            if v.value.is_empty() {
                let Ok(name) = c
                    .get_property(false, id, AtomEnum::WM_NAME, AtomEnum::ANY, 0, 512)?
                    .reply()
                else {
                    continue;
                };
                v = name
            }
            if !v.value.is_empty() {
                windows.push((
                    id.to_string(),
                    String::from_utf8_lossy(&v.value).into_owned(),
                ))
            }
        }
        Ok(windows)
    })
    .await?
}

pub fn native(args: &[String]) -> Result<()> {
    let [id, fps, edge] = args else {
        bail!("invalid X11 capture request")
    };
    let id = if let Some(hex) = id.strip_prefix("0x") {
        u32::from_str_radix(hex, 16)?
    } else {
        id.parse()?
    };
    let fps = parse_fps(fps)?;
    let edge = edge.parse::<usize>()?;
    ensure!(
        id != 0 && (64..=MAX).contains(&edge),
        "invalid capture arguments"
    );
    let (c, screen) = x11rb::connect(None)?;
    let setup = c.setup();
    ensure!(
        setup.image_byte_order == ImageOrder::LSB_FIRST,
        "X11 capture requires little-endian truecolor"
    );
    let attr = c.get_window_attributes(id)?.reply()?;
    let visual = setup.roots[screen]
        .allowed_depths
        .iter()
        .flat_map(|d| &d.visuals)
        .find(|v| v.visual_id == attr.visual)
        .context("unknown X11 visual")?;
    ensure!(
        (visual.red_mask, visual.green_mask, visual.blue_mask) == (0xff0000, 0xff00, 0xff),
        "X11 capture requires an RGB truecolor window"
    );
    c.composite_query_version(0, 4)?.reply()?;
    c.change_window_attributes(
        id,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
    )?
    .check()?;
    c.composite_redirect_window(id, Redirect::AUTOMATIC)?
        .check()?;
    let damage = if c
        .extension_information(damage::X11_EXTENSION_NAME)?
        .is_some()
        && c.damage_query_version(1, 1)?.reply()?.major_version == 1
    {
        let handle = c.generate_id()?;
        c.damage_create(handle, id, ReportLevel::NON_EMPTY)?
            .check()?;
        Some(handle)
    } else {
        None
    };
    let pix = c.generate_id()?;
    let interval = Duration::from_secs_f64(1. / f64::from(fps));
    let mut rgb = Vec::new();
    loop {
        c.composite_name_window_pixmap(id, pix)?.check()?;
        let g = c.get_geometry(pix)?.reply()?;
        let format = setup
            .pixmap_formats
            .iter()
            .find(|v| v.depth == g.depth)
            .context("unknown pixel depth")?;
        ensure!(
            matches!(format.bits_per_pixel, 24 | 32),
            "unsupported X11 pixel format"
        );
        let bpp = usize::from(format.bits_per_pixel) / 8;
        let w = usize::from(g.width);
        let h = usize::from(g.height);
        let align = usize::from(format.scanline_pad) / 8;
        let stride = (w * bpp).div_ceil(align) * align;
        // The named pixmap stays valid across ordinary draws. Reacquire it when
        // the window's backing storage may have changed.
        let mut dirty = true;
        loop {
            let mut rebind = false;
            let mut event = if damage.is_some() && !dirty {
                Some(c.wait_for_event()?)
            } else {
                c.poll_for_event()?
            };
            while let Some(e) = event {
                match e {
                    Event::DestroyNotify(_) | Event::UnmapNotify(_) => {
                        bail!("shared window closed or unmapped")
                    }
                    Event::ConfigureNotify(_) | Event::MapNotify(_) | Event::ReparentNotify(_) => {
                        rebind = true
                    }
                    Event::DamageNotify(_) => dirty = true,
                    _ => (),
                }
                event = c.poll_for_event()?;
            }
            if rebind {
                break;
            }
            if let Some(handle) = damage {
                if !dirty {
                    continue;
                }
                // Clear before GetImage: a draw racing the read must wake the next frame.
                c.damage_subtract(handle, x11rb::NONE, x11rb::NONE)?;
                dirty = false;
            }
            let now = Instant::now();
            let image = c
                .get_image(
                    ImageFormat::Z_PIXMAP,
                    pix,
                    0,
                    0,
                    g.width,
                    g.height,
                    u32::MAX,
                )?
                .reply()?;
            let size = convert_bgr(&image.data, w, h, stride, bpp, edge, &mut rgb)?;
            write_ppm(size, &rgb)?;
            std::thread::sleep(interval.saturating_sub(now.elapsed()));
        }
        c.free_pixmap(pix)?.check()?;
    }
}
pub async fn stream(id: String, fps: u32, edge: usize, out: Output) -> Result<()> {
    if !wayland() {
        return stream_native(id, fps, edge, out).await;
    }
    ensure!(
        id == "portal",
        "Wayland chooses the source through the desktop portal"
    );
    let portal = Screencast::new().await?;
    let session = portal.create_session().await?;
    ensure!(
        portal
            .available_source_types()
            .await?
            .contains(SourceType::Window),
        "this compositor does not offer window sharing through the portal"
    );
    portal
        .select_sources(
            &session,
            CursorMode::Hidden,
            SourceType::Window.into(),
            false,
            None,
            PersistMode::DoNot,
        )
        .await?
        .response()?;
    let selection = portal.start(&session, None).await?.response()?;
    let [stream] = selection.streams() else {
        bail!("choose one window")
    };
    let remote = portal.open_pipe_wire_remote(&session).await?;
    let fd = remote.as_raw_fd();
    let mut cmd = Command::new("gst-launch-1.0");
    let caps = format!(
        "video/x-raw,format=RGB,width=(int)[1,{edge}],height=(int)[1,{edge}],framerate=(fraction)[0/1,{fps}/1],pixel-aspect-ratio=1/1"
    );
    cmd.args([
        "-q",
        "pipewiresrc",
        &format!("fd={fd}"),
        &format!("path={}", stream.pipe_wire_node_id()),
    ])
    .args(["!", "queue", "leaky=downstream", "max-size-buffers=1"])
    .args([
        "!",
        "videorate",
        "drop-only=true",
        "!",
        "videoconvert",
        "!",
        "videoscale",
        "!",
        &caps,
    ])
    .args([
        "!",
        "pnmenc",
        "ascii=false",
        "!",
        "fdsink",
        "fd=1",
        "sync=false",
    ]);
    // Clear CLOEXEC only in the child. Its PipeWire FD grants access to the selected window.
    unsafe {
        cmd.pre_exec(move || {
            if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let result = pump(cmd, out).await;
    session.close().await?;
    result
}
