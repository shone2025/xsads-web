#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# Firewall first, relay second, and only then the ready marker the agent waits
# for before the browser joins this namespace (agent/src/web.rs, wait_ready).
#
# The rule: only the relay's uid opens connections out. The browser shares the
# namespace and so these rules; it can reach loopback (the relay) and answer
# connections made to it (the desktop page), and nothing else. A dead relay or
# upstream is no network, never this machine's own address.
set -euo pipefail

uid=$(id -u relay)
upstream_file=/run/fury/upstream
relay_port=8080

if [ ! -s "$upstream_file" ]; then
  echo "no upstream at $upstream_file: refusing to start" >&2
  exit 1
fi

# Native nftables rather than iptables: `meta skuid` is part of nf_tables
# itself, while iptables' owner match is a separate kernel module that some
# kernels (Container-Optimized OS among them) are built without. The inet
# table holds IPv4 and IPv6 alike; web.rs disables IPv6 here as well.
nft -f - <<EOF
table inet fury {
  chain output {
    type filter hook output priority filter; policy drop;
    # Docker's resolver can sit on loopback, and it asks the host's: a name
    # looked up there would leave from the host. Only the relay resolves.
    oifname "lo" meta l4proto { tcp, udp } th dport 53 meta skuid != $uid reject
    oifname "lo" accept
    # Answers to connections made into the namespace: the desktop's page.
    ct state established,related accept
    meta skuid $uid accept
    reject
  }
}
EOF

upstream=$(cat "$upstream_file")
setpriv --reuid="$uid" --regid="$uid" --clear-groups --inh-caps=-all \
  env HOME=/var/lib/relay FURY_HOME=/var/lib/relay \
  fury-agent relay "$upstream" --port "$relay_port" &
pid=$!
unset upstream
trap 'kill -TERM "$pid" 2>/dev/null' TERM INT

for _ in $(seq 1 100); do
  if (exec 3<>"/dev/tcp/127.0.0.1/$relay_port") 2>/dev/null; then
    touch /tmp/fury-ready
    break
  fi
  if ! kill -0 "$pid" 2>/dev/null; then
    echo "the relay exited before listening" >&2
    exit 1
  fi
  sleep 0.1
done
if [ ! -f /tmp/fury-ready ]; then
  echo "the relay did not listen on $relay_port within 10 s" >&2
  exit 1
fi

wait "$pid"
