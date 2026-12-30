# Runs as root in a VM that has started with a copy of the new system. Every session starts the same services.
set -eu
if ! systemctl is-system-running --wait > /dev/null; then
  echo "these services have failed: $(systemctl list-units --failed --plain --no-legend | cut -d ' ' -f 1 | tr '\n' ' ')" >&2
  exit 1
fi
runuser -u agent -- bash --login -c 'git --version && nix --version' > /dev/null
