#![cfg(target_os = "linux")]

use anyhow::{Context, Result, ensure};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{ChildStdout, Command},
    time::timeout,
};
use x11rb::{
    COPY_FROM_PARENT,
    connection::Connection,
    protocol::xproto::{ConnectionExt, CreateGCAux, CreateWindowAux, Rectangle, WindowClass},
};

async fn read_frame(pipe: &mut BufReader<ChildStdout>, w: usize, h: usize) -> Result<Vec<u8>> {
    timeout(Duration::from_secs(5), async {
        let mut header = String::new();
        for _ in 0..3 {
            ensure!(
                pipe.read_line(&mut header).await? > 0,
                "capture helper exited"
            );
        }
        ensure!(
            header == format!("P6\n{w} {h}\n255\n"),
            "unexpected frame header"
        );
        let mut pixels = vec![0; w * h * 3];
        pipe.read_exact(&mut pixels).await?;
        Ok(pixels)
    })
    .await?
}

#[tokio::test]
#[ignore = "run under xvfb-run with Composite and DAMAGE"]
async fn idle_window_wakes_on_draw_resize_and_close() -> Result<()> {
    let (c, screen) = x11rb::connect(None)?;
    let root = &c.setup().roots[screen];
    let window = c.generate_id()?;
    c.create_window(
        COPY_FROM_PARENT as u8,
        window,
        root.root,
        0,
        0,
        128,
        64,
        0,
        WindowClass::INPUT_OUTPUT,
        root.root_visual,
        &CreateWindowAux::new().background_pixel(root.black_pixel),
    )?
    .check()?;
    c.map_window(window)?.check()?;
    let gc = c.generate_id()?;
    c.create_gc(gc, window, &CreateGCAux::new().foreground(root.white_pixel))?
        .check()?;

    let mut child = Command::new(env!("CARGO_BIN_EXE_xx"))
        .args(["_capture", &window.to_string(), "120", "1920"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut pipe = BufReader::new(child.stdout.take().unwrap());
    let initial = read_frame(&mut pipe, 128, 64).await?;
    ensure!(initial.iter().all(|&v| v == 0), "expected a black window");
    ensure!(
        timeout(Duration::from_millis(250), pipe.fill_buf())
            .await
            .is_err(),
        "an unchanged window produced another frame"
    );

    c.poly_fill_rectangle(
        window,
        gc,
        &[Rectangle {
            x: 10,
            y: 12,
            width: 8,
            height: 4,
        }],
    )?
    .check()?;
    let painted = read_frame(&mut pipe, 128, 64).await?;
    for (n, pixel) in painted.chunks_exact(3).enumerate() {
        let white = (10..18).contains(&(n % 128)) && (12..16).contains(&(n / 128));
        ensure!(
            pixel == [if white { 255 } else { 0 }; 3],
            "incorrect captured pixel"
        );
    }
    c.configure_window(
        window,
        &x11rb::protocol::xproto::ConfigureWindowAux::new()
            .width(160)
            .height(96),
    )?
    .check()?;
    read_frame(&mut pipe, 160, 96).await?;
    c.unmap_window(window)?.check()?;
    let result = timeout(Duration::from_secs(5), child.wait())
        .await
        .context("capture hung after window closed")??;
    ensure!(!result.success(), "expected closed-window status");
    Ok(())
}
