<p><samp><strong>xx</strong><br>
private one-to-one terminal chat with voice and optional pixel screen sharing. peers connect directly over end-to-end encrypted TLS 1.3.</samp></p>

<p><samp>start a conversation with <strong>xx chat</strong> and send the invitation privately. on the other device, run <strong>xx join</strong>. both people can type immediately. press F2 for the mic, F3 for playback, or Esc to end the chat.</samp></p>

[![A graphical calculator and a Vim editing session shared live with an xterm viewer](docs/media/screen-share.gif)](docs/media/screen-share.mp4?raw=1)

<p><samp>xx shares xcalc and a live Vim edit with an xterm viewer. the recording shows pane selection, zoom, two-way chat and a spoken mic check. <a href="https://github.com/Luthiraa/xx/blob/main/docs/media/screen-share.mp4?raw=1">watch with sound</a> · <a href="docs/GUIDE.md#build-from-source">build this viewer</a></samp></p>

<p><samp>install the tagged v0.3.0 release on both devices with a GitHub CLI login that can read this private repository. if an archive is unavailable, <a href="docs/GUIDE.md#build-from-source">build from source</a>.<br>
macOS or Linux</samp></p>

```sh
gh api -H 'Accept: application/vnd.github.raw+json' 'repos/Luthiraa/xx/contents/scripts/install.sh?ref=v0.3.0' | sh
```

<p><samp>Windows PowerShell</samp></p>

```powershell
& ([scriptblock]::Create((gh api -H 'Accept: application/vnd.github.raw+json' 'repos/Luthiraa/xx/contents/scripts/install.ps1?ref=v0.3.0' | Out-String)))
```

<p><samp>to share a window, run <strong>xx share</strong> in a separate terminal. for a pane, run <strong>xx share --pane</strong>, drag over the pane and press Enter. send the invitation privately. the viewer runs <strong>xx join</strong> and pastes it at the prompt.</samp></p>

<p><samp><a href="docs/GUIDE.md#installation">installation</a> · <a href="docs/GUIDE.md#chat-and-voice">chat and voice</a> · <a href="docs/GUIDE.md#capture-and-display">terminal support</a> · <a href="docs/GUIDE.md#direct-networking">networking and encryption</a></samp></p>
