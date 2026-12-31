# Working on hotdesk

Read `specs/overview.md` first, then the spec for the area you are changing. `crates/README.md` shows which crate is
responsible for what, and which files on the host decide what the next VM may do.

## Where things are written down

| Place       | Contents                                                              | Committed |
| ----------- | --------------------------------------------------------------------- | --------- |
| `specs/`    | What hotdesk does and why: behaviour, decisions, limits, future ideas | yes       |
| Code        | How it works. The only source of truth for details                    | yes       |
| `docs/`     | Records of finished experiments, with a date. Not updated afterwards  | yes       |
| `.scratch/` | Plans, raw results, experiments in progress, open tasks               | no        |

- **Keep implementation details out of specs.** Versions, flags, package lists, file
  layouts and measurements go stale. If a refactoring that leaves behaviour alone would
  make a sentence wrong, it does not belong in a spec.
- **One topic per spec.** Each area of `specs/` is a folder with an `overview.md`, and each
  topic has one file, however small. A file starts with what the thing is and why one
  wants it, then how to use it, how it behaves, and its limits, in short paragraphs of
  plain sentences. Lists are for real lists, a setting is explained once at its feature,
  and security promises and known gaps are never dropped.
- **Change the spec together with the behaviour**, in the same commit.
- **Mark ideas as ideas.** They go under "Later" and are not commitments. Do not
  implement one unless asked.
- **Look in `.scratch/` before you start.** The current plan is `.scratch/PLAN.md`. Keep
  it up to date as you work. Only the user deletes files there.
- Never refer to `.scratch/` from committed files other than this one.

## Principles to keep

- **hotdesk stands alone.** Do not refer to other private repositories, machines or
  accounts, and do not go looking for them. Everything needed is in this repository or
  publicly available.
- Build one milestone at a time and keep each as simple as possible.
- **Keep crates small.** Each crate in `crates/` has one responsibility and a narrow
  interface. New parts get their own crate instead of growing an existing one. This keeps
  compile times short and boundaries clear.
- Nothing specific to one project, agent or platform belongs in the core.
- Nothing the VM can write may change what the next VM is allowed to do.

## Tests

- **Unit tests** check one component and mock the others. They start no other programs.
- **Integration tests** may run real commands if the test is about them. They only use their
  own temporary folders and free ports, never affect other programs or parallel runs, and
  pass on every normal computer. New ones go into a module `integration` in the crate's `src/`,
  apart from the unit tests.
- **End-to-end tests** use the real hotdesk in real VMs, and mock only services we do not
  control.
- **Always mocked:** the APIs and logins of agents, and downloads from vendors. No test uses the
  user's configuration, login or clipboard, and no test VM has internet access.

Run only the end-to-end tests that a change needs:

- **Before a merge:** the smoke tests with `nix run .#e2e -- --smoke`, and the tests of what the
  change can affect, by name, with `nix run .#e2e NAME`.
- **The whole normal suite**, `nix run .#e2e`, only if a change can affect everything, such as the
  VM image, the hypervisor, the start or end of a session, or a very large refactoring, and before
  a release. Run it on both systems only if the change can behave differently on them.
- **Manual tests**, which the normal suite only lists, by name: if the code that they are about
  changes, or if there is another good reason, such as a bug. Each one says which change makes it
  worth running.
