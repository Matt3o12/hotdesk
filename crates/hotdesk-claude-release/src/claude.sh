#!/bin/sh
# hotdesk decides which version runs, and nothing in a VM could keep another one.
export DISABLE_UPDATES=1 DISABLE_AUTOUPDATER=1 DISABLE_INSTALLATION_CHECKS=1
# Otherwise, plugins would not be updated either.
export FORCE_AUTOUPDATE_PLUGINS="${FORCE_AUTOUPDATE_PLUGINS-1}"
exec /opt/hotdesk/agent/claude "$@"
