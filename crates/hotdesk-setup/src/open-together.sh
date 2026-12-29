# Many folders of the host are on one device. Each of them gets to its place with a bind mount.
together=/run/hotdesk/together
mkdir -p "$together"
mount -t virtiofs -o ro together "$together"
# Apple's framework only raises its limit for open files when the VM mounts something. If that is this device, most
# folders are missing. They are there from the second time on.
umount "$together"
mount -t virtiofs -o ro together "$together"
# Otherwise, unmounting it at the end would also affect the mounts at their places.
mount --make-private "$together"
: > "$together.table"

# add_folder POSITION TARGET_FOR_TABLE
add_folder() {
  printf '%s\n' "$together/$1 $2 none bind" >> "$together.table"
}

# With one program for all, because each start takes time
show_folders() {
  mount -a -T "$together.table"
  # On Linux, each folder in it can be a mount of its own.
  umount -R "$together"
}
