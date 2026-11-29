# Using xx

Start a direct, end-to-end encrypted conversation between two terminals. Both people can type and enable voice. Screen sharing is a separate session for sending a window or pane as live pixels.

## Installation

The repository and release downloads are private. Sign in to GitHub CLI with an account that has read access (`gh auth login`). Then run the install command for your shell on each device. [Install commands](../README.md)

The installer verifies the native archive against its SHA-256 manifest and installs the executable for the current user. Voice uses the operating system’s audio devices. The Linux installer checks for ALSA and GStreamer capture packages and installs missing dependencies through the system package manager on supported distributions. Wayland window selection requires a working desktop portal. Open a new terminal and run `xx --version`.

### Manual download

Download the archive for each device and extract it into a directory of your choice. These files and the `SHA256SUMS` manifest are attached to the release. [xx 0.3.0 downloads](https://github.com/Luthiraa/xx/releases/tag/v0.3.0)

| Device | Archive |
| --- | --- |
| macOS 14+ on Apple Silicon | `xx-0.3.0-macos-arm64.tar.gz` |
| macOS 14+ on Intel | `xx-0.3.0-macos-x86_64.tar.gz` |
| GNU/Linux on x86-64 (built on Ubuntu 22.04) | `xx-0.3.0-linux-x86_64.tar.gz` |
| GNU/Linux on ARM64 (built on Ubuntu 22.04) | `xx-0.3.0-linux-arm64.tar.gz` |
| Windows on x86-64 | `xx-0.3.0-windows-x86_64.zip` |

For example, on an Apple Silicon Mac, run these commands in the download directory. The first command prints the archive digest for comparison with its entry in `SHA256SUMS`.

```sh
shasum -a 256 xx-0.3.0-macos-arm64.tar.gz
tar -xzf xx-0.3.0-macos-arm64.tar.gz
./xx demo
```

On Linux or Intel macOS, substitute the matching archive name. Linux provides `sha256sum` for checking the digest. On Windows, use `Get-FileHash` and extract the ZIP, then run `.\xx.exe demo` from the extracted folder in PowerShell.

The commands below use `xx` for an executable on your PATH. From the extracted folder, use `./xx` on macOS and Linux or `.\xx.exe` in PowerShell.

### Build from source

Build with Rust 1.88 or later and your platform’s native build tools. Windows uses the MSVC Rust toolchain, Visual Studio Build Tools with Desktop development with C++, and the Windows SDK. macOS uses Xcode Command Line Tools and the system SDK. Linux source builds need ALSA development headers and pkg-config.

To install the viewer shown in the README recording, first sign in to GitHub CLI with repository access. Run these commands from a directory where you want to clone xx. They work in PowerShell, macOS, and Linux.

```sh
gh repo clone Luthiraa/xx
cargo install --locked --path xx
```

If you already have the repository, run `git pull --ff-only` on `main` and `cargo install --locked --path .` inside the checkout. Only the viewing machine needs the updated zoom and rendering code.

To install the tagged v0.3.0 source instead, run this command with Git configured to read the private repository.

```sh
cargo install --git https://github.com/Luthiraa/xx.git --tag v0.3.0 --locked xx
```

To try the tagged version alongside an existing install, clone the private repository into a new folder with your signed-in GitHub CLI, then build. The same commands work in PowerShell, macOS, and Linux.

```sh
gh repo clone Luthiraa/xx xx-0.3.0 -- --branch v0.3.0 --depth 1
cd xx-0.3.0
cargo build --release --locked
```

On the host, run `./target/release/xx chat` (PowerShell: `.\target\release\xx.exe chat`). On the second machine run the same executable with `join`, paste the host’s complete invitation, and press Enter. Using the executable path selects the version you just built even if an older xx is on your PATH.

## Run

Run `xx` to open the menu. **Start a chat** is the first option.

### Start a conversation

1. On one device, run `xx chat`. Send the complete `xx://` invitation privately to the other person and keep the terminal open.
2. On the other device, run `xx join`, paste the invitation at the hidden prompt, and press **Enter**. Both terminals open the conversation ready to type.
3. Press **Enter** to send, **F2** to toggle your microphone, **F3** to toggle playback, and **Esc** to end the conversation. Both peers need v0.3.0 or later for a chat invitation.

In PowerShell you can type `Get-Clipboard -Raw | xx join`, copy the invitation from the private message, then press **Enter**. This reads the invitation from the clipboard and keeps it out of the shell command line.

### Share a screen

Open a separate control terminal so the source window stays usable. You can also keep a chat running in its own terminal while sharing.

1. Run `xx share` on the sender and select the terminal window. For a pane, run `xx share --pane`. Drag across the pane or click two opposite corners in the preview. Press **Enter** or click **Share** to confirm the outlined area. Press **R** or click **Reset** to start over.
2. Send the complete invitation beginning with `xx://` privately to the viewer. It grants access to one session. Leave the sender on **Waiting for one viewer**.
3. Run `xx join` on the viewer, paste the invitation at the hidden prompt, and press Enter. The viewer starts with the entire share in view. Press **z** to read a smaller area at higher detail, use the **arrow keys** to move around, and press **z** again to see the whole share. Either side can press **q** or **Ctrl+C** to end the session.

`xx demo` runs both encrypted endpoints locally with an animated test image. Press **c** to try chat with a local echo. The demo uses no audio devices.

## Chat and voice

In a screen-sharing session, peers running v0.2.0 or later can also use the following controls.

| Key | Action |
| --- | --- |
| **c** | Open chat. Type or paste a message, then press **Enter** to send. |
| **Esc** in chat | Return to the share. An unread count appears when a message arrives. |
| **m** or **F2** | Turn your microphone on or off. **F2** also works while typing in chat. |
| **s** or **F3** | Turn playback of the other person’s voice on or off. **F3** also works in chat. |
| **q** outside chat or **Ctrl+C** | End the session on both devices. |

Voice opens the operating system’s default microphone and output device. To select a different input, set `XX_MICROPHONE` to its exact name or zero-based input index before starting xx. Mic and playback both start off. For a two-way call, each person enables both. The terminal displays the local microphone and playback state, and indicates when the other microphone is live. Grant the terminal access to the microphone if the operating system prompts.

Direct chat carries 48 kHz mono PCM in 5 ms blocks. A live mic uses about 768 kbit/s before TLS and transport overhead. Screen-sharing sessions use the existing 16 kHz, 20 ms voice format for compatibility. The native audio callback requests a 5 ms buffer where the device supports it. Drivers, device buffers, network transit and playback all add to call latency.

Messages, microphone status, audio, and optional screen data use the authenticated TLS 1.3 connection. xx keeps up to 64 messages in memory per conversation. Older screen-sharing peers can continue to use their negotiated formats.

## Capture and display

| Sender | Capture backend |
| --- | --- |
| macOS 14+ | ScreenCaptureKit captures the selected window. Grant Screen Recording permission to the hosting terminal when prompted and reopen it if required. |
| Windows 10 version 2004+ or Windows 11 | Windows Graphics Capture captures the selected window through Direct3D. |
| Linux X11 | XComposite reads the selected window’s backing pixmap. With the DAMAGE extension, capture sleeps until the window changes. Other truecolor X servers with Composite use timed capture. |
| Linux Wayland | The desktop’s ScreenCast portal presents its system window picker. Requires a portal backend that offers window sources, PipeWire, and GStreamer with `gst-launch-1.0`, `pipewiresrc`, `videorate`, `videoconvert`, `videoscale`, and `pnmenc`. |

A pane is a fixed rectangle in the preview. Reselect it after rearranging splits or resizing the source window. To share a tab, keep it visible in the source window and run `xx` in another window. For exact bounds, use `xx share --window ID --crop X,Y,W,H`. `xx windows` lists IDs. Crop coordinates use capture pixels after scaling.

**Viewing from PowerShell.** Open a PowerShell tab in Windows Terminal 1.22 or later and run `xx demo`. Look for **SIXEL** in the header. This renders pixels inside the terminal. Make the window larger to fit more detail, or press **z** to read a particular part of a shared window. If the header says **Blocks**, the viewer is drawing with text characters. Start Windows Terminal with `wt` and run xx directly in that window. [Windows Terminal SIXEL support](https://devblogs.microsoft.com/commandline/windows-terminal-preview-1-22-release/)

Windows Terminal uses up to 256 colors per image tile. When a shared window is too large to fit, the viewer averages each output pixel’s source area to keep thin strokes visible. Kitty can render changed image regions directly. iTerm2 and WezTerm receive inline PNG tiles. The block renderer uses four filtered samples per character and chooses a foreground, background and quadrant glyph to preserve edges. To select a renderer manually, use `xx join --renderer kitty|iterm|sixel|blocks`.

## Direct networking

The host includes a local address and an available TCP port in the invitation by default. On the same LAN, the viewer needs a route to that address and permission through the sender’s firewall. Across networks, use reachable IPv6 or a TCP port forwarded to the sender. Two peers behind restrictive NATs without an inbound route cannot connect. xx runs without a relay, signaling service or account.

```sh
xx chat --listen 0.0.0.0:49200 --advertise example.net:49200
xx share --listen '[::]:49200' --advertise '[2001:db8::42]:49200'
```

Replace the example address with your reachable address. The invitation pins the sender’s freshly generated certificate and carries a separate 256-bit viewer credential. The viewer verifies the certificate and its TLS handshake signature before sending that credential. The first authenticated viewer consumes the listener. xx keeps keys and frames in memory and creates no session files. The terminal, clipboard, and channel used to send the invitation have their own retention behavior.

## Performance

Sharing defaults to a **1920-pixel maximum edge and 120 fps**. Capture preserves the window’s aspect ratio. The local preview renders a 1920 × 1080 animation through both encrypted endpoints. Run `xx share --fps 240` or `xx demo --fps 240` to request the highest rate. The sender accepts any ceiling from 1 to 240 fps. Actual frame rate depends on source activity, refresh rate, the connection and the receiving terminal. Full-screen video can require substantially more bandwidth than text. Use `--edge 1280` to reduce it.

The endpoints negotiate their pixel format inside the pinned TLS 1.3 connection. For large changes, current peers use Zstandard. During scrolling, the sender identifies rows the viewer can reuse and sends replacement rows. For other motion, it can transmit differences inside changed tiles. All three paths preserve the original capture pixels exactly. Older peers can use the previous zlib formats.

Capture keeps the newest unsent frame. The sender adjusts how many updates may await acknowledgements, up to 32. When large updates slow down, it gradually increases the limit again to avoid a burst of stale frames. The viewer can decrypt one update ahead while drawing.

Native Kitty can move existing pixels during scrolling and apply corrections in the same terminal update. The block renderer and SIXEL with known cell dimensions repaint the cells covering changed regions. Windows Terminal can also copy existing cells when a scroll aligns with the image grid. Idle sessions exchange a heartbeat each second. A transfer may take longer than 12 seconds while bytes keep arriving. An uninterrupted 12-second stall ends the session.

### Chat input

On an Apple Silicon Mac with a 120-column, 40-row pseudo-terminal and 20 pairs of messages in the transcript, v0.2.2 wrote a median of 3,119 bytes per keypress. With v0.3.0 the terminal received 64 bytes. Typing updates the composer line while the transcript stays in place. These figures measure terminal output over 32 keystrokes.

### Windows Terminal graphics

For the updated viewer, a 1920 × 1080 code listing was reduced to 1280 × 720 in a 128-column, 38-row Windows Terminal layout. Against an area-averaged reference, mean squared RGB error in the decoded SIXEL image fell from 210.76 in v0.3.0 to 1.66. On Apple Silicon, median time to generate a full repaint rose from 3.16 ms to 8.52 ms. A cursor update took 18 µs, previously 13 µs. These are renderer measurements over 21 paired samples. Live Windows display latency depends on the terminal and device.

The table compares release builds generating SIXEL on Apple Silicon for a 192 × 56 Windows Terminal grid. The source was a 1920 × 1080 terminal image. The previous build used its fallback cell dimensions when Windows returned no pixel size. The new build uses Windows Terminal’s SIXEL grid. Color error was measured on the decoded 1080p raster against its reference, on a scale of 0–255 per RGB channel.

| Measurement | v0.2.2 | v0.3.0 |
| --- | ---: | ---: |
| Bytes written for one cursor update | 397,173 | 1,781 |
| Bytes written for a 20-pixel scroll | 391,038 | 15,405 |
| Mean absolute channel error | 20.98 | 0.85 |
| Median time to generate cursor output | 3.628 ms | 0.020 ms |
| Median time to generate 20-pixel scroll output | 3.713 ms | 0.213 ms |
| Median time to generate a full text repaint | 3.630 ms | 6.370 ms |

Timings are medians over 16 paired samples after warmup. The full redraw fills 1920 × 1080 with the richer palette, up from the old fallback of 1536 × 864. These measurements exclude the emulator’s paint time and the physical display.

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

In a source checkout, run `cargo test --release --locked` for authentication, frame integrity, pane selection, chat, voice, backpressure, and disconnect checks. On macOS or Linux, `python3 tests/chat_pty.py ./target/release/xx --direct` exercises a two-way conversation between separate processes and checks that both terminals return to their original modes on disconnect. The TCP integration check needs permission to bind a loopback socket. On Linux, `xvfb-run -a cargo test --release --locked --test x11_capture -- --ignored` verifies idle capture, redraw, resize and window closure.
