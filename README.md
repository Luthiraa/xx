<img src="docs/media/icon.png" width="64" height="64" alt="xduet pixel icon">

<p><samp><strong>xduet</strong><br>
private one-to-one terminal chat with voice and optional pixel screen sharing. peers connect directly over end-to-end encrypted TLS 1.3.</samp></p>

<p><samp>install on both devices with Node.js 18+.</samp></p>

```sh
npm install -g xduet
```

<p><samp>start a conversation with <strong>xduet chat</strong> and send the invitation privately. on the other device, run <strong>xduet join</strong> and paste it. <strong>xx</strong> is the short command. press F2 for the mic, F3 for playback, or Esc to end the chat.</samp></p>

[![Big Buck Bunny playing beside the live xduet terminal receiver](docs/media/uhd-share.jpg)](docs/media/uhd-share.mp4?raw=1)

<p><samp>3840 × 2160 video over TLS 1.3. the terminal receiver displayed 50 updates per second on one Mac. <a href="docs/media/uhd-share.mp4?raw=1">watch the recording</a> · <a href="docs/media/received-4k.jpg?raw=1">open a received 4K frame</a> · <a href="docs/GUIDE.md#uhd-video">measurements and film credit</a></samp></p>

<p><samp>run <strong>xx share</strong> in a separate terminal to share a window. use <strong>xx share --pane</strong> for a selection or <strong>xx share --video</strong> for a movie. the viewer runs <strong>xx join</strong> and pastes the invitation. UHD requires v0.4.0 on both devices. <a href="docs/GUIDE.md#install-without-nodejs">get the v0.4.0 binaries</a> · <a href="docs/media/screen-share.mp4?raw=1">pane, chat and voice demo</a></samp></p>

<p><samp><a href="docs/GUIDE.md#installation">installation</a> · <a href="docs/GUIDE.md#chat-and-voice">chat and voice</a> · <a href="docs/GUIDE.md#capture-and-display">terminal support</a> · <a href="docs/GUIDE.md#direct-networking">networking and encryption</a></samp></p>
