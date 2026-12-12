# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# The Chrome-engine browser of a web-mode environment (web/README.md):
# fingerprint-chromium (https://github.com/adryfish/fingerprint-chromium,
# BSD-3-Clause), an ungoogled-chromium build that takes its fingerprint from
# command-line flags, on the same KasmVNC desktop as the Camoufox image. It
# has no network of its own; agent/src/web.rs starts it inside the relay
# container's namespace.
#
# fingerprint-chromium publishes Linux builds for x86_64 only, so this image
# is amd64 only. Docker Desktop on Apple silicon runs it under emulation
# (Rosetta), which the agent asks for (web.rs, image_platform).
#
#   docker build --platform linux/amd64 -f web/chromium/Dockerfile -t fury-web-chromium .

FROM ghcr.io/linuxserver/baseimage-kasmvnc:debianbookworm

# Pinned with its checksum: the release asset is a binary from a third party.
ARG FPC_VERSION=150.0.7871.186
ARG FPC_SHA256=48eff860053efd9ad498d51370f0a1f59f983df39c02a72ad2a8682cdead4055
# Only for its font bundle and the code that draws a machine's fonts from it
# (launch.py, draw_fonts); the Camoufox browser itself is removed again.
ARG CAMOUFOX_PY=0.5.9

ENV XDG_CACHE_HOME=/opt/fury-cache \
    TITLE=Fury \
    FURY_CHROMIUM_VERSION=${FPC_VERSION}

RUN test "$(dpkg --print-architecture)" = amd64 \
 || { echo "fingerprint-chromium has Linux builds for x86_64 only: build with --platform linux/amd64"; exit 1; }

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl xz-utils fontconfig python3 python3-venv xdotool \
      libasound2 libatk-bridge2.0-0 libatk1.0-0 libatspi2.0-0 libcairo2 libcups2 libdbus-1-3 \
      libdrm2 libexpat1 libgbm1 libglib2.0-0 libgtk-3-0 libnspr4 libnss3 libpango-1.0-0 \
      libx11-6 libx11-xcb1 libxcb1 libxcomposite1 libxdamage1 libxext6 libxfixes3 \
      libxkbcommon0 libxrandr2 libxshmfence1 libxss1 libxtst6 \
 && rm -rf /var/lib/apt/lists/*

RUN curl -fsSL -o /tmp/chromium.tar.xz \
      "https://github.com/adryfish/fingerprint-chromium/releases/download/${FPC_VERSION}/ungoogled-chromium-${FPC_VERSION}-1-x86_64_linux.tar.xz" \
 && echo "${FPC_SHA256}  /tmp/chromium.tar.xz" | sha256sum -c - \
 && mkdir -p /opt/chromium \
 && tar -xJf /tmp/chromium.tar.xz -C /opt/chromium --strip-components=1 \
 && rm /tmp/chromium.tar.xz /opt/chromium/chromedriver \
 && /opt/chromium/chrome --version

# The fonts a machine of each OS has, from Camoufox's bundle, which stores
# every face once in a directory per set of OSes using it. launch.py links a
# drawn machine's faces into its profile and shows the browser only those.
COPY web/chromium/font-index.py /opt/fury/font-index.py
# GitHub token as a build secret: web/camoufox/Dockerfile says why.
RUN --mount=type=secret,id=github_token \
    GITHUB_TOKEN="$(cat /run/secrets/github_token 2>/dev/null || true)" \
 && export GITHUB_TOKEN \
 && python3 -m venv /opt/fury-py \
 && /opt/fury-py/bin/pip install --no-cache-dir "camoufox==${CAMOUFOX_PY}" \
 && /opt/fury-py/bin/python -m camoufox fetch \
 && b="$(ls -d /opt/fury-cache/camoufox/browsers/*/*)" \
 && mkdir -p /opt/fury-fonts \
 && mv "$b/fonts" "$b/fontconfig" /opt/fury-fonts/ \
 && rm -rf /opt/fury-cache/camoufox/browsers \
 && /opt/fury-py/bin/python /opt/fury/font-index.py /opt/fury-fonts \
 && chmod -R a+rX /opt/fury-fonts /opt/fury-py \
 && chmod -R a+rwX /opt/fury-cache

# Viewers do not resize the desktop: its size is the identity's screen
# (launch.py, set_display), and a viewer's window would otherwise become what
# every page reads as the screen. The viewer scales instead.
RUN run=/etc/s6-overlay/s6-rc.d/svc-kasmvnc/run \
 && grep -q -- '-geometry 1024x768' "$run" \
 && sed -i 's|-geometry 1024x768|-geometry 1024x768 -AcceptSetDesktopSize 0|' "$run" \
 && page=/kclient/public/index.html \
 && grep -q 'resize=remote' "$page" \
 && sed -i 's|resize=remote|resize=scale|' "$page"

# The console's frame signs in with a ticket cookie (the same hook as the
# Camoufox image's).
COPY web/camoufox/view-auth.sh /opt/fury/view-auth.sh
RUN run=/etc/s6-overlay/s6-rc.d/init-nginx/run \
 && grep -q 'NGINX_CONFIG=/etc/nginx/sites-available/default' "$run" \
 && printf '\nbash /opt/fury/view-auth.sh "${NGINX_CONFIG}"\n' >> "$run"

COPY web/chromium/launch.py /opt/fury/launch.py
COPY web/chromium/guard /opt/fury/guard
COPY web/chromium/autostart /defaults/autostart

# What the agent may ask of this image, as for the Camoufox one: `view`,
# `open` (launch.py --open) and `control` (--reload, --quit).
LABEL dev.fury.web.features="view,open,control"
