---
description: Send a visitor's microphone from the browser to Python over a WebSocket and show the text while they speak.
---

# Web page

The browser records, a WebSocket carries the samples, and the text comes back while the visitor speaks. There are three files. The server uses [Starlette](https://www.starlette.io), and the same code works in FastAPI.

```bash
pip install starlette "uvicorn[standard]"
```

## The server

`server.py`:

```python
from contextlib import asynccontextmanager

import aioasr as asr
from starlette.applications import Starlette
from starlette.routing import Mount, WebSocketRoute
from starlette.staticfiles import StaticFiles
from starlette.websockets import WebSocket, WebSocketDisconnect


@asynccontextmanager
async def lifespan(app: Starlette):
    async with asr.open(language="en", workers=2, threads=1) as app.state.speech:
        yield


async def listen(socket: WebSocket):
    await socket.accept()
    rate = int(socket.query_params["rate"])
    layout = asr.PCMFormat(rate, encoding="f32le")
    try:
        speech = socket.app.state.speech
        async with speech.stream(socket.iter_bytes(), format=layout) as events:
            async for event in events:
                await socket.send_json({"kind": event.kind, "text": event.text})
    except WebSocketDisconnect:
        pass


app = Starlette(
    lifespan=lifespan,
    routes=[
        WebSocketRoute("/listen", listen),
        Mount("/", StaticFiles(directory="web", html=True)),
    ],
)
```

The model is loaded once, when the server starts. Every visitor gets a stream of their own.

## The page

`web/index.html`:

```html
<!doctype html>
<title>Live text</title>
<button id="start">Start</button>
<p><span id="done"></span> <i id="now"></i></p>

<script type="module">
  const done = document.getElementById("done");
  const now = document.getElementById("now");

  document.getElementById("start").onclick = async ({ target }) => {
    target.disabled = true;
    const microphone = await navigator.mediaDevices.getUserMedia({ audio: true });
    const audio = new AudioContext();
    await audio.audioWorklet.addModule("recorder.js");

    const secure = location.protocol === "https:" ? "wss" : "ws";
    const address = `${secure}://${location.host}/listen`;
    const socket = new WebSocket(`${address}?rate=${audio.sampleRate}`);
    socket.onmessage = ({ data }) => {
      const event = JSON.parse(data);
      if (event.kind === "partial") now.textContent = event.text;
      if (event.kind === "final") {
        done.textContent += event.text + " ";
        now.textContent = "";
      }
    };

    const recorder = new AudioWorkletNode(audio, "recorder");
    recorder.port.onmessage = ({ data }) => {
      if (socket.readyState === WebSocket.OPEN) socket.send(data);
    };
    audio.createMediaStreamSource(microphone).connect(recorder);
  };
</script>
```

`web/recorder.js` collects about 100 ms before it sends them:

```js
class Recorder extends AudioWorkletProcessor {
  samples = new Float32Array(Math.round(sampleRate / 10));
  length = 0;

  process([[channel]]) {
    for (const sample of channel ?? []) {
      this.samples[this.length++] = sample;
      if (this.length === this.samples.length) {
        this.port.postMessage(this.samples.slice().buffer);
        this.length = 0;
      }
    }
    return true;
  }
}

registerProcessor("recorder", Recorder);
```

Start it and open <http://localhost:8000>:

```bash
uvicorn server:app
```

Browsers give the microphone only to `localhost` and to pages with HTTPS.

## Before you publish it

- **Limit the visitors.** Count the open streams and close new sockets with a clear message when the server is full. [Live audio](live.md#several-speakers) says how many fit.
- **Limit the time.** Stop a stream after a few minutes, or anyone can keep a worker busy.
- **Check who connects.** A WebSocket is not protected by CORS. Compare the `Origin` header with your own address.
