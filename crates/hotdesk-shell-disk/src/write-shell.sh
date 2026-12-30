# Runs in the VM that has built a dev shell, as the usual user, and writes everything that a session needs to the new
# disk. That includes packages that the image has now, because a later image may have others.
#
#   $1  the profile of Nix with the shell
#   $2  the file with its environment
set -euo pipefail

disk=/run/hotdesk/new-dev-shell
paths=$(mktemp)
# Each package comes after those that it needs.
nix-store --query --requisites "$1" > "$paths"
xargs nix-store --dump-db < "$paths" | sudo tee "$disk/registration" > /dev/null
sudo install -m 644 "$2" "$disk/environment"
sudo mkdir "$disk/store"
xargs sudo cp -a --target-directory "$disk/store" < "$paths"
rm "$paths"
