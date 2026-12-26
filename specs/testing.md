# Testing

Most of hotdesk only shows that it works with a real VM. The tests therefore have two levels:

| Level          | Covers                                                                                                    | Command           | Runs                             |
| -------------- | --------------------------------------------------------------------------------------------------------- | ----------------- | -------------------------------- |
| **Checks**     | Formatting, lints, unit tests, shell completion, the Home Manager module, links and examples in the specs | `nix flake check` | In CI, on Linux and macOS        |
| **End to end** | The real command with real VMs                                                                            | `nix run .#e2e`   | On request, and before a release |

New behaviour comes with a test on the lowest level that can show it.

The checks start no VM and do not build its kernel and image. Only the end-to-end tests notice if one of these
is broken.

## End-to-end tests

These tests use hotdesk like a person does, through its command line and, where it matters, a terminal. They
need a computer that can start VMs: a [supported](vm/platforms.md) Mac or Linux computer, or a VM of hotdesk
with [KVM](extensions/kvm.md). Hosted CI runners usually cannot do it, so a developer has to start them.

Both platforms have the same tests. Only what the system or the computer does not support is skipped.

The tests need no account and cost nothing. Claude Code itself runs, but talks to a stand-in for its API with
fixed answers. No real login is ever used, and no VM reaches the internet. The user's configuration, caches
and login are not touched.

Security promises are tested from the side of an attacker, often as root in the VM. Such a test tries to write
to a read-only folder, for example, or prepares files so that the next VM sees more.

Every complete run measures the start time. No limit makes the test fail, so a person has to compare the
numbers.

## By hand

The tests cannot show whether these work:

- logging in to Claude, and work with the real service
- downloads from the internet, such as packages and container images
- how a session looks and feels in a real terminal, and names of sessions in a real browser

## Later

- Start the image in CI on Linux, to notice a broken kernel or image without a developer's computer
