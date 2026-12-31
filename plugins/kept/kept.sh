#!/bin/sh
# Claude Code started from the Dock or an editor has a shorter PATH than a terminal. The last
# place is a link that `kept setup claude-code` leaves.
for kept in "$(command -v kept)" "$HOME/.local/bin/kept" "$HOME/.cargo/bin/kept" \
  /opt/homebrew/bin/kept /usr/local/bin/kept /home/linuxbrew/.linuxbrew/bin/kept "$HOME/.kept/bin/kept"; do
  [ -x "$kept" ] && exec "$kept" "$@"
done
[ "$1" = hook ] && exit 0
echo "the kept program is not installed: https://github.com/codexofc/kept#install" >&2
exit 127
