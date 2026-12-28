# Runs as root in the VM at the end of a session. It makes the disks with the caches complete, and says "unchanged" or
# "ready" for each of them, after its number. A disk is only complete if nothing uses it any more, so this stops
# everything that still runs. If something goes wrong, it says why. For the disk of a service, the variable
# finish_<number> contains the script that stops it, and kept_<number> the names of the folders that stay. Each of these
# scripts can run for as many seconds as the variable limit says.
set -eu
exec 2>&1
cd /

caches=/run/hotdesk/caches

# This script runs in a group of its own, like everything that the host starts.
own=$(sed -n 's/^0:://p' /proc/self/cgroup)

# Finds the processes in groups that match. The system's first process and the kernel's do not count.
find_others() {
  found=
  for process in /proc/[0-9]*; do
    group=
    { read -r group < "$process/cgroup"; } 2> /dev/null || continue
    group=${group#0::}
    # shellcheck disable=SC2254 # It is a pattern.
    case $group in
      "$own" | / | /init.scope) ;;
      $1) found="$found ${process#/proc/}" ;;
    esac
  done
}

# shellcheck disable=SC2086 # Several words
stop_others() {
  kill -s "$1" $found 2> /dev/null || :
}

### What the user and the agent have started

programs='*/hotdesk-ssh@*'
rounds=0
while find_others "$programs" && [ -n "$found" ] && [ "$rounds" -lt 100 ]; do
  case $rounds in
    0)
      stop_others TERM
      # Those that are stopped do not notice anything otherwise.
      stop_others CONT
      ;;
    # Interactive shells ignore the first one.
    10) stop_others HUP ;;
    # They have had a second.
    50 | 60 | 70 | 80 | 90) stop_others KILL ;;
  esac
  rounds=$((rounds + 1))
  sleep 0.02
done

### Services with a disk of their own

# $1: the number of the disk, $2: its name, $3: how much was written to it at the start
is_unchanged() {
  sync -f "$caches/$1"
  read -r _ _ _ _ _ _ after _ < "/sys/block/$2/stat"
  # Mounting alone writes something. If nothing was counted, nobody knows whether there are changes.
  [ "$3" -gt 0 ] && [ "$after" = "$3" ]
}

# This comes before all disks, because freeing one can kill a service that should stop in an orderly way.
finished=
while read -r number disk before; do
  script=''
  kept=''
  eval "script=\${finish_$number-} kept=\${kept_$number-}"
  if [ -z "$script" ] || is_unchanged "$number" "$disk" "$before"; then
    continue
  fi
  # An agent can leave files there that make it wait for ever.
  status=0
  answer=$(cd "$caches/$number/data" && timeout "${limit:?}" sh -euc "$script" 2>&1 < /dev/null) || status=$?
  if [ "$status" = 0 ]; then
    if [ "$answer" != unchanged ]; then
      # The next VM does this too. Here, it saves space.
      # shellcheck disable=SC2086 # Several words
      keep_only "$caches/$number/data" $kept || :
      continue
    fi
  elif [ "$status" = 124 ]; then
    answer='it took too long'
  else
    answer=$(echo "$answer" | tail -n 1)
  fi
  echo "$number ${answer:-the service has not stopped}"
  finished="$finished $number "
done < "$caches/start"

### The disks

# A file system claims its disk for itself, wherever it is mounted. It only gives that up after it has written
# everything, also if it goes away because the last process that used it was killed. Its folder in /sys is
# gone before that.
is_free() {
  perl -MFcntl -e 'sysopen(my $disk, $ARGV[0], O_RDONLY | O_EXCL) or exit 1' "/dev/$disk" 2> /dev/null
}

# $1: the number of the disk, $2: its name, $3: how much was written to it at the start
save() {
  disk=$2
  if is_unchanged "$1" "$2" "$3"; then
    echo "$1 unchanged"
    return
  fi

  # Gives space back to the host. It only costs space if that does not work.
  fstrim "$caches/$1" > /dev/null 2>&1 || :

  rounds=0
  while ! is_free; do
    umount --all-targets --recursive "/dev/$disk" > /dev/null 2>&1 || :
    if is_free; then break; fi
    rounds=$((rounds + 1))
    if [ "$rounds" -gt 200 ]; then
      echo "$1 something in the VM still uses them"
      return
    fi
    # Services too, for example a build that Nix does for somebody
    find_others '*'
    stop_others KILL
    sleep 0.02
  done

  # The file system does not ask the disk to store anything (nobarrier), and the VM is stopped without a warning.
  sync "/dev/$disk"
  echo "$1 ready"
}

# All at once, so that one with a problem does not stop the others.
while read -r number disk before; do
  case $finished in
    *" $number "*) ;;
    *) save "$number" "$disk" "$before" & ;;
  esac
done < "$caches/start"
wait
