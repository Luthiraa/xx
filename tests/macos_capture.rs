#![cfg(target_os = "macos")]

use anyhow::{Context, Result, ensure};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
    time::timeout,
};

#[tokio::test]
#[ignore = "requires Screen Recording and XX_TEST_WINDOW set to the ID of a visible test window"]
async fn selected_window_produces_pixels() -> Result<()> {
    let window = std::env::var("XX_TEST_WINDOW")?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_xx"))
        .args(["_capture", &window, "30", "128"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut pixels = BufReader::new(child.stdout.take().unwrap());
    timeout(Duration::from_secs(10), async {
        let mut header = String::new();
        for _ in 0..3 {
            ensure!(
                pixels.read_line(&mut header).await? > 0,
                "capture closed before first frame"
            );
        }
        let words: Vec<_> = header.split_whitespace().collect();
        ensure!(
            matches!(words.as_slice(), ["P6", _, _, "255"]),
            "invalid RGB frame header"
        );
        let width = words[1].parse::<usize>()?;
        let height = words[2].parse::<usize>()?;
        ensure!(
            (1..=128).contains(&width) && (1..=128).contains(&height),
            "invalid frame size"
        );
        pixels.read_exact(&mut vec![0; width * height * 3]).await?;
        Ok::<_, anyhow::Error>(())
    })
    .await
    .context("timed out waiting for the first captured frame")??;
    child.kill().await?;
    Ok(())
}
