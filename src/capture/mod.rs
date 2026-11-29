use crate::{
    pixels::{Frame, MAX},
    stream::Frames,
};
use anyhow::{Context, Result, bail, ensure};
use std::{process::Stdio, sync::Arc};
use tokio::{
    io::{AsyncRead, AsyncReadExt, BufReader},
    process::Command,
    sync::watch,
    task::JoinHandle,
};

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
mod platform;

#[cfg(target_os = "linux")]
use platform::stream;
pub use platform::{list, native};
#[cfg(not(target_os = "linux"))]
use stream_native as stream;
pub const DEFAULT_FPS: u32 = 120;
pub fn parse_fps(value: &str) -> Result<u32> {
    let fps = value.parse()?;
    ensure!((1..=240).contains(&fps), "fps must be between 1 and 240");
    Ok(fps)
}

#[cfg(windows)]
type WindowId = usize; // HWND is pointer-sized.
#[cfg(not(windows))]
type WindowId = u32;

fn capture_args(args: &[String]) -> Result<(WindowId, u32, usize)> {
    let [id, fps, edge] = args else {
        bail!("invalid capture request");
    };
    let id = match id.strip_prefix("0x") {
        Some(hex) if cfg!(target_os = "linux") => WindowId::from_str_radix(hex, 16)?,
        _ => id.parse()?,
    };
    let fps = parse_fps(fps)?;
    let edge = edge.parse()?;
    ensure!(
        id != 0 && (64..=MAX).contains(&edge),
        "invalid capture arguments"
    );
    Ok((id, fps, edge))
}

pub struct Capture {
    pub frames: Frames,
    pub worker: JoinHandle<Result<()>>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        self.worker.abort()
    }
}
pub fn start(id: String, fps: u32, edge: usize) -> Capture {
    let (tx, frames) = watch::channel(None);
    let worker = tokio::spawn(stream(id, fps, edge, tx));
    Capture { frames, worker }
}
type Output = watch::Sender<Option<Arc<Frame>>>;
fn helper() -> Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("_capture");
    Ok(cmd)
}
async fn stream_native(id: String, fps: u32, edge: usize, out: Output) -> Result<()> {
    let mut cmd = helper()?;
    cmd.args([id, fps.to_string(), edge.to_string()]);
    pump(cmd, out).await
}
async fn pump(mut cmd: Command, out: Output) -> Result<()> {
    #[cfg(unix)]
    let (stdout, input) = {
        use std::os::{fd::OwnedFd, unix::net::UnixStream};
        let (read, write) = UnixStream::pair()?;
        // A large local transfer needs fewer kernel wakeups per HD frame.
        let _ = socket2::SockRef::from(&write).set_send_buffer_size(256 * 1024);
        let _ = socket2::SockRef::from(&read).set_recv_buffer_size(256 * 1024);
        read.set_nonblocking(true)?;
        (
            Stdio::from(OwnedFd::from(write)),
            tokio::net::UnixStream::from_std(read)?,
        )
    };
    #[cfg(windows)]
    let stdout = Stdio::piped();
    let mut child = cmd
        .stdout(stdout)
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .context("starting the capture backend")?;
    // Drop the parent's copy of the child's socket so EOF follows the helper.
    drop(cmd);
    #[cfg(windows)]
    let input = child.stdout.take().unwrap();
    let mut input = BufReader::with_capacity(64 * 1024, input);
    let mut errors = child.stderr.take().unwrap();
    let log = tokio::spawn(async move {
        let mut buf = Vec::new();
        (&mut errors).take(8192).read_to_end(&mut buf).await?;
        tokio::io::copy(&mut errors, &mut tokio::io::sink()).await?;
        std::io::Result::Ok(String::from_utf8_lossy(&buf).trim().to_owned())
    });
    let mut frame = Frame::default();
    let mut retired: Option<Arc<Frame>> = None;
    let error = loop {
        if let Err(error) = read_frame(&mut input, &mut frame).await {
            break error;
        }
        let previous = out.send_replace(Some(Arc::new(frame)));
        // The encoder may still hold the previous frame. Reuse it one frame later.
        frame = retired.and_then(Arc::into_inner).unwrap_or_default();
        retired = previous;
    };
    // Terminate malformed streams as well as sources that have closed.
    let _ = child.start_kill();
    let _ = child.wait().await;
    let reason = log.await??;
    ensure!(reason.is_empty(), "{reason}");
    Err(error.context("capture source closed"))
}
async fn read_frame(r: &mut (impl AsyncRead + Unpin), frame: &mut Frame) -> Result<()> {
    async fn token<'a>(
        r: &mut (impl AsyncRead + Unpin),
        word: &'a mut [u8; 15],
    ) -> Result<&'a str> {
        let mut len = 0;
        loop {
            let b = r.read_u8().await?;
            if b.is_ascii_whitespace() {
                if len != 0 {
                    return Ok(std::str::from_utf8(&word[..len])?);
                }
            } else {
                ensure!(len < word.len(), "invalid PPM header");
                word[len] = b;
                len += 1;
            }
        }
    }
    let mut word = [0; 15];
    ensure!(token(r, &mut word).await? == "P6", "invalid capture stream");
    let w = token(r, &mut word).await?.parse::<usize>()?;
    let h = token(r, &mut word).await?.parse::<usize>()?;
    ensure!(
        (1..=MAX).contains(&w) && (1..=MAX).contains(&h) && token(r, &mut word).await? == "255",
        "invalid capture size or color depth"
    );
    frame.rgb.resize(w * h * 3, 0);
    r.read_exact(&mut frame.rgb).await?;
    frame.w = w;
    frame.h = h;
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
fn convert_bgr(
    data: &[u8],
    w: usize,
    h: usize,
    stride: usize,
    bpp: usize,
    edge: usize,
    rgb: &mut Vec<u8>,
) -> Result<(usize, usize)> {
    ensure!(
        w > 0 && h > 0 && stride >= w * bpp && data.len() >= stride * h,
        "invalid capture buffer"
    );
    let max = w.max(h);
    let ow = (w * edge.min(max) / max).max(1);
    let oh = (h * edge.min(max) / max).max(1);
    rgb.resize(ow * oh * 3, 0);
    if (w, h) == (ow, oh) {
        match bpp {
            3 => convert_native_rows::<3>(data, stride, w, rgb),
            4 => convert_native_rows::<4>(data, stride, w, rgb),
            _ => bail!("unsupported capture pixel format"),
        }
    } else {
        let columns: Vec<_> = (0..ow).map(|x| (2 * x + 1) * w / (2 * ow) * bpp).collect();
        for (y, dest) in rgb.chunks_exact_mut(ow * 3).enumerate() {
            let row = (2 * y + 1) * h / (2 * oh) * stride;
            for (pixel, &column) in dest.chunks_exact_mut(3).zip(&columns) {
                let i = row + column;
                pixel.copy_from_slice(&[data[i + 2], data[i + 1], data[i]]);
            }
        }
    }
    Ok((ow, oh))
}

