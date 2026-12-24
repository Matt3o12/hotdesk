# Boot time findings

What we learned from an experiment in December 2026, before hotdesk was written. This is a
record of that experiment and is not updated. The [specs](../specs/overview.md) describe
hotdesk itself.

**A full Linux system with systemd can be ready in under 0.3 s on a Mac.** The kernel
matters far more than the distribution.

"Ready" means that the disk and the shared folder are mounted and a normal user can run a
command. All times are medians in milliseconds, from an M5 Max with 64 GB, using vfkit on
Apple's Virtualization framework. Unless noted, VMs had 17 CPUs and 16 GB.

## Results

| System                       | One VM | Five at once | First HTTPS request, one VM |
| ---------------------------- | ------ | ------------ | --------------------------- |
| NixOS, stock kernel          | 628    | 863          | 825                         |
| NixOS, small kernel          | 289    | 393          | 404                         |
| Debian 13, Debian's kernel   | 623    | 821          | 961                         |
| **Debian 13, small kernel**  | **279**| **369**      | **422**                     |

The Debian and NixOS rows are tuned in the same way. Without tuning, NixOS took 5500 ms and
Debian about 1900 ms. Differences below about 3% are noise. "Five at once" for the stock
NixOS kernel comes from a separate series.

## What made the difference

| Change                                                    | Effect                                    |
| --------------------------------------------------------- | ----------------------------------------- |
| Small kernel with everything built in                     | about 625 to 300 ms                       |
| No initial RAM disk                                       | 1313 to 1032 ms                           |
| Tell systemd the console's type and size                  | 5504 to 3403 ms; it waited for replies    |
| Raise systemd's limit on mounts per second                | 3403 to 1704 ms                           |
| Do not load `dmi_sysfs`                                   | 739 to 642 ms, stock kernel only          |
| Expedited RCU until ready, then normal                    | 702 to 642 ms                             |
| Start with four CPUs, add the others once ready           | faster when several VMs start at once     |
| Set up memory records in parallel (deferred struct pages) | 296 to 282 ms, more with more memory      |

Debian also needed `/tmp` on disk instead of in RAM, and markers that stop systemd from
repeating its first-boot work every time.

These had no useful effect: a newer kernel version, fewer systemd units, compressing the
initial RAM disk differently, and not clearing memory pages.

Do not remove the virtual random-number device. Without it, the first HTTPS request took
4.6 s.

## Network

- **A proxy over vsock beats a virtual network card.** The first HTTPS request took 844 ms
  instead of 1122 ms, with the kernel used at the time.
- **NAT stops working after about 250 VMs in an hour.** Each VM takes an address from the
  Mac's pool and keeps it for an hour.
- **A tunnel for programs without proxy support is cheap:** 0.4 ms per connection and about
  70 MB of memory in the VM. Host names still reach the proxy, so filtering by name is
  possible. UDP and ping do not work.
- With the tunnel stopped, even root had no other way out.

## Memory and disk

- Five idle VMs with 16 GB each used about 5 GB on the Mac.
- Writing 5 GB inside a 2 GB VM worked, because all files go to disk.
- Cloning a disk takes less than a millisecond.
- VMs did not see each other's files, and the template stayed unchanged.

## Containers

Podman works on the small kernel when run as root, including networks, limits and image
builds. Rootless containers ran but had no internet access through the tunnel. Docker was
not tested.

## Not tested

- Claude Code, or any other real work, inside the VM
- Several busy VMs at once
- An interactive terminal
