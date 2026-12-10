FROM mcr.microsoft.com/devcontainers/rust:1-bookworm

# Install Vulkan, Mesa (software/hardware fallback), Wayland/X11, and audio dev headers
RUN apt-get update && export DEBIAN_FRONTEND=noninteractive \
    && apt-get -y install --no-install-recommends \
    libvulkan1 mesa-vulkan-drivers vulkan-tools \
    libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
    libwayland-dev libxkbcommon-dev \
    libasound2-dev libudev-dev pkg-config cmake \
    && apt-get clean -y && rm -rf /var/lib/apt/lists/*