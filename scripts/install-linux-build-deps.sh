#!/usr/bin/env bash
set -euo pipefail

# Ubuntu 24.04 runner 的 GPUI 排版、X11/Wayland 与原生链接依赖。
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
    build-essential cmake pkg-config libfontconfig-dev libfreetype-dev libssl-dev \
    libwayland-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libvulkan1 mesa-vulkan-drivers
