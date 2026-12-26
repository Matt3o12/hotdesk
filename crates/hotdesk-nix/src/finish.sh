# Runs as root at the end of a session. Waits until everything is saved that Nix has built up to now, and marks what the
# session has used. What it prints is the reason if something could not be saved.
queue=/run/hotdesk/built
builds=/run/hotdesk/nix-builds

set -- "$queue"/*
if [ -e "$1" ]; then
  # Usually, it already runs.
  systemctl start --no-block hotdesk-builds.service
  for entry; do
    while [ -e "$entry" ]; do sleep 0.02; done
  done
fi

# The host deletes what was not used for the longest time. It only sees the dates of the files. Another VM can replace
# them with links at any time.
find /nix/store -mindepth 1 -maxdepth 1 -cnewer /etc/nix/hotdesk.conf -printf '%f\n' |
  while read -r name; do
    file=$builds/${name%%-*}.narinfo
    [ ! -f "$file" ] || printf '%s\0' "$file"
  done |
  xargs -0 -r touch -c -h --

[ ! -s /run/hotdesk/not-saved ] || tail -n 1 /run/hotdesk/not-saved
