# Repository instructions

Use `cargo gc` for local Cargo commands that build or run the project, including `cargo gc build`, `cargo gc check`, `cargo gc test`, `cargo gc clippy`, and `cargo gc run`. Verify the wrapper with `cargo gc --version` before building. Set up `cargo-gc` following the installed cargo-gc skill if it is missing.

After a PR merges, use `cargo metadata --locked --offline --no-deps --format-version 1` in its worktree to locate the build output. Once the worktree is idle, ask for approval to remove its ignored, untracked `target/`. Check that the canonical path belongs to that worktree and contains no mounts. Keep shared or custom build directories outside this cleanup.
