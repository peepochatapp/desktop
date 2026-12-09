<div align="center">

# Peepochat Desktop (Alpha)
The full Peepochat experience rewritten as a native desktop app.

</div>

## About this repo.

This branch is currently dedicated towards a full rewrite of Peepochat as a native desktop app. It aims to be available on Windows, macOS, and Linux with full support for each. Complete with the original Peepochat's customizable layouts, pings, message history, and support for all of the third-party emote services like BetterTTV, FrankerFaceZ, and 7TV.

You can view more of the history behind Peepochat and how it came to be over on my [website](https://rcw.lol/project/peepochat). It is highly recommended that you use the [web version](https://chat.rcw.lol) while this project is a work-in-progress.

## How do I modify this?

This project runs off of Rust and [gpui](https://gpui.rs) to be truly cross-platform and performant. To get this branch up and running, make sure you've created a **public client type** app via the [Twitch developer console](https://dev.twitch.tv/console) in order to get a client ID. Make sure you add the necessary OAuth redirect URLs for your deployment.

## Responsible disclosure!

Some assistance from LLM-models **have been used** in the process of this project - most notably during bug review and creating tests. I have been [very vocal](https://tv.rcw.lol/watch/8650bd18-85da-4374-b54f-a470ac1752fe/?t=6178/) about the use of AI as a tool instead of being a replacement for human creativity. I'm aware this is a debated topic, so it's my responsibility to disclose when these tools were used to help create a project.
