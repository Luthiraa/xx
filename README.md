<p><samp>xx<br>
share one terminal window or pane as live pixels in someone else’s terminal.</samp></p>

<p><samp>the sender keeps typing in the source window. either person can chat or use voice.<br>
pixels, messages, and audio travel directly between the two devices over TLS 1.3. closing either end closes the session.</samp></p>

<p><samp>in a 1080p test on Apple Silicon, Kitty parsed 120 fps of scrolling text and 65 fps of a moving test pattern with 40 ms of simulated delay each way. desktop capture and display refresh add latency. <a href="docs/GUIDE.md#performance">benchmark details</a></samp></p>

<p><samp>install on both devices with a GitHub CLI login that can read this private repository. the installer checks the release checksum and sets up screen sharing, chat, and voice.<br>
macOS or Linux</samp></p>

```sh
gh api -H 'Accept: application/vnd.github.raw+json' 'repos/Luthiraa/xx/contents/scripts/install.sh?ref=v0.2.0' | sh
```

<p><samp>Windows PowerShell</samp></p>

```powershell
& ([scriptblock]::Create((gh api -H 'Accept: application/vnd.github.raw+json' 'repos/Luthiraa/xx/contents/scripts/install.ps1?ref=v0.2.0' | Out-String)))
```

<p><samp>open a new terminal and try xx demo. <a href="docs/GUIDE.md#installation">installation details and source builds</a> · <a href="https://github.com/Luthiraa/xx/releases/tag/v0.2.0">release downloads</a></samp></p>

<p><samp>start the share in a separate terminal window on the sender<br>
xx share --pane<br>
drag across the pane and press Enter. send the private invitation to one viewer.</samp></p>

<p><samp>on the other device, paste the invitation after running<br>
xx join<br>
the viewer needs a direct route to the sender. on a home LAN, allow the incoming connection on the sender. <a href="docs/GUIDE.md#direct-networking">sharing across networks</a></samp></p>

<p><samp>press c to chat, m to toggle your microphone, s to toggle playback, or q to disconnect. voice uses ffmpeg and ffplay. <a href="docs/GUIDE.md#chat-and-voice">chat and voice controls</a></samp></p>

<p><samp><a href="docs/GUIDE.md#capture-and-display">capture permissions and terminal support</a> · <a href="docs/GUIDE.md#direct-networking">invitations and encryption</a> · <a href="docs/GUIDE.md#validation">validation</a></samp></p>
