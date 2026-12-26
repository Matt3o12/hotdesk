# Stops Docker at the end of a session, so that its images and the build cache are complete. Runs in
# Docker's folder.

# How long Docker may take once its containers are gone, in steps of 20 ms
steps=1500

# Without the socket, nobody starts it again.
systemctl stop --no-block docker.socket docker.service
while state=$(systemctl show --property ActiveState --value docker.service) &&
  [ "$state" != inactive ] && [ "$state" != failed ]; do
  # Docker would give each container 10 seconds. The user can choose in which group of processes theirs are.
  find /sys/fs/cgroup -type d -name 'docker-*.scope' 2> /dev/null | while read -r group; do
    { echo 1 > "$group/cgroup.kill"; } 2> /dev/null || :
  done
  steps=$((steps - 1))
  if [ "$steps" = 0 ]; then
    echo "Docker has not stopped in time"
    exit 1
  fi
  sleep 0.02
done
# Docker only deletes this when it stops in an orderly way. The state says too little: it is also bad if Docker could not
# start again with changed settings.
if [ -e /run/docker.pid ]; then
  echo "Docker has not stopped properly"
  exit 1
fi

### Containers

# Their files are next to those of the images. Nobody needs them, because the containers themselves are not kept.
mounts=image/overlay2/layerdb/mounts
# This script deletes files in both.
for folder in overlay2 "$mounts"; do
  if [ "$(realpath -m "$folder")" != "$PWD/$folder" ]; then
    echo "there is a link instead of Docker's folder $folder"
    exit 1
  fi
done
layers=
for file in "$mounts"/*/mount-id "$mounts"/*/init-id; do
  id=
  # There is no line break at the end, which counts as an error.
  { read -r id < "$file"; } 2> /dev/null || :
  case $id in
    '' | *[!0-9a-z-]*) ;;
    *)
      layers="$layers
overlay2/$id"
      ;;
  esac
done

### Changes

# Docker writes something each time it runs. What counts is which images, names, layers and results of builds there
# are. Each build also leaves a record, even if all of its results were there before. That does not count.
content=$(
  # "l" contains short names for the layers.
  others=$(find overlay2 -mindepth 1 -maxdepth 1 2> /dev/null | sort | grep -vxF -e overlay2/l -e "$layers" || :)
  echo "$others"
  # A build that fails can still have filled a cache for its steps (RUN --mount=type=cache), which is a layer that
  # stays open. The files that a build gets from the project are in such a layer too. When those were changed does not
  # matter, and is different in each worktree.
  images=$(find image/overlay2/layerdb -name cache-id -exec grep -h '' {} + 2> /dev/null | sed 's|^|overlay2/|' || :)
  for layer in $(echo "$others" | grep -vxF -e "$images" || :); do
    [ -e "$layer/committed" ] ||
      find "$layer/diff" -mindepth 1 ! -type d -printf '%p %s\n' 2> /dev/null | sort
  done
  find image/overlay2/imagedb/content/sha256 -mindepth 1 -maxdepth 1 2> /dev/null | sort
  grep -vxF '{"Repositories":{}}' image/overlay2/repositories.json 2> /dev/null || :
)
content=$(echo "$content" | sha256sum)
# Without the file, there was nothing yet.
before=$(echo | sha256sum)
if [ -f ../content ] && [ ! -L ../content ]; then
  before=$(cat ../content)
fi
if [ "$content" = "$before" ]; then
  echo unchanged
  exit
fi

for layer in $layers; do
  short=
  { read -r short < "$layer/link"; } 2> /dev/null || :
  case $short in
    '' | *[!0-9A-Z]*) ;;
    *) rm -f "overlay2/l/$short" ;;
  esac
  rm -rf --one-file-system "$layer"
done
rm -rf "$mounts"
rm -rf ../content
echo "$content" > ../content
