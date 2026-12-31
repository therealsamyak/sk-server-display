# Kani proofs

These [Kani](https://github.com/model-checking/kani) proofs check some of the app's rules for every input, or for every order of events, within the bounds in the table. Each module includes the app's own source file by path, so the proofs check the code that ships.

| Proof | What it checks |
|---|---|
| `camera_sleep` | For any order of up to 8 events, from camera frames, a camera that opens or stops, system hold changes, display command results, wake retries, the start of active hours, input that lights the display, and an orderly quit: no two display commands run at once, a sleep starts only after a full timeout with no person and with an active system hold, no sleep starts while the app quits, a dark display always has a wake owed, a display never stays dark while a person counts as present, the dashboard pauses only while the display is dark and no person is present, and the app never quits with the display dark unless a wake failed after quitting began |
| `wallpaper_cover` | For any image and target size, the cover crop stays inside the image and never exceeds the target, with each target side raised to at least 64 pixels. For images up to 16,384 pixels a side, the thumbnail sums stay within `u32` |
| `slide_order` | With up to 6 slides, next and previous pick the nearest available slide in that direction, wrapping around |
| `feed_freshness` | For poll intervals up to 24 hours and ages up to 16 days, a feed turns stale after 3 poll intervals and offline after 15, but never before 30 seconds, and the reported wait ends exactly when the state changes |
| `glances_uptime` | Any uptime numbers from a Glances server give a total or no value, never an overflow |

## Run the proofs

```sh
cargo install --locked kani-verifier --version 0.68.0
cargo kani setup
cd proofs
cargo kani -j --output-format terse
```

Run the proofs before each release. A run takes a few minutes; the camera sleep proof takes the longest.

## Limits

Kani cannot build the app crate, because GPUI's `backtrace` dependency does not compile under Kani's standard library. Only files without GPUI types can be included here. The camera sleep proof drives the shipped `DisplaySleep` as `StatusPresence::display_event` does, so a change to that function in `presence.rs` needs the same change in `src/camera_sleep.rs`.
