#!/bin/sh
# This wrapper replaces itself so the group leader retains its PID.
set -eu
pgid=$(ps -o pgid= -p "$$" | tr -d ' ')
[ "$pgid" = "$$" ] || exit 1
printf '%s\n' "$pgid" >> "$FIREFOX_GROUPS"
exec "$REAL_FIREFOX" "$@"
