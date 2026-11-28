use super::*;
use ::windows::Win32::Graphics::{
    Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_STAGING, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    },
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};
use std::time::{Duration, Instant};
use windows_capture::{
    capture::{Context as CaptureContext, GraphicsCaptureApiHandler},
    frame::Frame as WinFrame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    settings::*,
    window::Window,
};

pub async fn list() -> Result<Vec<(String, String)>> {
    Ok(Window::enumerate()?
        .into_iter()
        .filter_map(|w| Some(((w.as_raw_hwnd() as usize).to_string(), w.title().ok()?)))
        .filter(|(_, t)| !t.is_empty())
        .collect())
}
struct Handler {
    edge: usize,
    fallback_interval: Option<Duration>,
    next_due: Option<Instant>,
    rgb: Vec<u8>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging: Option<(D3D11_TEXTURE2D_DESC, ID3D11Texture2D)>,
}
impl Handler {
    fn read_pixels(&mut self, frame: &WinFrame) -> Result<(usize, usize)> {
        // The capture callback owns this selected window's texture for the duration of this method.
        let source = unsafe { frame.as_raw_texture() };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { source.GetDesc(&mut desc) };
        ensure!(
            desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM,
            "unexpected capture pixel format"
        );
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.BindFlags = 0;
        desc.MiscFlags = 0;
        if self
            .staging
            .as_ref()
            .is_none_or(|(cached, _)| *cached != desc)
        {
            let mut texture = None;
            unsafe {
                self.device
                    .CreateTexture2D(&desc, None, Some(&mut texture))?
            };
            self.staging = Some((desc, texture.context("creating capture staging texture")?));
        }
        let (_, staging) = self.staging.as_ref().unwrap();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            self.context.CopyResource(staging, source);
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let (w, h, stride) = (
            desc.Width as usize,
            desc.Height as usize,
            mapped.RowPitch as usize,
        );
        // D3D11 supplies RowPitch bytes per mapped row. The mapping and texture
        // stay alive through conversion, then are released before IPC can block.
        let data = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), stride * h) };
        let size = convert_bgr(data, w, h, stride, 4, self.edge, &mut self.rgb);
        unsafe { self.context.Unmap(staging, 0) };
        size
    }
}
impl GraphicsCaptureApiHandler for Handler {
    type Flags = (usize, Option<Duration>);
    type Error = std::io::Error;
    fn new(ctx: CaptureContext<Self::Flags>) -> std::io::Result<Self> {
        Ok(Self {
            edge: ctx.flags.0,
            fallback_interval: ctx.flags.1,
            next_due: None,
            rgb: Vec::new(),
            device: ctx.device,
            context: ctx.device_context,
            staging: None,
        })
    }
    fn on_frame_arrived(
        &mut self,
        f: &mut WinFrame,
        _: InternalCaptureControl,
    ) -> std::io::Result<()> {
        if let Some(period) = self.fallback_interval {
            let now = Instant::now();
            let due = self.next_due.unwrap_or(now);
            if now + Duration::from_millis(1) < due {
                return Ok(());
            }
            // Keep the phase across early callbacks. Rebase after the window was idle.
            self.next_due = Some(if now >= due + period {
                now + period
            } else {
                due + period
            });
        }
        let size = self.read_pixels(f).map_err(std::io::Error::other)?;
        write_ppm(size, &self.rgb).map_err(std::io::Error::other)
    }
    fn on_closed(&mut self) -> std::io::Result<()> {
        Err(std::io::Error::other("shared window closed"))
    }
}
pub fn native(args: &[String]) -> Result<()> {
    let [id, fps, edge] = args else {
        bail!("invalid capture request")
    };
    let (id, fps, edge) = (
        id.parse::<usize>()?,
        parse_fps(fps)?,
        edge.parse::<usize>()?,
    );
    ensure!(
        id != 0 && (64..=MAX).contains(&edge),
        "invalid capture arguments"
    );
    let period = Duration::from_secs_f64(1. / f64::from(fps));
    let (capture_interval, fallback_interval) =
        if GraphicsCaptureApi::is_minimum_update_interval_supported()? {
            (MinimumUpdateIntervalSettings::Custom(period), None)
        } else {
            (MinimumUpdateIntervalSettings::Default, Some(period))
        };
    let settings = Settings::new(
        Window::from_raw_hwnd(id as *mut _),
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        capture_interval,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        (edge, fallback_interval),
    );
    Handler::start(settings)?;
    Ok(())
}
pub async fn stream(id: String, fps: u32, edge: usize, out: Output) -> Result<()> {
    let mut cmd = helper()?;
    cmd.args(["_capture", &id, &fps.to_string(), &edge.to_string()]);
    pump(cmd, out).await
}
