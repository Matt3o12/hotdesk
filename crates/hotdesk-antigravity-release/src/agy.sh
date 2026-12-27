#!/bin/sh
# hotdesk decides which version runs, and nothing in a VM could keep another one.
export AGY_CLI_DISABLE_AUTO_UPDATE=true
exec /opt/hotdesk/agent/agy "$@"
