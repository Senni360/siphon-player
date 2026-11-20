---
title: Profiling a Frame
description: How to see where each frame's CPU time goes before moving work between threads or onto the GPU.
---

Measure before moving work. A build with the `profile` feature records every
frame with [puffin](https://github.com/EmbarkStudios/puffin): egui's and
eframe's own steps, plus the app's logic pass (`app logic`) and drawing pass
(`app ui`).

```sh
cargo install puffin_viewer --locked   # once
cargo run --features profile           # the app serves profiles on 127.0.0.1:8585
puffin_viewer --url 127.0.0.1:8585
```

The viewer shows each frame as a flame graph. Look at the slow frames: the
widest bars are where the time went. To see inside a slow part of the app, add
a scope at the top of that function:

```rust
#[cfg(feature = "profile")]
profiling::scope!("lyrics layout");
```

The server listens only on the loopback address, and the feature is never in
a release build.

## Where the work runs now

- **UI thread:** egui layout and drawing only. Anything that waits on the
  network or the disk goes elsewhere (see `AGENTS.md`).
- **Backend runtime** (`src/backend.rs`, two Tokio workers): Spotify, SoundCloud,
  YouTube and the group service.
- **Image runtimes** (`src/images.rs`, one worker each): artwork downloads and
  decoding. Cover blurs run in `spawn_blocking`.
- **Player engine and audio sink** (`src/player.rs`, `src/sink.rs`): their own
  threads, so a slow frame never interrupts the music.
- **GPU** (glow): the window, the frosted glass in `src/ui/kit/glass.rs`, and
  MilkDrop in `src/vis.rs`.

The app repaints only when something changes or an animation is running, so an
idle window does very little work.
