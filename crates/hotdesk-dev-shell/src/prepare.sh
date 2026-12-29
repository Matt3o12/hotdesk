# Runs in a VM without an agent, as the usual user. It builds a dev shell into the VM's own disk,
# which hotdesk keeps afterwards.
#
#   $1  the flake's folder in its source, or empty
#   $2  the name of the shell, or empty for the usual ones
#
# If there is a second disk, it is that of an earlier shell of the same project.
#
# /etc/hotdesk/dev-shell is the result, and /etc/profile enters it. result.json tells the host:
#
#   shell     the name of the shell, or null if the flake has none
#   programs  paths of the programs in it
#   files     the files of the source that Nix has read
#   links     the links that it has followed
#   folders   the folders that it has listed
set -euo pipefail

inside=$1 name=$2
input=/run/hotdesk/shell
system=$(uname -m)-linux
work=$(mktemp -d)
sudo chown agent: "$input"
# ssh only knows the size of a terminal that it reads from.
if [ -t 1 ] && [ -n "${COLUMNS-}" ]; then stty cols "$COLUMNS"; fi

### The source

stored=$(nix store add --name source "$input/source")
flake=path:$stored
if [ -n "$inside" ]; then
  flake+="?dir="$(jq --null-input --raw-output --arg dir "$inside" '$dir | @uri')
fi
# Linux changes the time of the last access if it is older than that of the last change, which is one
# second after 1970 began for everything in the store. That tells what Nix reads from now on. A folder
# comes after its content, because find reads it as well.
sudo find "$stored" -depth -exec touch --no-dereference --time=atime --date=@0 {} +

### The shell

# The flake can have settings for Nix, such as caches with their keys. There is nobody to ask, and they
# only have an effect on this disk, which no other project uses.
options=(--no-write-lock-file --accept-flake-config)
if [ -b /dev/vdb ]; then
  # What the earlier shell has in common with this one does not have to be downloaded or built again.
  sudo mkdir -p /mnt/earlier
  sudo mount /dev/vdb /mnt/earlier
  options+=(--extra-substituters "local?root=/mnt/earlier&trusted=true&priority=1")
fi

names=$(nix eval "${options[@]}" --json "$flake#." --apply "flake:
  if flake ? devShells.$system then builtins.attrNames flake.devShells.$system
  else if flake ? devShell.$system then [ \"default\" ]
  else if flake ? devShells || flake ? devShell then null
  else [ ]")
if [ "$names" = null ]; then
  # Starting without it would be a surprise.
  echo "The flake only has dev shells for other systems, and none for $system." >&2
  exit 1
fi
known="It has: $(jq --raw-output 'join(", ")' <<< "$names")"
if [ -z "$name" ]; then
  # Its own shell for agents, or the usual one
  name=$(jq --raw-output 'map(select(. == "agent" or . == "default")) | first // empty' <<< "$names")
  if [ -z "$name" ] && [ "$names" != "[]" ]; then
    echo "None of the flake's dev shells is called 'default'. $known" >&2
  fi
elif ! jq --exit-status --arg name "$name" 'index([$name])' <<< "$names" > /dev/null; then
  # Nix would also take a package with this name.
  echo "The flake has no dev shell called '$name'. $known" >&2
  exit 1
fi
: > "$work/programs"
if [ -n "$name" ]; then
  shell=$flake
  # Without a name, Nix also finds a shell in the place where flakes had it earlier.
  if [ "$name" != default ]; then
    # The dot at the start is for this place and no other. The quotes keep a dot in the name from leading to another
    # attribute, and the encoding keeps Nix from giving a meaning to anything else in it.
    shell+="#.devShells.$system."$(jq --null-input --raw-output --arg name "$name" '"\"\($name)\"" | @uri')
  fi
  nix print-dev-env "${options[@]}" --profile "$work/profile" "$shell" > "$work/shell"
  sudo install -m 644 "$work/shell" /etc/hotdesk/dev-shell
  sudo install -m 644 "$input/enter" /etc/profile.d/hotdesk-dev-shell.sh
  # Keeps it if somebody collects garbage.
  sudo ln -sfn "$(readlink -f "$work/profile")" /nix/var/nix/gcroots/hotdesk-dev-shell

  path=$(nix print-dev-env "${options[@]}" --json "$shell" | jq --raw-output '.variables.PATH.value // ""')
  IFS=: read -r -a folders <<< "$path"
  for folder in "${folders[@]}"; do
    if [ -d "$folder" ]; then
      find -L "$folder" -maxdepth 1 -type f -perm /111 -printf "$folder/%f\n" >> "$work/programs"
    fi
  done
fi

### What the host has to know

read_since() { find "$stored" -type "$1" -newerat @1 -printf "$2"; }
# Folders first, because everything after that reads them too.
read_since d '%P\0' > "$work/folders"
read_since l '%P\0' > "$work/links"
read_since f '%P\0' > "$work/files"
jq --null-input --arg name "$name" \
  --rawfile programs "$work/programs" --rawfile folders "$work/folders" \
  --rawfile links "$work/links" --rawfile files "$work/files" '
  def items: split("\u0000")[:-1];
  {
    shell: (if $name == "" then null else $name end),
    programs: ($programs | split("\n")[:-1]),
    files: ($files | items),
    links: ($links | items),
    folders: ($folders | items),
  }' > "$input/result.json"

### Leftovers

cd /
if [ -b /dev/vdb ]; then sudo umount /mnt/earlier; fi
sudo rm -rf "$work" /mnt/earlier
# The project does not belong on the disk. Its profile in the folder above has kept the source alive. This
# fails if the shell itself refers to it, for example to a script in it.
nix store delete "$stored" &> /dev/null || true
