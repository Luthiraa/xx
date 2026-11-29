use anyhow::{Context, Result, anyhow, bail, ensure};
use cpal::{
    BufferSize, Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedBufferSize, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::timeout,
};

#[derive(Clone, Copy, Debug)]
pub enum Format {
    Screen,
    Chat,
}

impl Format {
    fn rate(self) -> usize {
        match self {
            Self::Screen => 16_000,
            Self::Chat => 48_000,
        }
    }

    pub const fn bytes(self) -> usize {
        match self {
            Self::Screen => 640,
            Self::Chat => 480,
        }
    }
}

const MAX_AGE: Duration = Duration::from_millis(80);

struct Resampler {
    state: Option<speexdsp_resampler::State>,
    buffer: Vec<f32>,
}

impl Resampler {
    fn new(input: usize, output: usize) -> Result<Self> {
        ensure!(input > 0 && output > 0, "invalid device sample rate");
        let state = if input == output {
            None
        } else {
            Some(
                speexdsp_resampler::State::new(1, input, output, 4)
                    .map_err(|e| anyhow!("initializing audio resampler: {e:?}"))?,
            )
        };
        Ok(Self {
            state,
            buffer: Vec::new(),
        })
    }

    fn convert<'a>(&'a mut self, input: &'a [f32]) -> Result<&'a [f32]> {
        let Some(state) = &mut self.state else {
            return Ok(input);
        };
        let (from, to) = state.get_rate();
        self.buffer
            .resize((input.len() * to).div_ceil(from) + 1, 0.0);
        let (used, count) = state
            .process_float(0, input, &mut self.buffer)
            .map_err(|e| anyhow!("resampling device audio: {e:?}"))?;
        ensure!(used == input.len(), "incomplete audio conversion");
        Ok(&self.buffer[..count])
    }

    fn reset(&mut self) {
        if let Some(state) = &mut self.state {
            state.reset();
        }
    }
}

fn device_config(supported: &SupportedStreamConfig) -> Result<StreamConfig> {
    let mut config = supported.config();
    ensure!(
        config.channels > 0 && config.sample_rate.0 > 0,
        "invalid audio device format"
    );
    if let SupportedBufferSize::Range { min, max } = *supported.buffer_size() {
        config.buffer_size = BufferSize::Fixed((config.sample_rate.0 / 200).max(1).clamp(min, max));
    }
    Ok(config)
}

// Dispatch once when opening the device. Each callback works on native sample slices.
macro_rules! native_stream {
    ($format:expr, $open:ident($($arg:expr),*)) => {
        match $format {
            SampleFormat::I8 => $open::<i8>($($arg),*),
            SampleFormat::I16 => $open::<i16>($($arg),*),
            SampleFormat::I24 => $open::<cpal::I24>($($arg),*),
            SampleFormat::I32 => $open::<i32>($($arg),*),
            SampleFormat::I64 => $open::<i64>($($arg),*),
            SampleFormat::U8 => $open::<u8>($($arg),*),
            SampleFormat::U16 => $open::<u16>($($arg),*),
            SampleFormat::U32 => $open::<u32>($($arg),*),
            SampleFormat::U64 => $open::<u64>($($arg),*),
            SampleFormat::F32 => $open::<f32>($($arg),*),
            SampleFormat::F64 => $open::<f64>($($arg),*),
            other => bail!("unsupported audio device format {other}"),
        }
    }
}

fn start_stream(
    supported: &SupportedStreamConfig,
    open: impl Fn(&StreamConfig) -> Result<Stream>,
) -> Result<Stream> {
    let config = device_config(supported)?;
    let stream = match open(&config) {
        Err(_) if config.buffer_size != BufferSize::Default => open(&supported.config())?,
        result => result?,
    };
    stream.play()?;
    Ok(stream)
}

fn input_device() -> Result<Device> {
    let host = cpal::default_host();
    let name = std::env::var("XX_MICROPHONE").unwrap_or_default();
    if name.is_empty() || name == "default" {
        return host.default_input_device().context("no default microphone");
    }
    let index = name.parse::<usize>().ok();
    host.input_devices()?
        .enumerate()
        .find(|(i, d)| Some(*i) == index || d.name().is_ok_and(|s| s == name))
        .map(|(_, d)| d)
        .context("XX_MICROPHONE does not match an input device name or index")
}

struct Capture {
    rate: Resampler,
    mono: Vec<f32>,
    block: Vec<u8>,
    format: Format,
}

