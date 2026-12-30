# Logging

hotdesk keeps a log of what it does so you can see why something went wrong afterwards without having to reproduce it.
This matters most for background tasks—such as updating an agent—that have no terminal to report errors to.

Normal user-facing messages, such as why a session could not start, do not depend on logging; you always see them.

## Where logs are stored

Logs are stored under `~/.local/state/hotdesk/log/`, or in the [other folder](../storage/overview.md#other-folders) that
you have chosen for this:

- **One file per session**, named with its start time and session name, such as `2026-12-30T14-05-12-review.log`.
  Commands targeting that session, such as `hotdesk exec` and `hotdesk forward`, write to the same file. It also contains
  what happens before the VM starts, such as preparing a dev shell, so a session that fails to start has a file as well.
- **`background-2026-12-30.log`**, one file per day, for everything outside a session—such as background updates or
  short commands like `hotdesk doctor`—where a file per run would only create clutter.

Multiple processes can write to the same file. Each message is written as a single line in one write so entries do not
interleave, starting with the timestamp, level, and process ID. All times are in UTC, also those in file names. The first
line of a session names its project, whatever the level. Messages longer than 16 KB are truncated with a note,
since longer entries are hard to read and waste disk space.

hotdesk deletes log files 7 days after their last entry, except for sessions that are still running. It looks for them
whenever a session starts.

## Controlling verbosity

Two host environment variables control log verbosity—one for log files and one for the terminal:

| Variable             | Destination            | Default |
| -------------------- | ---------------------- | ------- |
| `HOTDESK_LOG`        | Log files (as above)   | `info`  |
| `HOTDESK_STDERR_LOG` | Your terminal (stderr) | `error` |

```sh
HOTDESK_LOG=debug hotdesk claude                    # record more detail in the log file
HOTDESK_STDERR_LOG=info hotdesk update              # print detail right away
HOTDESK_LOG=info,hotdesk_proxy=trace hotdesk claude # full detail for one component only
```

Each level includes everything above it:

| Level   | What it covers                                                                                   |
| ------- | ------------------------------------------------------------------------------------------------ |
| `off`   | Nothing. With `HOTDESK_LOG=off`, there are no files                                              |
| `error` | A bug in hotdesk that made a part of it crash (please report it). Only says where in the code    |
| `warn`  | Something failed, but hotdesk can continue without it, such as an update that failed to download |
| `info`  | Major steps—starting a VM, preparing a dev shell, saving a cache—and how long they took          |
| `debug` | Decisions behind those steps, such as why a cached dev shell was not reused                      |
| `trace` | Full detail, down to individual connections; can be very verbose                                 |

Both variables use `RUST_LOG` syntax: a default level, optionally followed by comma-separated `component=level`
overrides for individual hotdesk crates or dependencies. Every named component must include a level. hotdesk rejects
values it cannot parse so a typo like `debgu` does not go unnoticed. It does not notice a typo in the name of a
component, though.

## Terminal messages during a session

Messages sent to the terminal appear immediately, even while a full-screen program like Claude Code is running. This
can temporarily garble the display until the program redraws it. By default, only `error` messages go to the
terminal—bugs in hotdesk that are worth noticing right away.

In a [shell](shell.md), printing directly to the terminal is a simple way to watch what hotdesk does:

```sh
HOTDESK_STDERR_LOG=debug hotdesk shell
```

During an agent session, it is easier to raise `HOTDESK_LOG` and read the file in a second terminal.

## What is never logged

Logs are meant to be safe to attach to a bug report after a quick review. At any level, hotdesk never logs:

- secrets, logins, or environment variable values
- file, clipboard, or terminal contents (including your prompts)
- arguments passed to commands that you or an agent run in a VM, as they may contain passwords

If hotdesk fails before it starts the VM, the log says so, but not always why: the error in your terminal can quote a
line of your configuration, which may be a secret. What the VM of a session reports about a crash, a failed
setup, or data that it could not save is left out as well.

Logs do include project paths and names, environment variable and program names, and server addresses. Review them
before sharing.

## Protection from the VM

Only your host user can read host logs, and no VM can access them. Some entries contain VM-controlled text, such as file
names; hotdesk escapes this text so it cannot inject terminal control sequences or forge separate log lines.

To keep an agent from filling your disk by triggering excessive logging, each hotdesk process writes at most 10 MB per
file, ending with a line noting that further output was dropped.

## Limits

- An agent can use up the size limit of its session on purpose. What hotdesk logs after that is missing.
- If hotdesk cannot write to the log (for example, because the disk is full), it warns you once and continues without
  logging.
- If a VM crashes, its journal is lost, though hotdesk still prints the VM's [last diagnostic output](../vm/overview.md)
  when the session ends.
