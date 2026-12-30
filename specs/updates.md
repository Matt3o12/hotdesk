# Updates

An agent works with whatever it finds on the internet, and new security holes are found every day. The programs around it
should therefore never be old, without anybody having to think of it. Two things take care of that:

- **hotdesk installs security updates in the system of its VMs itself**, once a day, on your computer.
- **New versions of hotdesk** bring everything else, such as the kernel. You have to install them.

## The system of the VMs

The [image](vm/image.md) of hotdesk contains Debian packages. When you start a session and the last check was more than a day
ago, hotdesk looks for security updates in the background. Your session does not wait for that, and the check goes on if you
end the session.

hotdesk installs the updates in a separate VM and stores the result as the new system. Every session that starts afterwards
uses it. Sessions that are already running, including the one that started the check, keep the old one. The replaced system is
deleted a day later. If the result would have the same packages as the system that is already there, hotdesk keeps that one,
and the check counts as a success.

Only security updates are installed this way, from Debian's normal servers, together with new packages that such an update needs.
All other packages stay as they came with hotdesk, so that less can break between two versions of it.

The setting `image-updates = false` turns this off. You then only get the packages that come with hotdesk. It is only allowed in
your [global configuration](configuration/overview.md), because all projects use the same system. An image from
`HOTDESK_IMAGE` is never updated.

### Updating now

You do not have to wait for the daily check, for example after news about a security hole:

```sh
hotdesk update
```