impl Capture {
    fn new(rate: usize, format: Format) -> Result<Self> {
        Ok(Self {
            rate: Resampler::new(rate, format.rate())?,
            mono: Vec::new(),
            block: Vec::with_capacity(format.bytes()),
            format,
        })
    }

    fn push<T: Sample>(
        &mut self,
        data: &[T],
        channels: usize,
        mut send: impl FnMut(&[u8]),
    ) -> Result<()>
    where
        f32: FromSample<T>,
    {
        self.mono.clear();
        self.mono.extend(data.chunks_exact(channels).map(|frame| {
            frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32
        }));
        for &value in self.rate.convert(&self.mono)? {
            let sample = (value * 32768.0).round() as i16;
            self.block.extend_from_slice(&sample.to_le_bytes());
            if self.block.len() == self.format.bytes() {
                send(&self.block);
                self.block.clear();
            }
        }
        Ok(())
    }
}

type Captured = (Instant, Vec<u8>);

fn input_stream<T: SizedSample>(
    device: &Device,
    config: &StreamConfig,
    format: Format,
    tx: mpsc::Sender<Captured>,
    status: watch::Sender<String>,
) -> Result<Stream>
where
    f32: FromSample<T>,
{
    let mut capture = Capture::new(config.sample_rate.0 as usize, format)?;
    let channels = usize::from(config.channels);
    let failure = status.clone();
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| {
            let now = Instant::now();
            if let Err(e) = capture.push(data, channels, |block| {
                if let Ok(slot) = tx.try_reserve() {
                    slot.send((now, block.to_vec()));
                }
            }) {
                failure.send_replace(e.to_string());
            }
        },
        move |e| {
            status.send_replace(e.to_string());
        },
        None,
    )?)
}

// CoreAudio streams stay on their owning thread; dropping the handle closes
// that thread's stream even when the UI cancels an in-progress device open.
async fn device_thread<T: Send + 'static>(
    open: impl FnOnce(oneshot::Sender<()>) -> Result<(Stream, T)> + Send + 'static,
) -> Result<T> {
    let (stop, stopped) = oneshot::channel();
    let (ready, opened) = oneshot::channel();
    tokio::task::spawn_blocking(move || match open(stop) {
        Ok((_stream, device)) => {
            if ready.send(Ok(device)).is_ok() {
                let _ = stopped.blocking_recv();
            }
        }
        Err(e) => {
            let _ = ready.send(Err(e));
        }
    });
    opened.await?
}

pub struct Microphone {
    _stop: oneshot::Sender<()>,
    blocks: mpsc::Receiver<Captured>,
    failure: watch::Receiver<String>,
    first: Option<Captured>,
}

impl Microphone {
    pub async fn open(format: Format) -> Result<Self> {
        #[cfg(target_os = "macos")]
        mac_permission::authorize().await?;
        let mut mic = device_thread(move |stop| {
            let device = input_device()?;
            let config = device.default_input_config()?;
            let (tx, blocks) = mpsc::channel(format.rate() * 80 / 1000 / (format.bytes() / 2));
            let (status, failure) = watch::channel(String::new());
            let stream = start_stream(&config, |c| {
                native_stream!(
                    config.sample_format(),
                    input_stream(&device, c, format, tx.clone(), status.clone())
                )
            })?;
            Ok((
                stream,
                Self {
                    _stop: stop,
                    blocks,
                    failure,
                    first: None,
                },
            ))
        })
        .await
        .context("opening microphone; check the input device and microphone permission")?;
        let first = timeout(Duration::from_secs(5), mic.receive())
            .await
            .context("microphone returned no audio; check device and microphone permission")??;
        mic.first = Some(first);
        Ok(mic)
    }

    async fn receive(&mut self) -> Result<Captured> {
        loop {
            tokio::select! {
                biased;
                _ = self.failure.changed() => bail!("microphone stopped: {}", self.failure.borrow().as_str()),
                data = self.blocks.recv() => {
                    let data = data.context("microphone stopped")?;
                    if data.0.elapsed() < MAX_AGE { return Ok(data); }
                }
            }
        }
    }

    pub async fn next(&mut self) -> Result<Vec<u8>> {
        if let Some((when, block)) = self.first.take()
            && when.elapsed() < MAX_AGE
        {
            return Ok(block);
        }
        Ok(self.receive().await?.1)
    }
}

struct Playback {
    data: VecDeque<f32>,
    limit: usize,
    last: Option<Instant>,
    primed: bool,
}

impl Playback {
    fn new(rate: usize) -> Self {
        let limit = (rate * 60 / 1000).max(1);
        Self {
            data: VecDeque::with_capacity(limit),
            limit,
            last: None,
            primed: false,
        }
    }

