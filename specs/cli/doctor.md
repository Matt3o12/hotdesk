# Doctor

`hotdesk doctor` finds out what is wrong with the computer or the configuration. It does the checks of a start
without starting a VM, and shows all results at once instead of stopping at the first problem.

It checks a session in the current folder, with every enabled profile. Options such as `--docker` have the
same effect as for a session. Outside of a project, it checks everything that does not depend on one.

It changes nothing, asks nothing and shows no secrets.

## Results

A **problem** prevents a session, and only problems make the command fail. A **warning** is something that a
session only mentions or ignores. Everything else is a **hint**.

What the user has chosen is not a problem, such as a profile that is not allowed in the current folder.
Neither is a computer that cannot run an [extension](../extensions/overview.md), unless the configuration
requires it.

## What it checks in addition

Some things do not prevent a start but make a session useless or need attention:

- too little disk space
- a server for the agent's API that cannot be reached. hotdesk only connects to the server that the profile
  uses and sends nothing. It does not check the servers of cloud providers
- profiles without a login. hotdesk cannot tell whether a login still works, and never looks into the macOS
  Keychain
- sessions that do not answer, and what is left of those that have crashed
- ports in the configuration that are taken, and [names](../networking/forwarding/browser-names.md) that do
  not lead to their session
- [caches](../storage/cleanup.md) and [answers](../configuration/project-groups.md#changing-an-answer) for
  projects that no longer exist

## Limits

Some problems only appear while a VM or a dev shell is prepared. A mistake can also hide others, for example
if a file cannot be read at all. What it shows is right, but may not be everything.

## Checking a file

```sh
hotdesk doctor --config config.toml
```

This only checks what is in the file. It is always read as a
[global file](../configuration/overview.md#global-file). A project file can be checked too, but hotdesk does
not notice if it contains profiles or project groups, which are not possible there. The result does not depend
on the computer, so a configuration can be checked where it is built, also for another computer. It does not
matter whether the files and folders in it exist.
