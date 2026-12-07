#!/bin/bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright 2026 Bogdan Shapovalov and the Fury authors
#
# Removes Fury Web from this Mac:
#   sudo "/Applications/Fury Web.app/Contents/Resources/uninstall.sh"
# The environments' data (~/Library/Application Support/Fury/web), Docker
# Desktop and its images stay; delete them by hand when they are not wanted.

set -u
[ "$(id -u)" = 0 ] || { echo "run it with sudo" >&2; exit 1; }
user="${SUDO_USER:-$(stat -f%Su /dev/console)}"
uid="$(id -u "$user")"
home="$(dscl . -read "/Users/$user" NFSHomeDirectory | awk '{print $2}')"

launchctl bootout "gui/$uid/dev.fury.web" 2>/dev/null || true
rm -f "$home/Library/LaunchAgents/dev.fury.web.plist"
pkill -U "$uid" -f "/Applications/Fury Web.app/Contents/MacOS/fury-agent" 2>/dev/null || true
[ -L "$home/Desktop/Fury Web" ] && rm -f "$home/Desktop/Fury Web"
rm -rf "/Applications/Fury Web.app"
pkgutil --forget dev.fury.web.app >/dev/null 2>&1 || true
pkgutil --forget dev.fury.web.docker >/dev/null 2>&1 || true
echo "Fury Web removed. Data kept in $home/Library/Application Support/Fury/web"
