# Runs as root in the VM that has prepared a dev shell, right before it is shut down. Its disk becomes
# that of many VMs, so nothing may stay that should be different in each of them.
set -eu
cd /
umount /run/hotdesk/shell/source

# The log, which goes on in memory
journalctl --relinquish-var
rm -rf /var/log/journal/*
# Stopping it stores the seed once more.
systemctl stop systemd-random-seed.service
rm -f /var/lib/systemd/random-seed
# An empty file means that every VM gets an ID of its own.
: > /etc/machine-id

# Gives space back to the host.
fstrim /
# Fails if something could not be written, for example because the host's disk is full.
sync -f /
