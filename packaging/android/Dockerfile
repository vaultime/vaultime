# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Build image for the Android app: JDK 17, the Android SDK and NDK, Rust and
# Node, at the versions the Android project and the CI job use. It stays on
# an Ubuntu LTS release, whose tag takes in its fixes, and moves to the next
# one on purpose.
FROM ubuntu:24.04

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      build-essential ca-certificates curl git openjdk-17-jdk-headless python3 unzip xz-utils \
 && rm -rf /var/lib/apt/lists/*

ARG NDK_VERSION=30.0.16248370
ENV CARGO_HOME=/opt/cargo \
    RUSTUP_HOME=/opt/rustup \
    JAVA_HOME=/usr/lib/jvm/java-17-openjdk-amd64 \
    ANDROID_HOME=/opt/android \
    NDK_HOME=/opt/android/ndk/${NDK_VERSION} \
    PATH=/opt/cargo/bin:/opt/node/bin:/opt/android/cmdline-tools/latest/bin:$PATH

RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none

# The SHA-256 of the tarball moves with the version, from the release's
# SHASUMS256.txt, so a download that differs fails the build.
ARG NODE_VERSION=26.15.0
ARG NODE_SHA256=8cca2e7a67e8e7d21ba7929638b18c5ad1c77a3229c1105b687dd1522b7c3fc6
RUN curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz" -o /tmp/node.tar.xz \
 && echo "${NODE_SHA256}  /tmp/node.tar.xz" | sha256sum -c - \
 && tar -xJf /tmp/node.tar.xz -C /opt \
 && rm /tmp/node.tar.xz \
 && mv "/opt/node-v${NODE_VERSION}-linux-x64" /opt/node

# Command line tools 22.0, the last with the classic sdkmanager. The Tauri
# library of the Android project still builds against platform 36. The
# build tools are the version the Android Gradle plugin takes by default,
# which it would otherwise download in every build.
ARG CMDLINE_TOOLS=15859902
RUN curl -fsSL "https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE_TOOLS}_latest.zip" -o /tmp/tools.zip \
 && mkdir -p /opt/android/cmdline-tools \
 && unzip -q /tmp/tools.zip -d /opt/android/cmdline-tools \
 && mv /opt/android/cmdline-tools/cmdline-tools /opt/android/cmdline-tools/latest \
 && rm /tmp/tools.zip \
 && yes | sdkmanager --licenses >/dev/null \
 && sdkmanager "platform-tools" "platforms;android-36" "platforms;android-37.0" "build-tools;36.0.0" "ndk;${NDK_VERSION}" >/dev/null
