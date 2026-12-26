# Testing

Most of hotdesk only shows its worth with a real VM. The tests therefore have two levels:

| Level          | Covers                                                                                                    | Command           | Runs                             |
| -------------- | --------------------------------------------------------------------------------------------------------- | ----------------- | -------------------------------- |
| **Checks**     | Formatting, lints, unit tests, shell completion, the Home Manager module, links and examples in the specs | `nix flake check` | In CI, on Linux and macOS        |
| **End to end** | The real command with real VMs                                                                            | `nix run .#e2e`   | On request, and before a release |

The checks start no VM, and do not build its kernel and image. Only the end-to-end tests notice if one of these is broken.

## End-to-end tests

- **They need a computer that can start VMs:** a [supported](vm-runtime.md#platforms) Mac or Linux host, or a hotdesk VM with
  [KVM](extensions.md#kvm). Hosted CI runners are VMs themselves and usually cannot do it, so a developer has to
  start these tests.
- **Both platforms have the same tests.** Only what the system or the computer does not offer is skipped.
- **They use hotdesk like a person does:** through its command line and, where it matters, a terminal.
- **They need no account and cost nothing.** Claude Code itself runs, but talks to a small stand-in for its API that
  gives fixed answers. A real login is never used.
- **No VM reaches the internet**, whatever runs in it. Servers that a test needs run on the same computer.
- **They leave the user's data alone:** configuration, caches and the agent's state are in a temporary folder. After each
  test, no VM may be left.
- **Safety promises are tested from the attacker's side**, often as root in the VM: writing to a read-only folder,
  connecting to other services of the host, or preparing files so that the next VM sees more.
- **Every complete run measures the start time.** There is no limit that fails, so a person has to compare the numbers.

New behaviour comes with a test on the lowest level that can show it.

## By hand

The tests cannot show whether these work:

- Logging in to Claude, and work with the real service
- Downloads from the internet, such as packages and container images
- How a session looks and feels in a real terminal window, and names of sessions in a real browser

## Later

- Start the image in CI on Linux, to notice a broken kernel or image without a developer's computer
