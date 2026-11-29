<p><samp>xx<br>
chat privately with one person from your terminal. turn on voice when you want to talk.</samp></p>

<p><samp>start a conversation with <strong>xx chat</strong> and send the invitation privately. on the other device, run <strong>xx join</strong>. both people can type immediately. press F2 for the mic, F3 for playback, or Esc to end the chat.</samp></p>

<p><samp>messages and voice travel directly between the two devices over invitation-authenticated TLS 1.3. chat history stays in memory for the session. <a href="docs/GUIDE.md#direct-networking">connections and encryption</a></samp></p>

<p><samp>install on both devices with a GitHub CLI login that can read this private repository. the installer verifies the release checksum. if the archive is unavailable, you can <a href="docs/GUIDE.md#build-from-source">build the same tag directly</a>.<br>
macOS or Linux</samp></p>

```sh
gh api -H 'Accept: application/vnd.github.raw+json' 'repos/Luthiraa/xx/contents/scripts/install.sh?ref=v0.3.0' | sh
```

<p><samp>Windows PowerShell</samp></p>

```powershell
& ([scriptblock]::Create((gh api -H 'Accept: application/vnd.github.raw+json' 'repos/Luthiraa/xx/contents/scripts/install.ps1?ref=v0.3.0' | Out-String)))
```

<p><samp>open a new terminal and run xx. <a href="docs/GUIDE.md#installation">installation details and source builds</a> · <a href="https://github.com/Luthiraa/xx/releases/tag/v0.3.0">release downloads</a></samp></p>

<p><samp>for screen sharing, open a separate terminal window on the sender<br>
xx share --pane<br>
drag across the pane and press Enter. send the private invitation to one viewer.</samp></p>

<p><samp>to join either kind of session, paste the invitation after running<br>
xx join<br>
in Windows PowerShell, you can also copy the full invitation and type this command by hand</samp></p>

```powershell
Get-Clipboard -Raw | xx join
```

<p><samp>the viewer needs a direct route to the sender. on a home LAN, allow the incoming connection on the sender. <a href="docs/GUIDE.md#direct-networking">sharing across networks</a></samp></p>

<p><samp>during a screen share, press c to open chat, m for the mic, s for playback, or q to disconnect. <a href="docs/GUIDE.md#chat-and-voice">chat and voice controls</a></samp></p>

<p><samp><a href="docs/GUIDE.md#capture-and-display">capture permissions and terminal support</a> · <a href="docs/GUIDE.md#direct-networking">invitations and encryption</a> · <a href="docs/GUIDE.md#validation">validation</a></samp></p>