    fn clear(&mut self) {
        self.data.clear();
        self.last = None;
        self.primed = false;
    }

    fn push(&mut self, samples: &[f32], now: Instant) {
        if self
            .last
            .is_some_and(|old| now.duration_since(old) >= MAX_AGE)
        {
            self.clear();
        }
        self.last = Some(now);
        let samples = &samples[samples.len().saturating_sub(self.limit)..];
        self.data
            .drain(..(self.data.len() + samples.len()).saturating_sub(self.limit));
        self.data.extend(samples);
    }

    fn fill<T: Sample + FromSample<f32>>(
        &mut self,
        output: &mut [T],
        channels: usize,
        now: Instant,
    ) {
        if self
            .last
            .is_some_and(|old| now.duration_since(old) >= MAX_AGE)
        {
            self.clear();
        }
        let needed = output.len().div_ceil(channels);
        if !self.primed && self.data.len() < needed.min(self.limit) {
            output.fill(T::EQUILIBRIUM);
            return;
        }
        self.primed = self.data.len() >= needed;
        for frame in output.chunks_mut(channels) {
            let sample = self.data.pop_front().unwrap_or(0.0);
            frame.fill(T::from_sample(sample));
        }
    }
}

fn output_stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: &StreamConfig,
    audio: Arc<Mutex<Playback>>,
    status: watch::Sender<String>,
) -> Result<Stream> {
    let channels = usize::from(config.channels);
    Ok(device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            if let Ok(mut playback) = audio.try_lock() {
                playback.fill(data, channels, Instant::now());
            } else {
                data.fill(T::EQUILIBRIUM);
            }
        },
        move |e| {
            status.send_replace(e.to_string());
        },
        None,
    )?)
}

pub struct Speaker {
    _stop: oneshot::Sender<()>,
    audio: Arc<Mutex<Playback>>,
    failure: watch::Receiver<String>,
    rate: Resampler,
    decoded: Vec<f32>,
    format: Format,
}

impl Speaker {
    pub async fn open(format: Format) -> Result<Self> {
        device_thread(move |stop| {
            let device = cpal::default_host()
                .default_output_device()
                .context("no default speaker")?;
            let config = device.default_output_config()?;
            let rate = config.sample_rate().0 as usize;
            let audio = Arc::new(Mutex::new(Playback::new(rate)));
            let (status, failure) = watch::channel(String::new());
            let stream = start_stream(&config, |c| {
                native_stream!(
                    config.sample_format(),
                    output_stream(&device, c, audio.clone(), status.clone())
                )
            })?;
            Ok((
                stream,
                Self {
                    _stop: stop,
                    audio,
                    failure,
                    rate: Resampler::new(format.rate(), rate)?,
                    decoded: Vec::with_capacity(format.bytes() / 2),
                    format,
                },
            ))
        })
        .await
        .context("opening speaker")
    }

    pub fn play(&mut self, block: Vec<u8>) -> Result<()> {
        ensure!(block.len() == self.format.bytes(), "invalid voice block");
        self.decoded.clear();
        self.decoded.extend(
            block
                .chunks_exact(2)
                .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0),
        );
        let samples = self.rate.convert(&self.decoded)?;
        self.audio.lock().unwrap().push(samples, Instant::now());
        Ok(())
    }

    pub fn reset(&mut self) {
        self.audio.lock().unwrap().clear();
        self.rate.reset();
    }

    pub async fn stopped(&mut self) -> anyhow::Error {
        let _ = self.failure.changed().await;
        anyhow!("speaker stopped: {}", self.failure.borrow().as_str())
    }
}

#[cfg(target_os = "macos")]
mod mac_permission {
    use anyhow::{Result, bail, ensure};
    use block2::RcBlock;
    use objc2::{class, msg_send, runtime::Bool};
    use objc2_foundation::NSString;
    use std::sync::Mutex;

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {
        static AVMediaTypeAudio: &'static NSString;
    }

