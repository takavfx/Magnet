# Video previews

Magnet uses an optional system `libmpv` at runtime. It is not bundled with
Magnet. Without it, the application still starts and video files remain visible
with a generic icon. Install a build of libmpv matching Magnet's architecture,
then restart Magnet and scan the library to generate thumbnails.

| Platform | Library |
| --- | --- |
| macOS | `libmpv.2.dylib` (Homebrew's `mpv` package, for example) |
| Windows | `libmpv-2.dll` and its dependencies, next to `Magnet.exe` |
| Linux | `libmpv.so.2`; playback requires a supported Wayland compositor |

Set `GPUI_MPV_LIBMPV` to the absolute library path to override discovery.
On Linux, playback opens a separate transparent video window to avoid the
application's dock backgrounds obscuring the video surface. On macOS and
Windows it appears in the Gallery preview.

The thumbnail backend uses libmpv's image output to extract a frame near 10%
of the video, then caches a 256px thumbnail. Supported extensions are MP4,
MOV, MKV and WebM. Decoding failures do not prevent the file being indexed.

For a local extraction smoke test, set `GPUI_MPV_LIBMPV` and
`MAGNET_MPV_TEST_VIDEO` to a library and a local video, then run:

```sh
cargo test -p magnet-core extract_real_video -- --ignored --nocapture
```

For a playback probe, use the same environment variables and run
`cargo run -p magnet-gui --example video_probe` in a graphical session.
