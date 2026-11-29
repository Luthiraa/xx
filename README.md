<img src="docs/media/icon.png" width="64" height="64" alt="xduet pixel icon">

<p><samp><strong>xduet</strong><br>
private one-to-one terminal chat with voice and optional pixel screen sharing. peers connect directly over end-to-end encrypted TLS 1.3.</samp></p>

<p><samp>install on both devices with Node.js 18+.</samp></p>

```sh
npm install -g xduet
```

<p><samp>start a conversation with <strong>xduet chat</strong> and send the invitation privately. on the other device, run <strong>xduet join</strong> and paste it. <strong>xx</strong> is the short command. press F2 for the mic, F3 for playback, or Esc to end the chat.</samp></p>

[![Iceland geyser footage playing beside the live xduet receiver in a terminal](docs/media/video-share.gif)](docs/media/video-share.mp4?raw=1)

<p><samp>the source plays a clip of Strokkur geyser in Iceland. a second xduet process receives and renders it live inside xterm over TLS 1.3. both peers run in one Linux VM. <a href="docs/media/video-share.mp4?raw=1">watch the recording</a> · <a href="docs/media/screen-share.mp4?raw=1">pane selection, chat and voice demo</a></samp></p>

<p><samp>to share a window, run <strong>xx share</strong> in a separate terminal. for a pane, run <strong>xx share --pane</strong>, drag over the pane and press Enter. send the invitation privately. the viewer runs <strong>xx join</strong> and pastes it at the prompt.</samp></p>

<p><samp><a href="docs/GUIDE.md#installation">installation</a> · <a href="docs/GUIDE.md#chat-and-voice">chat and voice</a> · <a href="docs/GUIDE.md#capture-and-display">terminal support</a> · <a href="docs/GUIDE.md#direct-networking">networking and encryption</a></samp></p>
