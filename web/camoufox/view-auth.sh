#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# Lets the Fury console show this desktop inside its own page (web/README.md,
# "控制台"). A frame cannot sign in with user:password in its address, so the
# agent hands this container a ticket (FURY_VIEW_TICKET, in the env file that
# carries the password). /fury-view?t=<ticket> trades it for a cookie, and the
# cookie stands in for the password from then on.
#
# Run by the stock init-nginx script after it has written the config, which
# is the argument. That script deletes every '#' in the config, so nothing
# written here may contain one.
set -eu
conf="$1"
t="${FURY_VIEW_TICKET:-}"
c="${FURY_VIEW_COOKIE:-}"
[ -n "$t" ] && [ -n "$c" ] || exit 0
case "$t$c" in
  *[!A-Za-z0-9_]*) echo "fury view: the ticket or cookie name has other characters; not enabled"; exit 0 ;;
esac
# No password, nothing to stand in for.
grep -q 'auth_basic  *"Login";' "$conf" || exit 0
sub="${SUBFOLDER:-/}"
sed -i 's|auth_basic  *"Login";|auth_basic $fury_auth;|' "$conf"
sed -i "1i map \$arg_t \$fury_view_ok { \"${t}\" 1; default 0; }" "$conf"
sed -i "1i map \$cookie_${c} \$fury_auth { \"${t}\" off; default \"Login\"; }" "$conf"
# A ticket is longer than the default bucket holds; nginx then refuses to start.
sed -i "1i map_hash_bucket_size 128;" "$conf"
# Only the plain-HTTP server, the one the agent publishes. The cookie is set
# on success only: add_header without `always` leaves the 403 without it.
sed -i "0,/listen ${CUSTOM_PORT:-3000} default_server;/s||&\n  location = ${sub}fury-view {\n    auth_basic off;\n    absolute_redirect off;\n    if (\$fury_view_ok = 0) { return 403; }\n    add_header Set-Cookie \"${c}=${t}; Path=/; HttpOnly; SameSite=Lax\";\n    add_header Cache-Control no-store;\n    return 302 ${sub};\n  }|" "$conf"
echo "fury view: enabled"
