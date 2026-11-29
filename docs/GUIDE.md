# Using xx

Share a terminal window or pane as live pixels over a direct, end-to-end encrypted connection. Both people can chat and talk during the session. The sender keeps control of the shared window.

## Installation

The repository and release downloads are private. Sign in to GitHub CLI with an account that has read access (`gh auth login`). Then run the install command for your shell on each device. [Install commands](../README.md)

The installer verifies the native release archive against its SHA-256 manifest, installs the executable for the current user, and sets up FFmpeg for voice. On macOS it uses Homebrew when the audio tools are missing. On Debian/Ubuntu, Fedora, and Arch Linux it installs missing audio and GStreamer capture packages through the system package manager. Wayland window selection also requires a working desktop portal for the compositor. On Windows it uses WinGet when the audio tools are missing. Dependency installation may prompt for administrator access. Open a new terminal and run `xx --version` and `xx demo`.

### Manual download

Download the archive for each device and extract it into a directory of your choice. These files and the `SHA256SUMS` manifest are attached to the release. [xx 0.2.2 downloads](https://github.com/Luthiraa/xx/releases/tag/v0.2.2)

| Device | Archive |
| --- | --- |
| macOS 14+ on Apple Silicon | `xx-0.2.2-macos-arm64.tar.gz` |
| macOS 14+ on Intel | `xx-0.2.2-macos-x86_64.tar.gz` |
| GNU/Linux on x86-64 (built on Ubuntu 22.04) | `xx-0.2.2-linux-x86_64.tar.gz` |
| GNU/Linux on ARM64 (built on Ubuntu 22.04) | `xx-0.2.2-linux-arm64.tar.gz` |
| Windows on x86-64 | `xx-0.2.2-windows-x86_64.zip` |

For example, on an Apple Silicon Mac, run these commands in the download directory. The first command prints the archive digest for comparison with its entry in `SHA256SUMS`.

```sh
shasum -a 256 xx-0.2.2-macos-arm64.tar.gz
tar -xzf xx-0.2.2-macos-arm64.tar.gz
./xx demo
```

On Linux or Intel macOS, substitute the matching archive name. Linux provides `sha256sum` for checking the digest. On Windows, use `Get-FileHash` and extract the ZIP, then run `.\xx.exe demo` from the extracted folder in PowerShell.

The commands below use `xx` for an executable on your PATH. From the extracted folder, use `./xx` on macOS and Linux or `.\xx.exe` in PowerShell.

### Build from source

Build with Rust 1.88 or later and a native C compiler. The macOS build uses the Xcode Command Line Tools for its ScreenCaptureKit bridge. With Cargo installed, this command builds the tagged release and installs the executable in Cargo’s binary directory.

```sh
cargo install --git https://github.com/Luthiraa/xx.git --tag v0.2.2 --locked xx
```

To build in a local checkout instead, run the following commands.

```sh
cargo build --release --locked
./target/release/xx
```

On Windows, launch the local build with `.\target\release\xx.exe`.

## Run

Run `xx` to open the menu. It offers **Share a window**, **Share a pane**, **Join with an invitation**, and **Local pixel preview**. Run the sender from a separate control window so the window you share stays usable.

1. Run `xx share` on the sender and select the terminal window. For a pane, run `xx share --pane`. Drag across the pane or click two opposite corners in the preview. Press **Enter** or click **Share** to confirm the outlined area. Press **R** or click **Reset** to start over.
2. Send the complete invitation beginning with `xx://` privately to the viewer. It grants access to one session. Leave the sender on **Waiting for one viewer**.
3. Run `xx join` on the viewer, paste the invitation at the hidden prompt, and press Enter. Either side can press **q** or **Ctrl+C** to end the session.

On Windows, a v0.2.2 viewer can also read the invitation from the clipboard in PowerShell. This works with a v0.2.1 sender. Type the command below at the PowerShell prompt, copy the invitation from your private message, then return to PowerShell and press **Enter**.

```powershell
Get-Clipboard -Raw | xx join
```

`xx demo` runs both encrypted endpoints locally with an animated test image. Press **c** to try chat with a local echo. The demo uses no audio devices.

## Chat and voice

Run `xx` 0.2.0 or later on both devices. After the viewer connects, either person can use the following controls in their `xx` terminal.

| Key | Action |
| --- | --- |
| **c** | Open chat. Type or paste a message, then press **Enter** to send. |
| **Esc** in chat | Return to the share. An unread count appears when a message arrives. |
| **m** or **F2** | Turn your microphone on or off. **F2** also works while typing in chat. |
| **s** or **F3** | Turn playback of the other person’s voice on or off. **F3** also works in chat. |
| **q** outside chat or **Ctrl+C** | End the session on both devices. |

Mic and sound both start off. For a two-way call, each person enables both. Recording uses `ffmpeg` and playback uses `ffplay` from the local PATH. macOS uses AVFoundation, Linux uses a PulseAudio-compatible source, and Windows uses DirectShow. To choose another microphone, set `XX_MICROPHONE` to its name (or AVFoundation index) before launching `xx`. [FFmpeg device documentation](https://ffmpeg.org/ffmpeg-devices.html)

Chat, microphone status, voice audio and pixels share the invitation-authenticated TLS 1.3 connection. Voice uses 16 kHz mono audio in 20 ms blocks. Each terminal keeps up to 64 messages in memory for the session. Older versions of `xx` can still connect for screen sharing.

## Capture and display

| Sender | Capture backend |
| --- | --- |
| macOS 14+ | ScreenCaptureKit captures the selected window. Grant Screen Recording permission to the hosting terminal when prompted and reopen it if required. |
| Windows 10 version 2004+ or Windows 11 | Windows Graphics Capture captures the selected window through Direct3D. |
| Linux X11 | XComposite reads the selected window’s backing pixmap. With the DAMAGE extension, capture sleeps until the window changes. Other truecolor X servers with Composite use timed capture. |
| Linux Wayland | The desktop’s ScreenCast portal presents its system window picker. Requires a portal backend that offers window sources, PipeWire, and GStreamer with `gst-launch-1.0`, `pipewiresrc`, `videorate`, `videoconvert`, `videoscale`, and `pnmenc`. |

A pane is a fixed rectangle in the preview. Reselect it after rearranging splits or resizing the source window. To share a tab, keep it visible in the source window and run `xx` in another window. For exact bounds, use `xx share --window ID --crop X,Y,W,H`. `xx windows` lists IDs. Crop coordinates use capture pixels after scaling.

Kitty renders changed areas of the image directly. iTerm2 and WezTerm receive inline PNG tiles for small changes. Tile edges align with both source pixels and terminal cells. Dense changes and window resizes redraw the whole image. Windows Terminal with SIXEL support, mlterm and other SIXEL viewers can render a 216-color raster. Other terminals use truecolor half-blocks at two samples per cell. Choose a renderer explicitly with `xx join --renderer kitty|iterm|sixel|blocks`. Run the viewer directly in its terminal emulator for full-resolution graphics.

## Direct networking

The sender prints a local address and an available TCP port by default. On the same LAN, the viewer needs a route to that address and permission through the sender’s firewall. Across networks, use reachable IPv6 or a TCP port forwarded to the sender. Two peers behind restrictive NATs without an inbound route cannot connect. xx runs without a relay, signaling service or account.

```sh
xx share --listen 0.0.0.0:49200 --advertise example.net:49200
xx share --listen '[::]:49200' --advertise '[2001:db8::42]:49200'
```

Replace the example address with your reachable address. The invitation pins the sender’s freshly generated certificate and carries a separate 256-bit viewer credential. The viewer verifies the certificate and its TLS handshake signature before sending that credential. The first authenticated viewer consumes the listener. xx keeps keys and frames in memory and creates no session files. The terminal, clipboard, and channel used to send the invitation have their own retention behavior.

## Performance

Sharing defaults to a **1920-pixel maximum edge and 120 fps**. Capture preserves the window’s aspect ratio. The local preview renders a 1920 × 1080 animation through both encrypted endpoints. Run `xx share --fps 240` or `xx demo --fps 240` to request the highest rate. The sender accepts any ceiling from 1 to 240 fps. Actual frame rate depends on source activity, refresh rate, the connection and the receiving terminal. Full-screen video can require substantially more bandwidth than text. Use `--edge 1280` to reduce it.

The endpoints negotiate their pixel format inside the pinned TLS 1.3 connection. For large changes, current peers use Zstandard. During scrolling, the sender identifies rows the viewer can reuse and sends replacement rows. For other motion, it can transmit differences inside changed tiles. All three paths preserve the original capture pixels exactly. Older peers can use the previous zlib formats.

Capture keeps the newest unsent frame. The sender adjusts how many updates may await acknowledgements, up to 32. When large updates slow down, it gradually increases the limit again to avoid a burst of stale frames. The viewer can decrypt one update ahead while drawing.

Native Kitty can move existing pixels during scrolling and apply corrections in the same terminal update. Truecolor half-blocks and SIXEL with known cell dimensions repaint the cells covering changed regions. Idle sessions exchange a heartbeat each second. A transfer may take longer than 12 seconds while bytes keep arriving. An uninterrupted 12-second stall ends the session.

### 1080p measurements

These measurements compare v0.2.0 and v0.2.1 release builds on Apple Silicon. The cursor is 9 × 17 pixels on a 1920 × 1080 text image with a matching viewport in a 192-column terminal.

| Workload and measurement | v0.2.0 | v0.2.1 |
| --- | ---: | ---: |
| Cursor update, median frame publication through local TLS and iTerm-compatible output generation | 2.54 ms | 0.179 ms |
| Cursor update, bytes written to the terminal | 1,425,836 | 2,236 |
| Scrolling text by 128 pixels, compressed pixel payload | 211,878 bytes | 21,828 bytes |
| Scrolling an FFmpeg test pattern by 128 pixels into a blank band, compressed pixel payload | 152,247 bytes | 178 bytes |
| Continuous FFmpeg motion, median time to encode a frame | 2.13 ms | 1.92 ms |

The cursor benchmark sends each frame through both authenticated TLS endpoints, decodes the pixels and generates inline PNG commands. Cursor latency is the median of three runs of 100 updates each. It excludes desktop capture, network transit, emulator painting and display refresh. A separate renderer-only test on the same grid took 2.04 ms to generate a cursor update in v0.2.0 and 6.79 µs in v0.2.1. A full redraw took about 2.02 ms in both. Fractional viewport scaling can require larger tiles.

Run the following benchmark in a source checkout. It uses a generated HD image by default. Set `XX_BENCH_RGB` to a 1920 × 1080 packed RGB file to use your own image.

```sh
cargo test --release --locked hd_cursor_latency -- --ignored --nocapture
```

The blank-band test uses the first 1920 × 1080 RGB frame from FFmpeg’s `testsrc2`, moves its lower 952 rows to the top, and fills the bottom 128 rows with black. The payload sizes count compressed frame data before protocol headers and TLS. The separate continuous-motion test uses 47 consecutive transitions and checks every decoded frame against the source.

A separate test fed a 120 Hz HD source through both TLS peers and Kitty 0.45’s native graphics parser, with 40 ms of simulated delay each way. Scrolling text went from 116 to 120 fps, and continuous `testsrc2` motion went from 47 to 49 fps. Each result is the median of three runs. The final parsed image matched all 2,073,600 source pixels in each run. Physical display refresh and desktop capture are outside these measurements.

## Validation

In a source checkout, run `cargo test --release --locked` for authentication, frame integrity, pane selection, chat, voice, backpressure, and disconnect checks. On macOS or Linux, `python3 tests/chat_pty.py ./target/release/xx` exercises chat and terminal restoration with the built executable. The TCP integration check needs permission to bind a loopback socket. On Linux, `xvfb-run -a cargo test --release --locked --test x11_capture -- --ignored` verifies idle capture, redraw, resize and window closure.
