# Testing

Most of hotdesk can only be verified with a real VM, so tests are split into two levels:

| Level          | Covers                                                                                                                                       | Command           | Runs                                                                   |
| -------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | ----------------- | ---------------------------------------------------------------------- |
| **Checks**     | Formatting, lints, unit tests, configuration and project groups, shell completion, the Home Manager module, links, and examples in the specs | `nix flake check` | In CI, on Linux, and for `stable` and automatic updates also on macOS  |
| **End to end** | The real CLI with real VMs                                                                                                                   | `nix run .#e2e`   | Before a merge, those that a change can affect. In CI, on x86_64 Linux |

New behaviour comes with a test at the lowest level that can verify it.

The fast checks do not start a VM or build the kernel and image. CI builds these two as well, which shows that
they can still be built. Only the end-to-end tests show whether they work.

CI keeps the results of earlier builds to save time. It also passes without them.

## End-to-end tests

These tests drive hotdesk the way a user does, through the CLI and, where relevant, a real terminal. They
require a host that can run VMs: a [supported](vm/platforms.md) Mac or Linux machine, or a hotdesk VM with
[KVM](extensions/kvm.md). CI runs them on x86_64 Linux only: the smoke tests for every pull request, and the normal
suite in several parts for every push to `main` or `stable` and for every
[automatic update](updates.md#how-these-updates-get-into-hotdesk). For the other platforms, a developer runs them on
such a computer.

Which of them run depends on the change:

- **Smoke tests** show quickly whether the most important things still work: a session starts and ends cleanly,
  the terminal works, the project's files arrive, and the VM cannot reach other files of the host. They run before
  every merge: `nix run .#e2e -- --smoke`. The tests of what the change can affect run as well, by name:
  `nix run .#e2e NAME`.
- The **normal suite** only runs as a whole if a change can affect everything, such as the VM image, the hypervisor,
  the start or end of a session, or a very large refactoring, and before a release: `nix run .#e2e`. It runs on several
  platforms only if the change can behave differently on them. At the end, it lists the manual tests that it did not
  run, so that nobody takes a success for a complete one.
- **Manual tests** take long and rarely find something. They only run by name, if the code that they are about
  changes, or if there is another good reason, such as a bug. Each one says which change makes it worth running. Some
  of them try all cases of something of which the normal suite only tries a few.

Several groups of tests run at the same time. How many depends on the processors and the memory of the computer, so
that a small one is not overloaded. `HOTDESK_E2E_GROUPS` sets another number.

The tests are the same on all platforms, skipping only those for features the host does not support.

The tests require no account and incur no API cost. Claude Code runs for real, but talks to a mock API server
that returns fixed responses. So does Antigravity, with a mock of the Gemini API. The downloads of agents come
from a local server too, and those of Claude Code are signed with a key that only the tests use. Security updates
come from a small Debian archive on the same computer, signed with another such key, and only the tests about them
start any. No real
credentials are used, no VM accesses the internet, and the user's configuration, caches, and login are left
untouched.

The tests use a fixed version of each agent, while users get the newest one. With `HOTDESK_E2E_LATEST=1`, the
tests first download the newest version of Claude Code from the vendor and use that instead.

Security guarantees are tested from an attacker's perspective, often as root inside the VM—for example,
attempting to write to a read-only mount or planting files to expose extra host paths to the next VM.

One manual test measures how long a VM takes to start. No threshold fails them automatically, so regressions are
caught by comparing the numbers.

## By hand

Automated tests cannot verify:

- logging in to Claude or to a Google account, and working against the real services
- Claude models in Antigravity, which only Google's service provides
- everything in Antigravity that comes after accepting Google's terms of service, such as its trust prompt and
  `auto` mode
- downloading packages, container images, or other artifacts from the internet
- interactive terminal behaviour and session URLs in a real browser
