# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# The relay of a web-mode environment (web/README.md): `fury-agent relay` and
# the firewall of the network namespace the browser container joins.
#
#   docker build -f web/relay/Dockerfile -t fury-web-relay .
#
# Built from the repository root, like server/Dockerfile.

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY shared-rs ./shared-rs
COPY shared ./shared
COPY platform-rs ./platform-rs
COPY agent ./agent
# relay.rs include_str!s the probe page out of here, and web_console.rs
# include_str!s the console page out of web/console.
COPY tools/detect-suite ./tools/detect-suite
COPY web/console ./web/console
# The repository's member list names the desktop shell and the detect suite,
# which are not sent, and cargo refuses a member it cannot find.
RUN sed -i 's|^members = .*|members = ["agent", "shared-rs", "platform-rs"]|' Cargo.toml \
 && cargo build --release -p fury-agent --bin fury-agent

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates nftables \
 && rm -rf /var/lib/apt/lists/*
# 64000 is web.rs's RELAY_UID: the only uid the firewall lets out.
RUN groupadd -g 64000 relay && useradd -r -u 64000 -g 64000 -d /var/lib/relay -m relay
COPY --from=build /src/target/release/fury-agent /usr/local/bin/fury-agent
COPY web/relay/entrypoint.sh /usr/local/bin/fury-relay-entrypoint
RUN chmod 0755 /usr/local/bin/fury-relay-entrypoint
ENTRYPOINT ["/usr/local/bin/fury-relay-entrypoint"]
