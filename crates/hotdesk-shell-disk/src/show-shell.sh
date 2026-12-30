# A function for the setup script. The disk comes from a VM that has run the project's flake, so this must not change
# anything that the system has already.

# $1: the folder with the disk. $2: the command that deletes the shell
show_shell() {
  if [ -L "$1/store" ] || [ ! -d "$1/store" ]; then
    echo "the stored dev shell is damaged. After this command, it is prepared from scratch: $2" >&2
    return 1
  fi
  # Everything in here is from the image. hotdesk-dev-shell.service needs the names.
  printf '%s\n' /nix/store/* > /run/hotdesk/system-packages
  # The packages of the image stay in front of those with the same name. Their folders have a mark that keeps the file
  # system from adding files of the disk to them. Whatever changes is on the VM's own disk.
  mkdir -p /var/lib/hotdesk/store
  mount -t overlay -o "nosuid,nodev,lowerdir=$1/store,upperdir=/nix/store,workdir=/var/lib/hotdesk/store" \
    store /nix/store
  # The daemon of Nix waits for this, but not the session.
  systemctl start --no-block hotdesk-dev-shell.service
}
