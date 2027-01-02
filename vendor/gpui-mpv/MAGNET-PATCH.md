# Magnet patch

Based on gpui-mpv 0.1.1 (Apache-2.0). Removed the `ytdl` option from the
player initialization: mpv 0.42 rejects it. `load-scripts=no` remains set,
so the built-in ytdl script is not loaded. Revisit this patch when upgrading
gpui-mpv.

The macOS layer overrides also use the Objective-C encodings of the CGL
handles and CVTimeStamp, as required by objc2's debug signature checks.
