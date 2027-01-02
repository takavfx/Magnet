# gpui-mpv

Play video in [gpui](https://github.com/zed-industries/gpui) apps with
libmpv and draw your own controls on top.

![Example player with controls over a video](https://raw.githubusercontent.com/bretanac93/gpui-mpv/master/docs/player.jpg)

The API is not yet stable and may change between releases.

| System | Support |
|---|---|
| Linux | Wayland |
| macOS | Yes |
| Windows | With [gpui-fast](https://github.com/longbridge/gpui-fast) |

HDR videos are [shown in HDR](https://docs.rs/gpui-mpv/latest/gpui_mpv/#hdr) on
displays in HDR mode, and converted to SDR on others.

## Requirements

You need the shared library from mpv 0.40 or later at runtime, or 0.42
on Windows. You can build without it.

- **Linux**: Install the package providing `libmpv.so.2` (`mpv` on Arch,
  `libmpv2` on Debian).
- **macOS**: `brew install mpv`
- **Windows**: Put `libmpv-2.dll` next to your executable.

You can also [bundle libmpv](https://docs.rs/gpui-mpv/latest/gpui_mpv/#libmpv)
with your app. To override the library path, set `GPUI_MPV_LIBMPV` to the
absolute path of the shared library.

On Linux, the graphics driver needs EGL 1.5 and OpenGL 3.3, and the Wayland
compositor needs `wl_compositor` 4 or later, `wl_subcompositor`,
`wp_viewporter` and `wp_presentation`. With `zwp_idle_inhibit_manager_v1`, the
display stays on during playback. Building there also needs `pkg-config` and the development files of Wayland, xkbcommon,
Fontconfig and FreeType. On Debian:

```sh
sudo apt install gcc pkg-config libwayland-dev libxkbcommon-dev \
  libfontconfig-dev libfreetype-dev
```

## Try it

From a checkout of this repository, pass a file path or video URL.

```sh
cargo run --release --example minimal -- film.mkv
```

## Usage

```toml
[dependencies]
gpui-mpv = "0.1"
```

Windows needs [gpui-fast](https://github.com/longbridge/gpui-fast)
instead of gpui. See [Cargo.toml](Cargo.toml) and the [examples](examples/)
for the dependencies and imports on each platform.

Open a player once and keep it in your view.

```rust
use gpui_mpv::{Player, VideoView};

let player = Player::open(window, cx)?;
player.read(cx).load("film.mkv")?;
```

In `render`, put your controls inside the video view.

```rust
VideoView::new(&self.player).child(controls)
```

- Leave the area behind the video transparent. On Linux, even the
  window background can hide it.
- Call `.occlude()` on interactive controls so they receive mouse
  events on macOS.
- On Windows, put overlays inside `VideoView` so they appear above
  the video.

See [examples/minimal.rs](examples/minimal.rs) for a complete app
and the [API documentation](https://docs.rs/gpui-mpv) for the API.

## Licence

[Apache-2.0](LICENSE).

libmpv is loaded at runtime and isn't included in this repository.
Its licence is GPL or LGPL, depending on how it was built.

This project is not affiliated with Zed Industries or mpv.
