# A function for the setup script. The host has given the disk a name, because its place among the disks can change.

# $1: the name of the disk, $2: where it should appear, $3: options for the file system
mount_disk() {
  for serial in /sys/block/*/serial; do
    id=
    # There is no line break at the end, which counts as an error.
    read -r id < "$serial" || :
    if [ "$id" = "$1" ]; then
      disk=${serial%/serial}
      mkdir -p "$2" && mount -t ext4 -o "$3" "/dev/${disk##*/}" "$2"
      return
    fi
  done
  echo "the disk $1 is missing" >&2
  return 1
}
