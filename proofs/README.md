# Kani proofs

These [Kani](https://github.com/model-checking/kani) proofs check some of the app's rules for every input, or for every order of events up to a set length. Each module includes the app's own source file by path, so the proofs check the code that ships.

| Proof | What it checks |
|---|---|
| `camera_sleep` | For any order of absence-timer commands, system hold changes, display command results, wake retries, and quitting (8 events): no two display commands run at once, no sleep starts while the app quits, a dark display always has a wake owed, and the app never quits with the display dark unless the last wake failed |
| `camera_sleep::tracker_proofs` | The absence timer sleeps only after a full timeout with no person, wakes only when a person returns, and sleep and wake alternate |
| `wallpaper_cover` | For any image and display size, the cover crop stays inside the image, never exceeds the display, and keeps the thumbnail sums within `u32` |
| `slide_order` | Next and previous pick the nearest available slide in that direction, wrapping around |
| `feed_freshness` | A feed's state only moves forward as its data ages, and the reported wait ends exactly when the state changes |
| `glances_uptime` | Any uptime numbers from a Glances server give a total or no value, never an overflow |

## Run the proofs

```sh
cargo install --locked kani-verifier --version 0.68.0
cargo kani setup
cd proofs
cargo kani -j --output-format terse
```

The release workflow runs the same proofs. A run takes a few minutes; the camera sleep proof takes the longest.

## Limits

Kani cannot build the app crate, because GPUI's `backtrace` dependency does not compile under Kani's standard library. Only files without GPUI types can be included here. The camera sleep proof calls the shipped `DisplaySleep` and `PresenceTracker` in the order `StatusPresence` does, so a change to that order in `display_hold.rs`, `display_power.rs`, or `session.rs` needs the same change in `src/camera_sleep.rs`.
