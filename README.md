<div align="center">

![Showcase Card](.github/assets/social-banner.png)

# Peepochat Desktop (Alpha)
The full Peepochat experience rewritten as a native desktop app.

</div>

## About this repo.

This repository is dedicated towards a full rewrite of Peepochat as a native desktop app. It aims to be available on Windows, macOS, and Linux with full support for each. Complete with the original Peepochat's customizable layouts, pings, with more features without the constrains of a webapp.

You can view more of the history behind Peepochat and how it came to be over on my [website](https://rcw.lol/project/peepochat). It is highly recommended that you use the [web version](https://chat.rcw.lol) while this project is a work-in-progress.

## How do I modify this?

This project runs off of [Rust](https://rustup.rs) and [gpui](https://gpui.rs) to be truly cross-platform and performant. To get it running in a Linux environment, make sure you have the xcb and xkbcommon dev packages (`libxcb1-dev libxkbcommon-x11-dev` on Debian/Ubuntu):

```sh
# Clone the repo
git clone https://github.com/rcwowo/peepochat-desktop

# Setup the environment variables
cp .env.example .env

# Install deps and run the app
cargo run
```

If you have the [Dioxus CLI](https://dioxuslabs.com/) installed, you can use hot reloading for development by running the command:

```sh
dx serve --hot-patch --linux -p peepochat --features hot-reload
# Replace linux with your dev platform of choice (--windows or --macos)
```

### What about builds?

For the time being, the project only supports Windows x64, macOS arm64, and Linux x64. The bundles themselves are built using [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) natively on each platform.

- **Windows x64** (NSIS installer): `cargo packager --release --formats nsis`
- **macOS arm64** (`.app` and `.dmg`): `cargo packager --release --formats app,dmg`
- **Linux x64** (AppImage): `crates/app/packaging/linux/build-appimage.sh`

Releases are currently handled via GitHub Actions, and you can switch between both stable and nightly builds from within the app. If you switch to nightly builds, you'll have to wait until a higher stable version is released before you can switch back.

## Responsible disclosure!

Assistance from LLM-models **have been used** in the process of this project - extensively during bug review and for creating tests. I have been [very vocal](https://tv.rcw.lol/watch/z3lf62wflm?t=6178) about the use of AI as a tool instead of being a replacement for human creativity. I'm aware this is a debated topic, so it's my responsibility to disclose when these tools were used to help create a project.