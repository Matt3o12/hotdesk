# Functions for the setup script. They show the caches at their places. All caches with the same key are folders on
# one disk, which is mounted once.
#
# An agent may have put links on the disk or into the project. That is why every path has to be the real
# one, before and after something is mounted there.

caches=/run/hotdesk/caches

fail() {
  echo "$*" >&2
  exit 1
}

# $1: the number of the disk, $2: the key of its caches. What follows is about this disk, until start_caches. The host
# has given it a name, because its place among the disks can change.
open_caches() {
  number=$1
  case $2 in
    :repo | :worktree) remedy="'hotdesk cache delete'" ;;
    *) remedy="'hotdesk cache delete --key $2'" ;;
  esac
  disk=
  for serial in /sys/block/*/serial; do
    id=
    # There is no line break at the end, which counts as an error.
    read -r id < "$serial" || :
    if [ "$id" = "hotdesk-cache-$number" ]; then
      disk=${serial%/serial}
      disk=${disk##*/}
    fi
  done
  [ -n "$disk" ] || fail "the disk with the caches is missing"
  mkdir -p "$caches/$number"
  # Reading should not count as a change. The host stores the disk only after the VM is gone, so nothing
  # in here has to wait until something is stored for certain.
  mount -t ext4 -o noatime,noinit_itable,nobarrier "/dev/$disk" "$caches/$number" ||
    fail "the caches with the key '$2' are damaged. $remedy deletes them"
}

# $1: name, $2: where it should appear. Runs before this folder is created.
check_place() {
  real=$(realpath -m -- "$2")
  [ "$real" = "$2" ] ||
    fail "the cache '$1' cannot be at $2, because this leads through a link to $real"
  [ -d "$2" ] || [ ! -e "$2" ] ||
    fail "the cache '$1' cannot be at $2, because this is not a folder"
}

# $1: where a cache should appear, $2: the user. Only creates what is missing, also in the project, and leaves
# other folders as they are. As the user, so that everything new belongs to them, and a link that somebody
# puts there right now leads to nothing that they could not reach anyway.
create_place() {
  setpriv --reuid="$2" --regid="$2" --clear-groups mkdir -p -- "$1"
}

# $1 and $2 as for check_place. $3: the user
show_cache() {
  folder=$caches/$number/$1
  if [ ! -e "$folder" ] && [ ! -L "$folder" ]; then
    install -d -o "$3" -g "$3" -- "$folder"
  fi
  if [ -L "$folder" ] || [ ! -d "$folder" ]; then
    fail "the cache '$1' is not a folder any more. $remedy deletes it"
  fi
  mount --bind -- "$folder" "$2"
  # Another VM can change the project at the same time.
  if [ "$(realpath -e -- "$2")" != "$2" ] || [ ! "$2" -ef "$folder" ]; then
    fail "the cache '$1' cannot be at $2, because something else has changed this folder"
  fi
}

# Remembers how much was written up to now. Everything after that is a change.
start_caches() {
  # The file system takes a note when the first file is opened.
  opened=$caches/$number/.opened
  if [ -L "$opened" ] || [ ! -f "$opened" ]; then
    rm -rf -- "$opened"
    : > "$opened"
  fi
  : < "$opened"
  sync -f "$caches/$number"
  read -r _ _ _ _ _ _ written _ < "/sys/block/$disk/stat"
  echo "$number $disk $written" >> "$caches/start"
}
