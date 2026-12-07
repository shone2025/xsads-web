# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# The browser of a web-mode environment (web/README.md): Camoufox on a KasmVNC
# desktop. It has no network of its own; agent/src/web.rs starts it inside the
# relay container's namespace.
#
#   docker build -f web/camoufox/Dockerfile -t fury-web-camoufox .

FROM ghcr.io/linuxserver/baseimage-kasmvnc:debianbookworm

# Pinned: an environment is drawn with one Camoufox build and refuses to start
# on another (launch.py), so changing this is a migration, not an update.
ARG CAMOUFOX_PY=0.5.9

ENV XDG_CACHE_HOME=/opt/fury-cache \
    TITLE=Fury

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      python3 python3-venv libgtk-3-0 libdbus-glib-1-2 libasound2 libx11-xcb1 libxtst6 \
 && rm -rf /var/lib/apt/lists/*

RUN python3 -m venv /opt/camoufox \
 && /opt/camoufox/bin/pip install --no-cache-dir "camoufox==${CAMOUFOX_PY}" \
 && /opt/camoufox/bin/python -m camoufox fetch \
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

# The console shows the desktop in a frame of its own page, where a browser
# sends no password from the address: view-auth.sh lets a ticket cookie stand
# in for it. Run at the end of the stock nginx setup, which it edits.
COPY web/camoufox/view-auth.sh /opt/fury/view-auth.sh
RUN run=/etc/s6-overlay/s6-rc.d/init-nginx/run \
 && grep -q 'NGINX_CONFIG=/etc/nginx/sites-available/default' "$run" \
 && printf '\nbash /opt/fury/view-auth.sh "${NGINX_CONFIG}"\n' >> "$run"

COPY web/camoufox/launch.py /opt/fury/launch.py
COPY web/camoufox/autostart /defaults/autostart

# What the agent may ask of this image: `view`, the ticket above; `open`,
# launch.py --open. An older image is started without them.
LABEL dev.fury.web.features="view,open"
