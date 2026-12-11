FROM mcr.microsoft.com/devcontainers/rust:1-bookworm

# Install Vulkan, Mesa (software/hardware fallback), Wayland/X11, and audio dev headers
RUN apt-get update && export DEBIAN_FRONTEND=noninteractive \
    && apt-get -y install --no-install-recommends \
    libvulkan1 mesa-vulkan-drivers vulkan-tools \
    libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-0 \
    libasound2-dev libudev-dev pkg-config cmake \
    && apt-get clean -y && rm -rf /var/lib/apt/lists/*

# Install GitHub CLI from the official apt repository
RUN mkdir -p -m 755 /etc/apt/keyrings \
    && curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg \
        -o /etc/apt/keyrings/githubcli-archive-keyring.gpg \
    && chmod go+r /etc/apt/keyrings/githubcli-archive-keyring.gpg \
    && echo "deb [arch=$(dpkg --print-architecture) signed-by=/etc/apt/keyrings/githubcli-archive-keyring.gpg] https://cli.github.com/packages stable main" \
        > /etc/apt/sources.list.d/github-cli.list \
    && apt-get update && export DEBIAN_FRONTEND=noninteractive \
    && apt-get -y install --no-install-recommends gh \
    && apt-get clean -y && rm -rf /var/lib/apt/lists/*
