use super::*;
use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchQueueAttr};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{
    NSDate, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSRunLoop, NSString,
};
use objc2_screen_capture_kit::{
    SCContentFilter, SCFrameStatus, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType, SCWindow,
};
use std::{
    io::Write,
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

// ScreenCaptureKit supplies an immutable snapshot on its completion queue. Transfer
// the retained snapshot to AppKit's main thread, where all window queries take place.
struct Content(Retained<SCShareableContent>);
unsafe impl Send for Content {}

fn shareable_content() -> Result<Retained<SCShareableContent>> {
    let (tx, rx) = mpsc::channel();
    let reply = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let result = unsafe {
                if let Some(error) = error.as_ref() {
                    Err(anyhow::anyhow!("{}", error.localizedDescription()))
                } else {
                    Retained::retain(content)
                        .map(Content)
                        .context("ScreenCaptureKit returned no windows")
                }
            };
            let _ = tx.send(result);
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &reply,
        );
    }
    drop(reply);
    let run_loop = NSRunLoop::mainRunLoop();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match rx.try_recv() {
            Ok(result) => return result.map(|content| content.0),
            Err(mpsc::TryRecvError::Empty) if Instant::now() >= deadline => {
                bail!("Timed out waiting for macOS to list windows.")
            }
            Err(mpsc::TryRecvError::Empty) => autoreleasepool(|_| {
                run_loop.runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.02))
            }),
            Err(mpsc::TryRecvError::Disconnected) => bail!("ScreenCaptureKit stopped responding"),
        }
    }
}

// The retained IOSurface-backed buffer belongs to one writer. CoreVideo's read
// lock synchronizes its CPU access with the capture producer.
struct Surface(CFRetained<CVPixelBuffer>);
unsafe impl Send for Surface {}

// Accelerate performs the channel shuffle in parallel for large HD windows.
#[repr(C)]
struct ImageBuffer {
    data: *mut std::ffi::c_void,
    height: usize,
    width: usize,
    row_bytes: usize,
}
#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    fn vImageConvert_BGRA8888toRGB888(src: &ImageBuffer, dst: &ImageBuffer, flags: u32) -> isize;
}

struct OutputState {
    latest: Arc<Mutex<Option<Surface>>>,
    writer: thread::Thread,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[ivars = OutputState]
    #[name = "XXScreenOutput"]
    struct ScreenOutput;

    unsafe impl NSObjectProtocol for ScreenOutput {}
    unsafe impl SCStreamOutput for ScreenOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn frame(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Screen || !complete(sample) {
                return;
            }
            if let Some(image) = unsafe { sample.image_buffer() } {
                self.ivars().latest.lock().unwrap().replace(Surface(image));
                self.ivars().writer.unpark();
            }
        }
    }

    unsafe impl SCStreamDelegate for ScreenOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            fail(error.localizedDescription());
        }
    }
);

fn complete(sample: &CMSampleBuffer) -> bool {
    unsafe {
        if !sample.is_valid() {
            return false;
        }
        let Some(attachments) = sample.sample_attachments_array(false) else {
            return false;
        };
        if attachments.count() == 0 {
            return false;
        }
        // CoreMedia specifies one attachment dictionary per sample. ScreenCaptureKit's
        // status key carries an NSNumber only for buffers describing video frames.
        let info = attachments
            .value_at_index(0)
            .cast::<NSDictionary<NSString, AnyObject>>();
        info.as_ref()
            .and_then(|dict| dict.objectForKey(SCStreamFrameInfoStatus))
            .and_then(|value| value.downcast::<NSNumber>().ok())
            .is_some_and(|status| status.integerValue() == SCFrameStatus::Complete.0)
    }
}

fn fail(error: impl std::fmt::Display) -> ! {
    eprintln!("{error}");
    std::process::exit(1);
}