fn write_ppm((w, h): (usize, usize), rgb: &[u8]) -> Result<()> {
    use std::io::{self, Write};
    let mut out = io::stdout().lock();
    write!(out, "P6\n{w} {h}\n255\n")?;
    out.write_all(rgb)?;
    out.flush()?;
    Ok(())
}

#[cfg(any(test, windows, target_os = "linux"))]
fn convert_native_rows<const BPP: usize>(data: &[u8], stride: usize, width: usize, rgb: &mut [u8]) {
    for (src, dest) in data
        .chunks_exact(stride)
        .zip(rgb.chunks_exact_mut(width * 3))
    {
        let pixels = src[..width * BPP].as_chunks::<BPP>().0;
        for (bgr, out) in pixels.iter().zip(dest.as_chunks_mut::<3>().0) {
            *out = [bgr[2], bgr[1], bgr[0]];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn converts_native_bgr_without_copying_padding_or_alpha() {
        let expected = [3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10];
        let mut out = [0; 12];
        convert_native_rows::<4>(
            &[
                1, 2, 3, 255, 4, 5, 6, 255, 0, 0, 0, 0, 7, 8, 9, 255, 10, 11, 12, 255, 0, 0, 0, 0,
            ],
            12,
            2,
            &mut out,
        );
        assert_eq!(out, expected);
        convert_native_rows::<3>(
            &[1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0],
            8,
            2,
            &mut out,
        );
        assert_eq!(out, expected);
    }
    #[tokio::test]
    async fn reads_consecutive_capture_frames_with_binary_pixels() -> Result<()> {
        let mut stream = &b"P6\n2 1\n255\n\n \0\xff\x01\x02P6\n1 1\n255\nRGB"[..];
        let mut first = Frame::default();
        read_frame(&mut stream, &mut first).await?;
        assert_eq!((first.w, first.h), (2, 1));
        assert_eq!(&first.rgb, b"\n \0\xff\x01\x02");
        read_frame(&mut stream, &mut first).await?;
        assert_eq!(first.rgb, b"RGB");
        assert!(
            read_frame(&mut &b"P6\n999999 888888\n255\n"[..], &mut first)
                .await
                .is_err()
        );
        Ok(())
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn helper_exit_closes_capture_even_after_the_last_frame() {
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "head -c 262144 /dev/zero >&2 && printf 'P6\n1 1\n255\noldP6\n1 1\n255\nnew'",
        ]);
        let (tx, frames) = watch::channel(None);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(3), pump(cmd, tx))
                .await
                .unwrap()
                .is_err()
        );
        assert_eq!(frames.borrow().as_ref().unwrap().rgb, b"new");
    }
}
