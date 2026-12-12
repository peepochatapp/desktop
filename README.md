<div align="center">

# Peepochat Desktop (Alpha)
The full Peepochat experience rewritten as a native desktop app.

</div>

## About this repo.

This repository is dedicated towards a full rewrite of Peepochat as a native desktop app. It aims to be available on Windows, macOS, and Linux with full support for each. Complete with the original Peepochat's customizable layouts, pings, message history, and support for all of the third-party emote services like BetterTTV, FrankerFaceZ, and 7TV.

You can view more of the history behind Peepochat and how it came to be over on my [website](https://rcw.lol/project/peepochat). It is highly recommended that you use the [web version](https://chat.rcw.lol) while this project is a work-in-progress.

## How do I modify this?

This project runs off of Rust and [gpui](https://gpui.rs) to be truly cross-platform and performant. To get it running:

1. Install Rust with [rustup](https://rustup.rs).
2. Create a **public client type** app in the [Twitch developer console](https://dev.twitch.tv/console) (any redirect URL works, e.g. `http://localhost`).
3. Copy `.env.example` to `.env` and paste in your client ID.
4. Run `cargo run`.

On Linux you'll also need the xcb and xkbcommon dev packages (`libxcb1-dev libxkbcommon-x11-dev` on Debian/Ubuntu).

## How do I package this?

Supported targets are Windows x64, macOS arm64 and Linux x64. Bundles are built with [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) (`cargo install cargo-packager --locked`), natively on each platform:

- **Windows x64** (NSIS installer): `cargo packager --release --formats nsis`
- **macOS arm64** (`.app` and `.dmg`): `cargo packager --release --formats app,dmg`
- **Linux x64** (AppImage): `crates/app/packaging/linux/build-appimage.sh`

## How are releases made?

Releases are built by the [Release workflow](.github/workflows/release.yml) for all three targets:

- **Nightly** builds run every day at 09:17 UTC when something new has landed on `main` since the last nightly, and are published as pre-releases tagged `v<version>-nightly.<date>.<run>`. They can also be started by hand from the Actions tab.
- **Stable** releases are started by hand from the Actions tab with the `stable` channel. They rebuild the commit of the latest nightly, so a stable release only ever ships a build that has already gone out as a nightly. The version defaults to the one that nightly previewed and can be overridden. Afterwards the workspace version on `main` is updated to match.

Nightlies preview the version in `Cargo.toml`, or the next patch once that version has been released. Bump the version in `Cargo.toml` to preview a minor or major release instead. Builds need the `PEEPOCHAT_TWITCH_CLIENT_ID` repository secret.

## Responsible disclosure!

Some assistance from LLM-models **have been used** in the process of this project - most notably during bug review and creating tests. I have been [very vocal](https://tv.rcw.lol/watch/8650bd18-85da-4374-b54f-a470ac1752fe/?t=6178/) about the use of AI as a tool instead of being a replacement for human creativity. I'm aware this is a debated topic, so it's my responsibility to disclose when these tools were used to help create a project.
