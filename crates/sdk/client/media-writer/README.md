# media-writer

Record live media streams to a file. The **consumer** end of the
[`media-stream`](../media-stream) vocabulary: give it a video `MediaStream`
(from [`camera`](../camera) / [`screen-recorder`](../screen-recorder)) and/or an
audio `AudioStream` (from [`microphone`](../microphone)) and it muxes them to a
playable file, lip-syncing the two by the shared-clock capture timestamps every
producer stamps onto its frames.

```rust
use media_writer::{MediaWriter, MediaInputs, RecordConfig};

let store = files::app_files("recordings")?;
let writer = MediaWriter::new();

// camera video + mic audio → recordings/clip.mp4
let recording = writer
    .record(MediaInputs::av(&camera_stream, &mic_stream),
            RecordConfig::new(store, "clip.mp4"))
    .await?;

// ... later
let path = recording.stop().await?;   // finalize; returns the written path
```

`MediaInputs::video(&v)` / `MediaInputs::audio(&a)` / `MediaInputs::av(&v, &a)`
pick which sources to record. Recording requires **no permission of its own** —
the `camera` / `microphone` / `screen-recorder` SDKs already gate capture; this
SDK only consumes the streams they hand out and writes to the app's own files.

## Backends

| Target        | Mechanism                                        | Output |
| ------------- | ------------------------------------------------ | ------ |
| iOS / macOS   | `AVAssetWriter` (H.264 + AAC) via AVFoundation   | `.mp4` |
| Android       | `MediaCodec` + `MediaMuxer` via a Kotlin shim    | `.mp4` |
| web (wasm32)  | `MediaRecorder` over the streams' `MediaStream`  | `.mp4`/`.webm` |
| Linux / desktop | GStreamer `appsrc ! videoconvert ! vp8enc ! webmmux ! filesink` (+ `opusenc` audio branch) | `.webm` |
| Windows       | Media Foundation Sink Writer: H.264 + AAC (16-bit PCM in, 44.1/48 kHz, mono/stereo); `WebM` requests are written as MP4 with the extension changed | `.mp4` |
| other         | `MediaWriterError::Unsupported`                  | —      |

The mechanism diverges per platform; the *output* converges on a playable file
addressed through a [`files`](../files) store + relative path, so the same call
works everywhere.

### Linux codec caveat (VP8/WebM default, WebM fallback for H.264)

The Linux backend uses **GStreamer**, and defaults to **VP8 video + Opus audio
in WebM** — request it with `RecordConfig::new(store, "clip.webm").container(
Container::WebM)`. That codec set ships in a *base* GStreamer install
(`vp8enc` / `webmmux` / `opusenc`), so recording works out of the box.

`Container::Mp4` (H.264) is honored **only when an H.264 encoder plugin is
installed** — `x264enc` from `gstreamer1.0-plugins-ugly`, or `openh264enc` from
`-plugins-bad`, neither of which is part of a minimal GStreamer. Where no H.264
encoder is present, requesting `Container::Mp4` **falls back to VP8/WebM**
rather than failing — the same "the container may differ" model the web backend
uses for its browser-chosen output. Because this SDK writes the caller's
relative path verbatim (it never appends an extension), a silent fallback would
put WebM bytes in a `.mp4` file; to keep the filename honest the backend rewrites
a trailing `.mp4` to `.webm`, and `Recording::stop()` returns the adjusted path
so you always learn the real file. A custom or extension-less path is left
untouched. Install `gstreamer1.0-plugins-ugly` to get true H.264/MP4. (Apple /
Android / web have a system H.264 encoder and write `.mp4` as-is.)

### How A/V sync works

`media-stream` stamps every video frame and audio chunk with a microsecond
timestamp on one process-wide monotonic clock (`media_stream::clock`). Because a
camera `MediaStream` and a microphone `AudioStream` share that clock, the writer
places each sample on the file's presentation timeline by its own timestamp and
the two tracks stay in sync — even though they were captured by independent
sources on different threads.

### Web container caveat

