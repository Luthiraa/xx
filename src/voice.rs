use crate::comms::VOICE_BYTES;
use anyhow::{Context, Result, bail, ensure};
use std::{env, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStderr, Command},
    sync::{broadcast, watch},
    task::JoinHandle,
    time::{self, MissedTickBehavior},
};

// At 20 ms per block a stalled consumer may keep only the latest 80 ms.
const QUEUE_BLOCKS: usize = 4;

fn audio_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.kill_on_drop(true)
        .env_remove("FFREPORT")
        .args(["-hide_banner", "-loglevel", "error"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    cmd
}

// Read stderr alongside the audio pipe so a faulty device cannot block the child.
async fn diagnostic(mut stderr: ChildStderr, fallback: &str) -> String {
    let mut bytes = Vec::new();
    let _ = (&mut stderr).take(2048).read_to_end(&mut bytes).await;
    let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
    let message = String::from_utf8_lossy(&bytes).replace(char::is_control, " ");
    if message.trim().is_empty() {
        fallback.to_owned()
    } else {
        format!("{fallback}: {}", message.trim())
    }
}

#[cfg(any(windows, test))]
fn first_dshow_audio(devices: &str) -> Option<&str> {
    let mut audio_section = false;
    for line in devices.lines() {
        if line.contains("DirectShow audio devices") {
            audio_section = true;
        } else if !line.contains("Alternative name")
            && (line.trim_end().ends_with("(audio)") || audio_section)
            && let Some((_, quoted)) = line.split_once('"')
            && let Some((name, _)) = quoted.rsplit_once('"')
        {
            return Some(name);
        }
    }
    None
}

#[cfg(windows)]
async fn windows_microphone() -> Result<String> {
    let mut cmd = audio_command("ffmpeg");
    let listing = cmd
        .args([
            "-loglevel",
            "info",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ])
        .output()
        .await
        .context("listing microphones with ffmpeg")?;
    first_dshow_audio(&String::from_utf8_lossy(&listing.stderr))
        .map(str::to_owned)
        .context("no DirectShow microphone found; select a device with XX_MICROPHONE")
}

pub struct Microphone {
    blocks: broadcast::Receiver<std::result::Result<Vec<u8>, String>>,
    worker: JoinHandle<()>,
}

impl Microphone {
    pub async fn open() -> Result<Self> {
        let mut cmd = audio_command("ffmpeg");
        cmd.args([
            "-nostdin",
            "-nostats",
            "-probesize",
            "32",
            "-analyzeduration",
            "1",
        ]);
        let device = env::var("XX_MICROPHONE")
            .ok()
            .filter(|name| !name.is_empty());
        #[cfg(target_os = "macos")]
        cmd.args([
            "-f",
            "avfoundation",
            "-i",
            &format!("none:{}", device.as_deref().unwrap_or("default")),
        ]);
        #[cfg(target_os = "linux")]
        cmd.args([
            "-f",
            "pulse",
            "-sample_rate",
            "16000",
            "-channels",
            "1",
            "-fragment_size",
            "640",
            "-i",
            device.as_deref().unwrap_or("default"),
        ]);
        #[cfg(windows)]
        {
            let device = match device {
                Some(name) => name,
                None => windows_microphone().await?,
            };
            cmd.args([
                "-f",
                "dshow",
                "-audio_buffer_size",
                "20",
                "-i",
                &format!("audio={device}"),
            ]);
        }
        cmd.args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-c:a",
            "pcm_s16le",
            "-f",
            "s16le",
            "-flush_packets",
            "1",
            "pipe:1",
        ]);
        // The child can start before the OS has granted microphone access.
        // Only announce a live microphone after its first complete audio block.
        let mut mic = Self::start(cmd)?;
        mic.next().await?;
        Ok(mic)
    }

    fn start(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .stdout(Stdio::piped())
            .spawn()
            .context("starting microphone; install ffmpeg and put it on PATH")?;
        let mut output = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (tx, blocks) = broadcast::channel(QUEUE_BLOCKS);
        let worker = tokio::spawn(async move {
            let record = async {
                let mut block = [0; VOICE_BYTES];
                while output.read_exact(&mut block).await.is_ok() {
                    if tx.send(Ok(block.to_vec())).is_err() {
                        break;
                    }
                }
                let _ = child.kill().await;
            };
            let (error, ()) = tokio::join!(
                diagnostic(
                    stderr,
                    "microphone stopped; check the input device and microphone permission"
                ),
                record
            );
            let _ = tx.send(Err(error));
        });
        Ok(Self { blocks, worker })
    }

    pub async fn next(&mut self) -> Result<Vec<u8>> {
        loop {
            match self.blocks.recv().await {
                Ok(Ok(block)) => return Ok(block),
                Ok(Err(error)) => bail!(error),
                Err(broadcast::error::RecvError::Closed) => bail!("microphone stopped"),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
            }
        }
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub struct Speaker {
    blocks: broadcast::Sender<Vec<u8>>,
    failure: watch::Receiver<String>,
    worker: JoinHandle<()>,
}

impl Speaker {
    pub fn open() -> Result<Self> {
        let mut cmd = audio_command("ffplay");
        cmd.args([
            "-nodisp",
            "-autoexit",
            "-noinfbuf",
            "-probesize",
            "32",
            "-analyzeduration",
            "1",
            "-f",
            "s16le",
            "-sample_rate",
            "16000",
            "-ch_layout",
            "mono",
            "-i",
            "pipe:0",
        ]);
        Self::start(cmd)
    }

    fn start(mut cmd: Command) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .spawn()
            .context("starting speaker; install ffplay and put it on PATH")?;
        let mut input = child.stdin.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (blocks, mut rx) = broadcast::channel::<Vec<u8>>(QUEUE_BLOCKS);
        let (status, failure) = watch::channel(String::new());
        let worker = tokio::spawn(async move {
            let write = async {
                // Play at microphone speed when the network delivers packets in bursts.
                let mut clock = time::interval(Duration::from_millis(20));
                clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
                loop {
                    clock.tick().await;
                    match rx.recv().await {
                        Ok(block) => {
                            if input.write_all(&block).await.is_err() {
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            };
            let play = async {
                tokio::select! { _ = child.wait() => {}, _ = write => {} }
                let _ = child.kill().await;
            };
            let (error, ()) = tokio::join!(
                diagnostic(stderr, "speaker stopped; check the output device"),
                play
            );
            status.send_replace(error);
        });
        Ok(Self {
            blocks,
            failure,
            worker,
        })
    }

    pub fn play(&self, block: Vec<u8>) -> Result<()> {
        ensure!(block.len() == VOICE_BYTES, "invalid voice block size");
        let error = self.failure.borrow();
        ensure!(error.is_empty(), "{}", error.as_str());
        self.blocks.send(block).context("speaker stopped")?;
        Ok(())
    }

    pub async fn stopped(&mut self) -> anyhow::Error {
        match self.failure.wait_for(|reason| !reason.is_empty()).await {
            Ok(reason) => anyhow::anyhow!("{}", reason.as_str()),
            Err(_) => anyhow::anyhow!("speaker stopped"),
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_audio_devices_from_current_and_older_directshow_listings() {
        let devices = "[dshow] \"Webcam\" (video)\n[dshow] Alternative name \"@cam\"\n[dshow] \"USB Mic\" (audio)";
        assert_eq!(first_dshow_audio(devices), Some("USB Mic"));
        let older = "[dshow] DirectShow video devices\n[dshow] \"camera\"\n[dshow] DirectShow audio devices\n[dshow] \"Headset Mic\"";
        assert_eq!(first_dshow_audio(older), Some("Headset Mic"));
        assert_eq!(first_dshow_audio("[dshow] \"Webcam\" (video)"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupted_receive_keeps_partial_audio_and_reports_device_failure() -> Result<()> {
        let mut cmd = Command::new("sh");
        cmd.kill_on_drop(true)
            .stderr(Stdio::piped())
            .args([
                "-c",
                "printf %s \"$1\"; sleep 0.1; printf %s \"$2\"; echo 'device unplugged' >&2",
                "xx-test",
            ])
            .arg("a".repeat(100))
            .arg("b".repeat(VOICE_BYTES - 100));
        let mut mic = Microphone::start(cmd)?;
        assert!(
            time::timeout(Duration::from_millis(15), mic.next())
                .await
                .is_err()
        );
        let block = time::timeout(Duration::from_secs(3), mic.next()).await??;
        assert_eq!(&block[..100], &[b'a'; 100]);
        assert_eq!(&block[100..], &[b'b'; VOICE_BYTES - 100]);
        let error = time::timeout(Duration::from_secs(3), mic.next())
            .await?
            .unwrap_err();
        assert!(error.to_string().contains("device unplugged"));
        Ok(())
    }
}