fn read_pixels(surface: Surface, rgb: &mut Vec<u8>) -> Result<(usize, usize)> {
    let buffer = &*surface.0;
    let w = CVPixelBufferGetWidth(buffer);
    let h = CVPixelBufferGetHeight(buffer);
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    ensure!(
        (1..=MAX).contains(&w)
            && (1..=MAX).contains(&h)
            && stride >= w * 4
            && CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_32BGRA,
        "unsupported capture buffer"
    );
    rgb.resize(w * h * 3, 0);
    unsafe {
        let flags = CVPixelBufferLockFlags::ReadOnly;
        ensure!(
            CVPixelBufferLockBaseAddress(buffer, flags) == 0,
            "could not lock capture buffer"
        );
        let input = ImageBuffer {
            data: CVPixelBufferGetBaseAddress(buffer),
            width: w,
            height: h,
            row_bytes: stride,
        };
        let output = ImageBuffer {
            data: rgb.as_mut_ptr().cast(),
            width: w,
            height: h,
            row_bytes: w * 3,
        };
        let converted =
            !input.data.is_null() && vImageConvert_BGRA8888toRGB888(&input, &output, 0) == 0;
        CVPixelBufferUnlockBaseAddress(buffer, flags);
        ensure!(converted, "could not convert capture pixels");
    }
    Ok((w, h))
}

fn capture(window: &SCWindow, fps: u32, edge: usize, app: &NSApplication) -> Result<()> {
    let filter = unsafe {
        SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), window)
    };
    let config = unsafe {
        let size = filter.contentRect().size;
        ensure!(size.width > 0. && size.height > 0., "empty window");
        let scale =
            f64::from(filter.pointPixelScale()).min(edge as f64 / size.width.max(size.height));
        let config = SCStreamConfiguration::new();
        config.setWidth((size.width * scale).max(1.) as usize);
        config.setHeight((size.height * scale).max(1.) as usize);
        config.setShowsCursor(false);
        config.setIgnoreShadowsSingleWindow(true);
        config.setIgnoreGlobalClipSingleWindow(true);
        config.setPixelFormat(kCVPixelFormatType_32BGRA);
        config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
        config.setQueueDepth(3);
        config
    };
    let latest = Arc::new(Mutex::new(None));
    let incoming = latest.clone();
    let writer = thread::Builder::new()
        .name("xx-pixels".into())
        .spawn(move || {
            let mut rgb = Vec::new();
            loop {
                let frame = incoming.lock().unwrap().take();
                if let Some(frame) = frame {
                    // Release the CoreVideo surface before a slow pipe can block.
                    if let Err(error) =
                        read_pixels(frame, &mut rgb).and_then(|size| write_ppm(size, &rgb))
                    {
                        fail(error);
                    }
                } else {
                    thread::park();
                }
            }
        })?;
    let this = ScreenOutput::alloc().set_ivars(OutputState {
        latest,
        writer: writer.thread().clone(),
    });
    let output: Retained<ScreenOutput> = unsafe { msg_send![super(this), init] };
    let queue = DispatchQueue::new("xx.capture", DispatchQueueAttr::SERIAL);
    unsafe {
        let stream = SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &config,
            Some(ProtocolObject::from_ref(&*output)),
        );
        stream
            .addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
            .map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))?;
        let started = RcBlock::new(|error: *mut NSError| {
            if let Some(error) = error.as_ref() {
                fail(error.localizedDescription());
            }
        });
        stream.startCaptureWithCompletionHandler(Some(&started));
        // Retain the stream and its delegate while AppKit dispatches events.
        app.run();
    }
    Ok(())
}