`MediaRecorder`'s output container is browser-chosen. **Safari has always
yielded real MP4; recent Chromium versions now also support `video/mp4`
(H.264) and pick it, where older versions fell back to WebM.** The writer
requests `video/mp4;codecs=avc3` first, then bare `video/mp4`, then
`video/webm`, writing whatever the browser produces to the path you gave. The
bytes are always a valid, playable file; only the container may differ from
`.mp4` on a Chromium that lacks MP4 support. This is a genuine platform constraint of the web encoder.

`avc3` comes first because Chromium resolves bare `video/mp4` to H.264
**avc1**, which keeps the codec parameters in the file header and cannot take a
change of them mid-recording. A GPU surface capture can hand the encoder a first
frame that disagrees with its initial configuration, and Chrome then logs
`When using "avc1" for mp4 encoding, the codec description is not supposed to
change` at the start of the take. `avc3` carries the parameters in-band, so the
same change is legal and the file is still MP4.

A browser that records MP4 without `avc3` still encodes avc1, so the
CPU-producer canvas-capture fallback sizes its `<canvas>` to the real frame
dimensions *before* `captureStream()`. A bare
`<canvas>` defaults to 300×150; capturing at that size and resizing on the first
frame would make avc1 see a mid-stream resolution change (`avc1.* … codec
description is not supposed to change`) and corrupt the file.

## Verification status

- **macOS** — host-verified: `tests/host_record.rs` feeds synthetic
  `MediaStream` + `AudioStream` producers (no hardware) and asserts a
  non-trivial, real `.mp4` lands on disk.
- **iOS** — shares the macOS `AVAssetWriter` backend; device verification
  pending.
- **Android** — compile-checked for `aarch64-linux-android`; the
  MediaCodec/MediaMuxer path resolves at runtime on a device (same posture as
  the `camera`/`biometrics` Android backends).
- **web** — compile-checked for `wasm32-unknown-unknown`; the canvas-capture
  fallback's size-before-`captureStream()` invariant is browser-verified by the
  `#[wasm_bindgen_test]`s in `src/web.rs`, and `tests/web_record.rs` records a
  native video `MediaStream` plus a bridged synthetic audio stream to a real
  WebM/MP4 (run both with
  `cargo test -p media-writer --target wasm32-unknown-unknown`; the workspace
  runner supplies web-glue's JS, which `wasm-pack test` cannot).

## Permissions / linking

- **iOS / macOS** — links `AVFoundation`, `CoreMedia`, `CoreVideo`,
  `AudioToolbox` (collected from the dep graph by the CLI). No usage-description
  of its own.
- **Android** — ships `runtime/kotlin/.../RustMediaWriter.kt` via
  `[package.metadata.idealyst.android].runtime_kotlin`.

## Testing checklist

Manual verification per backend — an unchecked **native** box means the code
compiles for that target but isn't confirmed on real hardware yet (see
*Verification status* above). Tick each item as you exercise it.

**Automated**
- [ ] `cargo test -p media-writer` — host record (`host_record.rs`): synthetic `MediaStream` + `AudioStream` producers (no hardware) mux to a non-trivial, real `.mp4` on disk
- [x] `cargo test -p media-writer --target wasm32-unknown-unknown` (headless Chrome through the workspace runner) — the canvas-capture size-before-`captureStream()` invariant (`src/web.rs`), and a native-video + bridged-audio recording written to the store as a WebM/MP4 (`tests/web_record.rs`)
- [ ] `cargo build -p media-writer --target wasm32-unknown-unknown` — web target

**Behavior**
- [ ] **Web** — record camera+mic streams → the written file opens in a player with correct duration/av-sync; container is `video/mp4` where the browser supports it, `video/webm` otherwise (always playable).
- [ ] **iOS** — ⚠️ not yet device-confirmed (shares the macOS `AVAssetWriter` backend): record a stream → resulting `.mp4` opens with correct duration + A/V lip-sync.
- [ ] **Android** — ⚠️ compile-checked only, not yet device-confirmed: `MediaCodec`/`MediaMuxer` path produces a playable `.mp4` with correct duration/av-sync.
- [ ] **macOS** — host-verified: record a stream → resulting `.mp4` opens in a player with correct duration and A/V sync.

This SDK needs **no permission of its own** — the `camera`/`microphone`/`screen-recorder` producers gate capture.
