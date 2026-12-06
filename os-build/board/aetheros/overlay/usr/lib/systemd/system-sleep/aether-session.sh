#!/bin/sh
# aether-session.sh — systemd sleep hook.
#
# The compositor cannot keep the DRM master across a suspend: the session is
# paused, the compositor exits (often with status 0), and the shell then finds
# no Wayland socket and restarts in a loop — the owner's "the OS becomes
# unresponsive after the lid is closed and opened back" (2026-12-06).
#
# Restarting the session on resume recreates the socket and the shell reconnects.
# The unit also sets Restart=always, so a compositor that exits on its own is
# brought back even without this hook.
case "${1:-}" in
    post)
        systemctl restart aether-session.service aether-shell.service >/dev/null 2>&1 || true
        ;;
esac
exit 0