    fn authorization_status() -> isize {
        // AVFoundation owns the constant and defines this class method to return NSInteger.
        unsafe {
            msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio]
        }
    }

    #[test]
    fn reads_microphone_permission_without_opening_the_device() {
        assert!((0..=3).contains(&authorization_status()));
    }

    pub async fn authorize() -> Result<()> {
        match authorization_status() {
            3 => return Ok(()), // AVAuthorizationStatusAuthorized
            0 => (),            // AVAuthorizationStatusNotDetermined
            _ => bail!(
                "allow Microphone access for this terminal in System Settings → Privacy & Security → Microphone"
            ),
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let tx = Mutex::new(Some(tx));
        let completed = RcBlock::new(move |allowed: Bool| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(allowed.as_bool());
            }
        });
        // AVFoundation copies the block if it calls back after this method returns.
        unsafe {
            let _: () = msg_send![class!(AVCaptureDevice), requestAccessForMediaType: AVMediaTypeAudio, completionHandler: &*completed];
        }
        drop(completed);
        ensure!(
            rx.await?,
            "microphone access denied; allow this terminal in System Settings → Privacy & Security → Microphone"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_first_samples_across_callbacks_and_downmixes_without_clipping() -> Result<()> {
        let mut capture = Capture::new(48_000, Format::Chat)?;
        let stereo = [1.0, -0.5].repeat(240);
        let mut blocks = Vec::new();
        for part in stereo.chunks(48) {
            capture.push(part, 2, |block| blocks.push(block.to_vec()))?;
        }
        assert_eq!(blocks, vec![8192i16.to_le_bytes().repeat(240)]);
        capture.push(&[2.0, -2.0].repeat(120), 1, |block| {
            assert_eq!(block[..4], [255, 127, 0, 128]);
        })?;
        Ok(())
    }

    #[test]
    fn resamples_fractional_device_rates_and_filters_frequencies_above_nyquist() -> Result<()> {
        for format in [Format::Chat, Format::Screen] {
            let mut capture = Capture::new(44_100, format)?;
            let signal: Vec<f32> = (0..44_100)
                .map(|i| (std::f32::consts::TAU * (i % 441) as f32 * 120.0 / 441.0).sin() * 0.5)
                .collect();
            let mut pcm = Vec::new();
            for chunk in signal.chunks(137) {
                capture.push(chunk, 1, |b| pcm.extend_from_slice(b))?;
            }
            assert_eq!(pcm.len(), format.rate() * 2);
            let rms = (pcm[format.bytes()..]
                .chunks_exact(2)
                .map(|s| (f64::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0).powi(2))
                .sum::<f64>()
                / ((pcm.len() - format.bytes()) / 2) as f64)
                .sqrt();
            match format {
                Format::Chat => assert!(rms > 0.34, "12 kHz voice lost: {rms}"),
                Format::Screen => assert!(rms < 0.005, "12 kHz aliased: {rms}"),
            }
        }
        Ok(())
    }

    #[test]
    fn playback_recovers_after_jitter_and_discards_stale_audio() {
        let mut buffer = Playback::new(1000);
        let now = Instant::now();
        let mut stereo = [0i16; 20];
        buffer.push(&[0.25; 5], now);
        buffer.fill(&mut stereo, 2, now);
        assert_eq!(stereo, [0; 20]);
        buffer.push(&[0.5; 5], now);
        buffer.fill(&mut stereo, 2, now);
        assert_eq!(stereo[..10], [8192; 10]);
        assert_eq!(stereo[10..], [16384; 10]);
        buffer.push(&[0.25; 55], now);
        buffer.push(&[0.5; 65], now);
        assert_eq!(buffer.data.len(), 60);
        assert_eq!(buffer.data[0], 0.5);
        buffer.fill(&mut stereo, 2, now + MAX_AGE);
        assert_eq!(stereo, [0; 20]);
        buffer.push(&[0.5; 20], now + MAX_AGE);
        buffer.clear();
        buffer.fill(&mut stereo, 2, now + MAX_AGE);
        assert_eq!(stereo, [0; 20]);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires an explicitly configured ALSA virtual capture endpoint"]
    async fn native_microphone_delivers_fullband_audio() -> Result<()> {
        ensure!(
            std::env::var("XX_TEST_VIRTUAL_AUDIO").as_deref() == Ok("1")
                && std::env::var_os("ALSA_CONFIG_PATH").is_some(),
            "configure the ALSA null input before running this test"
        );
        let mut mic = Microphone::open(Format::Chat).await?;
        for _ in 0..4 {
            assert_eq!(
                timeout(Duration::from_secs(2), mic.next()).await??.len(),
                Format::Chat.bytes()
            );
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "uses the native default output device, plays silence"]
    async fn native_speaker_drains_fullband_audio() -> Result<()> {
        let mut speaker = Speaker::open(Format::Chat).await?;
        for _ in 0..8 {
            speaker.play(vec![0; Format::Chat.bytes()])?;
        }
        let start = Instant::now();
        loop {
            if speaker.audio.lock().unwrap().data.is_empty() {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(2),
                "output callback did not run"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        Ok(())
    }
}
