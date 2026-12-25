# Local patches

This is `nokhwa-bindings-linux` 0.1.4 from crates.io (nokhwa commit
`2ea0883136a9d28361a4a72c0afbeb08b6d130c9`), licensed under Apache-2.0 (see
`LICENSE`, copied from that commit). The root `Cargo.toml` uses it through `[patch.crates-io]`.

Changes from upstream

- Replaced direct libc clock reads with safe rustix calls and checked timestamp conversions. The crate forbids unsafe Rust.
- Removed the unused V4L2 `Stream` import.
- `open_stream` sets a two-second timeout on each frame wait. Upstream waits
  without a deadline, so a camera that stops sending frames but stays
  connected blocks the capture thread and keeps the camera open.
- `frame` and `frame_raw` return only the first `bytesused` bytes of a frame,
  and reject a frame that the driver flags as corrupt or leaves empty.

- Convert discrete and stepwise V4L2 frame intervals to whole frame rates in both format queries.
- List stepwise V4L2 frame sizes the same way in both format queries. Widths
  and heights vary independently. A grid of more than 256 sizes lists only its
  corners, the sizes nearest to common ones, and the requested size. A range
  with a zero step or reversed bounds lists nothing.
- `new` compares the requested format with the raw device settings, so a
  current pixel format or fractional frame rate that nokhwa cannot represent
  does not stop a supported request. It still verifies the format that the
  device ends up with.
- `camera_controls` leaves out a control that it cannot read or represent,
  without collecting an error that cannot occur. `set_camera_format` reuses the
  pixel format conversion.

Remove this copy once upstream bounds frame waits, validates and trims buffers,
handles interval fractions, lists stepwise frame sizes per axis, opens a camera
whose current format or rate it cannot represent, and converts timestamps
safely.