pub fn native(args: &[String]) -> Result<()> {
    let selection = match args {
        [action] if action == "list" => None,
        [id, fps, edge] => {
            let (id, fps, edge) = (id.parse::<u32>()?, parse_fps(fps)?, edge.parse::<usize>()?);
            ensure!(
                id != 0 && (64..=MAX).contains(&edge),
                "invalid capture arguments"
            );
            Some((id, fps, edge))
        }
        _ => bail!("invalid capture request"),
    };
    let main = MainThreadMarker::new().context("capture must start on the main thread")?;
    ensure!(
        objc2::available!(macos = 14.0),
        "Screen sharing requires macOS 14 or later."
    );
    ensure!(
        CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess(),
        "Allow Screen Recording for this terminal in System Settings, then reopen the terminal."
    );
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        let windows = unsafe { shareable_content()?.windows() };
        if let Some((id, fps, edge)) = selection {
            let target = windows
                .iter()
                .find(|w| unsafe { w.windowID() == id })
                .context("The selected window is no longer visible.")?;
            return capture(&target, fps, edge, &app);
        }
        let list: Vec<_> = windows
            .iter()
            .filter_map(|window| unsafe {
                let size = window.frame().size;
                if window.windowLayer() != 0 || size.width < 16. || size.height < 16. {
                    return None;
                }
                let app = window
                    .owningApplication()
                    .map(|a| a.applicationName().to_string())
                    .unwrap_or_else(|| "Window".into());
                let title = window
                    .title()
                    .map(|s| s.to_string())
                    .filter(|s| !s.is_empty())
                    .map_or_else(|| app.clone(), |title| format!("{app}  ·  {title}"));
                Some((window.windowID().to_string(), title))
            })
            .collect();
        let mut out = std::io::stdout().lock();
        serde_json::to_writer(&mut out, &list)?;
        out.flush()?;
        Ok(())
    })
}

pub async fn list() -> Result<Vec<(String, String)>> {
    let out = helper()?
        .args(["_capture", "list"])
        .kill_on_drop(true)
        .output()
        .await?;
    ensure!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::{ClassType, sel};
    use objc2_core_video::CVPixelBufferCreate;
    use std::ptr::NonNull;

    #[test]
    fn screen_capture_kit_accepts_rust_output() {
        let class = ScreenOutput::class();
        assert!(class.responds_to(sel!(stream:didOutputSampleBuffer:ofType:)));
        assert!(class.responds_to(sel!(stream:didStopWithError:)));
        let this = ScreenOutput::alloc().set_ivars(OutputState {
            latest: Arc::new(Mutex::new(None)),
            writer: thread::current(),
        });
        unsafe {
            let output: Retained<ScreenOutput> = msg_send![super(this), init];
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &SCContentFilter::new(),
                &SCStreamConfiguration::new(),
                Some(ProtocolObject::from_ref(&*output)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    None,
                )
                .unwrap();
        }
    }

    #[test]
    fn reads_real_core_video_buffer_with_padded_rows() -> Result<()> {
        let mut raw = std::ptr::null_mut();
        let buffer = unsafe {
            assert_eq!(
                CVPixelBufferCreate(
                    None,
                    2,
                    2,
                    kCVPixelFormatType_32BGRA,
                    None,
                    NonNull::from(&mut raw)
                ),
                0
            );
            let buffer = CFRetained::from_raw(NonNull::new(raw).unwrap());
            let flags = CVPixelBufferLockFlags::empty();
            assert_eq!(CVPixelBufferLockBaseAddress(&buffer, flags), 0);
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            let data = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
            data.copy_from_nonoverlapping([1, 2, 3, 255, 4, 5, 6, 255].as_ptr(), 8);
            data.add(stride)
                .copy_from_nonoverlapping([7, 8, 9, 255, 10, 11, 12, 255].as_ptr(), 8);
            assert_eq!(CVPixelBufferUnlockBaseAddress(&buffer, flags), 0);
            buffer
        };
        let mut rgb = Vec::new();
        assert_eq!(read_pixels(Surface(buffer), &mut rgb)?, (2, 2));
        assert_eq!(rgb, [3, 2, 1, 6, 5, 4, 9, 8, 7, 12, 11, 10]);
        Ok(())
    }
}
