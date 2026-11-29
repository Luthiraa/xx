# Using xduet

Start a direct, end-to-end encrypted conversation between two terminals. Both people can type and enable voice. Screen sharing is a separate session for sending a window or pane as live pixels.

## Installation

Install Node.js 18 or later with npm on each device. Run this command in PowerShell or a macOS or Linux terminal.

```sh
npm install -g xduet
xduet --version
```

The npm package provides both `xduet` and `xx`. Both launch the same native Rust binary. Check `xx --version` on both devices. UHD sharing requires v0.4.0 or later on each. If you installed the previous npm package, run `npm uninstall --global @luthiraa/xx` before installing xduet so npm can replace the old `xx` command. To remove xduet, run `npm uninstall --global xduet`.

Supported builds are macOS 14+ on Apple Silicon and Intel, GNU/Linux on ARM64 and x86-64, and Windows x64. The Linux binaries require glibc 2.34 or later and the ALSA runtime (`libasound.so.2`). Wayland window sharing also needs a desktop portal, PipeWire and GStreamer. [Capture requirements](#capture-and-display)

### Install without Node.js

The native installers download the archive for your system over HTTPS, verify its SHA-256 digest and install xx for the current user. The Linux installer can install missing audio and Wayland capture dependencies through the system package manager.

**macOS or Linux**

```sh
curl -fsSL https://raw.githubusercontent.com/Luthiraa/xx/v0.4.0/scripts/install.sh | sh
```

**Windows PowerShell**

```powershell
& ([scriptblock]::Create((Invoke-RestMethod 'https://raw.githubusercontent.com/Luthiraa/xx/v0.4.0/scripts/install.ps1')))
```

Open a new terminal and run `xx --version`. For manual installation, choose your platform’s `.tgz`, verify it against `SHA256SUMS`, and unpack it with `tar -xzf`. Run `./package/xx` on macOS or Linux, or `.\package\xx.exe` in PowerShell. [Public v0.4.0 archives and checksums](https://github.com/Luthiraa/xx/tree/dist-v0.4.0)

### Build from source

Use Rust 1.88 or later and CMake. Install NASM for SIMD-accelerated x86-64 source builds. The distributed binaries include the image codec. Windows needs the MSVC Rust toolchain, Visual Studio Build Tools with Desktop development with C++, and the Windows SDK. macOS needs Xcode Command Line Tools. Linux needs ALSA development headers and pkg-config.

```sh
cargo install --git https://github.com/Luthiraa/xx.git --tag v0.4.0 --locked xx
```

To run from a checkout, use `cargo run --locked -- chat` from the repository root. To install that build, use `cargo install --locked --path .`. The npm launcher lives in `npm/`. To pack it locally, run `npm pack` inside that directory.

## Run

Run `xx` to open the menu. **Start a chat** is the first option.

### Start a conversation

1. On one device, run `xx chat`. Send the complete `xx://` invitation privately to the other person and keep the terminal open.
2. On the other device, run `xx join`, paste the invitation at the hidden prompt, and press **Enter**. Both terminals open the conversation ready to type.
3. Press **Enter** to send, **F2** to toggle your microphone, **F3** to toggle playback, and **Esc** to end the conversation. Both peers need v0.3.0 or later for a chat invitation.

In PowerShell you can type `Get-Clipboard -Raw | xx join`, copy the invitation from the private message, then press **Enter**. This reads the invitation from the clipboard and keeps it out of the shell command line.

### Share a screen

Open a separate control terminal so the source window stays usable. You can also keep a chat running in its own terminal while sharing.

1. Run `xx share` on the sender and select the application or terminal window. For a pane, run `xx share --pane`. Drag across the pane or click two opposite corners in the preview. Press **Enter** or click **Share** to confirm the outlined area. Press **R** or click **Reset** to start over.
2. Send the complete invitation beginning with `xx://` privately to the viewer. It grants access to one session. Leave the sender on **Waiting for one viewer**.
3. Run `xx join` on the viewer, paste the invitation at the hidden prompt, and press Enter. The viewer starts with the entire share in view. Press **z** to read a smaller area at higher detail, use the **arrow keys** to move around, and press **z** again to see the whole share. Either side can press **q** or **Ctrl+C** to end the session.

The Audacity demo uses scripted mouse and keyboard input and two released v0.4.0 clients in one Linux VM. The sender shares the Audacity window. The peer switches between chat and the live SIXEL view in xterm over a direct TLS 1.3 connection. The soundtrack uses the original take and Audacity’s exported stereo WAV. [Watch the edit](media/audacity-session.mp4?raw=1) · [Download the edited track](media/night-drive.wav?raw=1)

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

Windows Terminal uses up to 256 colors per image tile. When a shared window is too large to fit, the viewer averages each output pixel’s source area to keep thin strokes visible. Kitty can render changed image regions directly. iTerm2 and WezTerm receive inline JPEG for video and PNG for lossless updates. The block renderer uses four filtered samples per character and chooses a foreground, background and quadrant glyph to preserve edges. To select a renderer manually, use `xx join --renderer kitty|iterm|sixel|blocks`.

## Direct networking

The host includes a local address and an available TCP port in the invitation by default. On the same LAN, the viewer needs a route to that address and permission through the sender’s firewall. Across networks, use reachable IPv6 or a TCP port forwarded to the sender. Two peers behind restrictive NATs without an inbound route cannot connect. xx runs without a relay, signaling service or account.

```sh
xx chat --listen 0.0.0.0:49200 --advertise example.net:49200
xx share --listen '[::]:49200' --advertise '[2001:db8::42]:49200'
```

Replace the example address with your reachable address. The invitation pins the sender’s freshly generated certificate and carries a separate 256-bit viewer credential. The viewer verifies the certificate and its TLS handshake signature before sending that credential. The first authenticated viewer consumes the listener. xx keeps keys and frames in memory and creates no session files. The terminal, clipboard, and channel used to send the invitation have their own retention behavior.

## Performance

Sharing defaults to a **3840-pixel maximum edge and a 120 fps capture ceiling**. A 3840 × 2160 window can stream at native UHD. Smaller sources keep their native dimensions. Peers on earlier versions negotiate a maximum edge of 2560 pixels. The local preview renders a 1920 × 1080 animation through both encrypted endpoints. Run `xx share --fps 240` or `xx demo --fps 240` to request the highest rate. The sender accepts any ceiling from 1 to 240 fps. Actual frame rate depends on source activity, refresh rate, the connection and the receiving terminal. Full-screen video can require substantially more bandwidth than text. Use `--edge 1280` to reduce it.

The peers negotiate pixel formats inside the pinned TLS 1.3 connection. In the default mode, text edits and scrolling use lossless updates. Broad photographic changes switch to quality-92 JPEG with full-resolution color (4:4:4). The sender and viewer process independent strips in parallel. After motion stops for 250 ms and pending frames are acknowledged, a lossless refresh restores the exact capture. Use `xx share --video` for continuous video or `xx share --lossless` for pixel-exact output throughout. Both modes support `--pane`.

Capture keeps the newest unsent frame. The sender adjusts how many updates may await acknowledgements, up to 32. When large updates slow down, it gradually increases the limit again to avoid a burst of stale frames. The viewer can decrypt one update ahead while drawing.

Native Kitty can move existing pixels during scrolling and apply corrections in the same terminal update. The block renderer and SIXEL with known cell dimensions repaint the cells covering changed regions. Windows Terminal can also copy existing cells when a scroll aligns with the image grid. Idle sessions exchange a heartbeat each second. A transfer may take longer than 12 seconds while bytes keep arriving. An uninterrupted 12-second stall ends the session.

### UHD video

In the v0.4.0 UHD playback test, the terminal receiver displayed **353 image updates in 7.08 seconds** (49.9 fps). FFmpeg fed decoded 3840 × 2160, 60 fps film frames into the capture pipe. The sender and viewer ran over local TLS 1.3 on one Apple Silicon Mac. A headless xterm.js emulator with its image add-on and a native canvas decoded the viewer’s pseudo-terminal output. [UHD benchmark recording](https://github.com/Luthiraa/xx/raw/refs/tags/v0.4.0/docs/media/uhd-share.mp4) · [Full-resolution received frame](https://github.com/Luthiraa/xx/raw/refs/tags/v0.4.0/docs/media/received-4k.jpg)

The separate release benchmark below starts with decoded frames in memory and measures frame publication through TLS, receiver decode and terminal command generation. It excludes desktop capture, physical network transit, terminal painting and display refresh. The iTerm results are medians of three runs at a 1:1 viewport. The Windows Terminal rows use its SIXEL grid on the same Mac.

| Terminal output | Source | v0.3.1 | v0.4.0 |
| --- | --- | ---: | ---: |
| iTerm inline images | 1920 × 1080 | 81 fps | 319 fps |
| iTerm inline images | 3840 × 2160 | Unsupported | 104 fps |
| Windows Terminal SIXEL | 1920 × 1080 | 29 fps | 106 fps |
| Windows Terminal SIXEL | 3840 × 2160 | Unsupported | 38 fps |

The UHD iTerm run took about 9.6 ms per frame at the median and 10.5 ms at the 95th percentile. Motion frames averaged 1.71 MB and 45.1 dB sampled RGB PSNR against the source. That clip at 60 fps needs about **820 Mbit/s** before protocol overhead. For a slower link, reduce the capture size with `xx share --video --edge 1920`. The viewer header shows the actual frame rate and transfer rate.

To repeat the benchmark, set `XX_MOTION_RGB` to a file containing at least twelve consecutive 3840 × 2160 packed RGB24 film frames and run `cargo test --release --locked movie_throughput -- --ignored --nocapture`. Use `XX_MOTION_WIDTH=1920` with 1080p input. Each run measures 48 sequentially delivered updates after warmup.

Film excerpt from *Big Buck Bunny*, © copyright 2008, Blender Foundation / [www.bigbuckbunny.org](https://www.bigbuckbunny.org/). The recording uses the Sunflower 2160p60 rendering, trimmed and displayed side by side. [Original UHD download](https://download.blender.org/demo/movies/BBB/) · [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/)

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

In a source checkout, run `cargo test --release --locked` for authentication, frame integrity, pane selection, chat, voice, backpressure, and disconnect checks. On macOS or Linux, `python3 tests/chat_pty.py build/target/release/xx --direct` exercises a two-way conversation between separate processes and checks that both terminals return to their original modes on disconnect. The TCP integration check needs permission to bind a loopback socket. On Linux, `xvfb-run -a cargo test --release --locked --test x11_capture -- --ignored` verifies idle capture, redraw, resize and window closure.
