#!/usr/bin/env bash
# Installs the system packages the app links against on Ubuntu runners.
set -euo pipefail

sudo apt-get update
sudo apt-get install --yes --no-install-recommends \
    pkg-config \
    libasound2-dev \
    libxcb1-dev \
    libxkbcommon-dev \
    libxkbcommon-x11-dev \
    libfontconfig-dev \
    libwayland-dev
