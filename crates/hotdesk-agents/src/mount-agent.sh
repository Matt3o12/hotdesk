# A function for the setup script. The host has given the disk a name, because its place among the disks can change.

# $1: where the disk with the agent should appear
mount_agent() {
  for serial in /sys/block/*/serial; do
    id=
    # There is no line break at the end, which counts as an error.
    read -r id < "$serial" || :
    if [ "$id" = hotdesk-agent ]; then
      disk=${serial%/serial}
      mkdir -p "$1"
      mount -t ext4 -o ro "/dev/${disk##*/}" "$1"
      return
    fi
  done
  echo "the disk with the agent is missing" >&2
  return 1
}
