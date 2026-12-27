# Testing

Most of hotdesk can only be verified with a real VM, so tests are split into two levels:

| Level          | Covers                                                                                                     | Command           | Runs                            |
| -------------- | ---------------------------------------------------------------------------------------------------------- | ----------------- | ------------------------------- |
| **Checks**     | Formatting, lints, unit tests, shell completion, the Home Manager module, links, and examples in the specs | `nix flake check` | In CI, on Linux and macOS       |
| **End to end** | The real CLI with real VMs                                                                                 | `nix run .#e2e`   | On demand, and before a release |

New behaviour comes with a test at the lowest level that can verify it.

The fast checks do not start a VM or build the kernel and image. Only the end-to-end tests catch regressions
in the kernel or image.

## End-to-end tests

These tests drive hotdesk the way a user does, through the CLI and, where relevant, a real terminal. They
require a host that can run VMs: a [supported](vm/platforms.md) Mac or Linux machine, or a hotdesk VM with
[KVM](extensions/kvm.md). Because hosted CI runners usually lack VM support, a developer runs them manually.

Both platforms run the same test suite, skipping only tests for features the host does not support.

The tests require no account and incur no API cost. Claude Code runs for real, but talks to a mock API server
that returns fixed responses. The downloads of agents come from a local server too, with a signing key that only
the tests use. No real credentials are used, no VM accesses the internet, and the user's configuration, caches,
and login are left untouched.

The tests use a fixed version of Claude Code, while users get the newest one. With `HOTDESK_E2E_LATEST=1`, the
tests first download the newest version from the vendor and use that instead.

Security guarantees are tested from an attacker's perspective, often as root inside the VM—for example,
attempting to write to a read-only mount or planting files to expose extra host paths to the next VM.

Every full run records VM startup times. No threshold fails the test automatically, so regressions are caught
by comparing the numbers.

## By hand

Automated tests cannot verify:

- logging in to Claude and working against the real service
- downloading packages, container images, or other artifacts from the internet
- interactive terminal behaviour and session URLs in a real browser

## Later

- Booting the image in Linux CI to catch a broken kernel or image without a developer's machine
