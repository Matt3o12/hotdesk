# Testing

Most of hotdesk only shows its worth with a real VM, so tests exist on three levels.

| Level          | Covers                                                    | Needs            | Runs                             |
| -------------- | --------------------------------------------------------- | ---------------- | -------------------------------- |
| **Checks**     | Formatting, lints, unit tests, consistency of the specs   | Nix              | `nix flake check`, always        |
| **Image**      | The kernel and image boot, and the expected services work | A Linux machine  | CI                               |
| **End to end** | The real command starts real VMs                          | A supported host | On request, and before a release |

- **End-to-end tests are a separate command** and not part of `nix flake check`. Starting a VM
  needs a real Mac, or Linux with KVM. Hosted CI runners are VMs themselves, and usually cannot do it.
- **Both platforms have the same tests.** Only what does not exist on one of them is skipped there. They also run
  inside a hotdesk VM with KVM.
- **They grow with each milestone.** The first ones come with the first VM. A milestone is
  complete when its behaviour has a test.
- **They use hotdesk like a person does:** through its command line and, where it matters,
  a real terminal.
- **They need no account and cost nothing.** Claude talks to a small stand-in for its API
  that gives fixed answers. Only a separate, optional test uses the real service.
- **They leave nothing behind** and never touch the user's configuration, caches or agent
  state.
- **Safety promises are tested from the attacker's side**, as root in the VM: writing to a
  read-only folder, or reaching a blocked host.
- **Start time is measured regularly**, so that it does not get worse unnoticed.