This looks for updates of the system and of the installed [agents](agents/installing.md#download), shows the progress, and waits
until everything is done. If something fails, it says why and exits with an error. It leaves alone what you have fixed: an agent
with an exact version or from a Nix package, and the system if `image-updates` is off or `HOTDESK_IMAGE` is set. It says so in
that case. hotdesk itself is not updated, because it [comes from your flake](#new-versions-of-hotdesk).

### Rolling back an update

If something stops working after an update of the system, go back:

```sh
hotdesk update --rollback
```

New sessions then use the system from before the last update, if hotdesk still has it, which is usually the case for a day.
Otherwise, they use the one that came with hotdesk. The command says which one it is. If that does not help, run it again until
you are back at the system that came with hotdesk. Running sessions keep what they have.

The daily check would install the same update again. After a rollback, hotdesk therefore no longer updates the system by itself
until you run `hotdesk update` or install a version of hotdesk with a newer image. You get no security updates in the meantime,
so `hotdesk doctor` reminds you of that. After more than a week, each session also does so at its start. Another rollback during
that time does not start the week again.

This does not affect agents. To go back to an older agent, set its [version](agents/installing.md#download).

### Protection of the system

All later sessions use the updated system, so nothing that an agent did may end up in it:

- Each update starts from the image that hotdesk brings, and never from the disk of a session or from an earlier update.
- The VM for the update gets nothing from you: no project, no configuration, no caches, and no login. It can only connect to
  Debian's servers.
- That VM installs the updates on another disk than its own, so nothing that a running system leaves behind gets into the result.
- Debian signs its packages, and `apt` checks that before it installs them.
- hotdesk starts a copy of the new system once before it uses it. If that or a service in it fails, the previous system stays.

### If an update fails

Without an internet connection, or if an update fails for another reason, sessions start with the system that is there. hotdesk
tries again when you start a session, but at most once an hour. [`hotdesk doctor`](cli/doctor.md) shows the reason right after the
first failure.

A session only says something at its start if the last try failed and the last success was more than a week ago, or if updates
have been paused for more than a week by a [rollback](#rolling-back-an-update). So nothing warns you after a holiday, or if you
have turned off the updates.

An update that is interrupted leaves nothing behind that a session could use. If two hotdesks want to update at the same time, one
waits for the other. An update only starts with at least 5 GB of free disk space, because it needs a part of that for a while.

### Where it is stored

The updated systems are in the folder `systems/` of hotdesk's [cache](storage/overview.md#where-it-is-stored). Each image has a
folder of its own there, named `v1-` and a hash of the image's path, because updates of one image mean nothing for another one:

| File                 | Contents                                                                                                                                |
| -------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `state.json`         | Which system new sessions use, when to look again, why the last try failed, which updates do not fit, and since when updates are paused |
| `<number>/root.img`  | The disk with an updated system. A higher number is newer                                                                               |
| `<number>/info.json` | The date of the update, and the names of the package files that were installed since the image                                          |
| `project`            | The path of the image                                                                                                                   |
| `work/`              | Only exists during an update                                                                                                            |

[`hotdesk storage`](storage/cleanup.md#the-list) counts them among the system images, together with the prepared disk with
hotdesk's own image.

hotdesk compares the names of these package files to find out whether there is anything new. Sessions get a copy of the disk, so
you can delete the folder at any time. Sessions then use the system that came with hotdesk until the next check, which is due at
once.

## New versions of hotdesk

You update hotdesk like any other part of your flake, and then activate your configuration as usual:

```sh
nix flake update hotdesk
```

| Part                                     | Why it matters                                                                      |
| ---------------------------------------- | ----------------------------------------------------------------------------------- |
| Cloud Hypervisor and virtiofsd, on Linux | They separate the VM from your computer                                             |
| The VM's [kernel](vm/kernel.md)          | It is part of what keeps a website inside the browser, or a container inside Docker |
| Debian packages in the image             | hotdesk's own update starts from them                                               |
| Rust libraries                           | Some of them read data from the VM                                                  |

If an update causes a problem, go back to the previous version of your flake's lock file.

## Noticing an old version

`hotdesk doctor` warns about:

- running sessions with another system or kernel than a new session would get, whether hotdesk updated the system or you
  installed a new version (end them and start new ones)
- an update of the system that failed, and why
- security updates that [need a newer hotdesk](#limits)
- updates that are paused because you have [rolled back](#rolling-back-an-update) one
- a hotdesk that is older than 30 days

A session also says at its start if hotdesk is older than 60 days. hotdesk only compares dates for that, and sends nothing to
anyone. If it was built from files that are not committed, or with Cargo, it does not know its date. It then shows none, and never
counts as old.

`hotdesk --version` shows what you have, for example for a bug report:

```
$ hotdesk --version
hotdesk 0.3.0 (28 December 2026)
system of the VMs: 28 December 2026, security updates from 30 December 2026
```

It does not read your configuration, so it also works if there is a mistake in it. It therefore shows the last update even if
sessions do not use it, because `image-updates` is off. With `HOTDESK_IMAGE`, it shows the path of that image instead.

## What stays

[Dev shells](dev-shells/storing.md), caches, Docker images, Nix builds, and the state of agents do not depend on the system. They
stay as they are after an update.

## What hotdesk does not update

- **Agents** are [installed separately](agents/installing.md), and have their own updates.
- **Programs of a project**, including most browsers, come from its [dev shell](dev-shells/overview.md). Update the flake of the
  project for them. `hotdesk update` never changes a dev shell, but [`--refresh-dev-shell`](dev-shells/refreshing.md) does.
- **On a Mac**, macOS itself runs the VM. Install the updates from Apple.

## Limits

- An update is left out if it needs a newer library than hotdesk's image has, or the removal of another package. `hotdesk update`
  and `hotdesk doctor` name these packages. They only arrive with a new version of hotdesk.
- An updated system is also deleted if you do not use it for a day, because you use another version of hotdesk or your own image
  with `HOTDESK_IMAGE`. The next check installs the updates again.
- If a server of Debian has an old list of updates, an update can disappear again until the next check.
- An update that is interrupted every time is not reported.
- In a network that replaces the certificates of HTTPS connections, such as in some companies, updates fail, because the VM does not
  know your certificates.
- hotdesk only checks that the updated system and its services start, not that each program in it works.
- hotdesk's tests cannot cover an update that is made on your computer. Debian is careful with security updates, but a mistake
  there reaches you directly.
- Other bug fixes from Debian only arrive with a new version of hotdesk.
- Two computers with the same version of hotdesk can have slightly different packages.
- The kernel of the VMs is only updated with hotdesk itself. An old hotdesk therefore keeps an old kernel.
