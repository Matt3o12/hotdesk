# Logging

hotdesk keeps a log of what it does so you can see why something went wrong afterwards without having to reproduce it.
This matters most for background tasks—such as updating an agent—that have no terminal to report errors to.

Normal user-facing messages, such as why a session could not start, do not depend on logging; you always see them.

## Reading logs

```sh
hotdesk log                    # the current project's session
hotdesk log --vm review        # choose a session by name
hotdesk log --background       # work outside a session (such as background updates)
hotdesk log --all              # all retained host logs (sessions and background work)
hotdesk log -f                 # keep showing new messages (--follow)
hotdesk log -n 50              # show only the last 50 lines (--lines)
hotdesk log list               # list running sessions and their log files
hotdesk log list --all         # also include ended sessions and background logs
```

Without `--vm`, `--background`, or `--all`, hotdesk selects the running session of the current project, prompting you
to choose if several are running. If none is running, it shows the most recently ended session for the project. If the
project has no logs, hotdesk reports an error and points you to `hotdesk log list --all`.

With `--vm`, hotdesk prefers a running session with that name and otherwise shows the most recently ended one. `--vm`,
`--background`, and `--all` are mutually exclusive.

`hotdesk log list` shows running sessions and the paths to their log files. Passing `--all` also includes ended
sessions and background logs, so you can open older files directly or attach one to a bug report.

In a terminal, the log opens in your pager (`PAGER`, falling back to `less`). When output is redirected to a file or
another program, or when using `-f`/`--follow`, hotdesk prints directly. Combining `-f` with `-n`/`--lines` limits how
many existing lines are shown before streaming new ones (`-n 0` shows only new messages). For a single session, `-f`
stops when the session ends. A session counts as running once its VM starts; while hotdesk is still preparing it, its
log is shown like that of an ended session, so `-f` does not wait.

### Messages from the VM

The VM has its own system log, the systemd journal—which shows, for example, why Docker failed to start. Because a
problem often spans both sides, `hotdesk log` interleaves hotdesk's messages and the VM's journal chronologically for a
running session, with each line tagged by source. To view only one side:

```sh
hotdesk log --host      # only hotdesk's log on the host
hotdesk log --journal   # only the VM's systemd journal
```

`--host` and `--journal` are mutually exclusive. `--journal` fails if the session has ended.

The journal is discarded with the VM, so an ended session only has hotdesk's host log. hotdesk never stores the journal
on your computer because it can contain secrets—for example, `sudo` logs every command along with all of its arguments.

If the VM does not answer within a few seconds, for example because it hangs or is still booting, hotdesk says so and
shows only its own log. It also says so if the journal ends early during `-f`.

`--all` omits VM journals so messages from multiple VMs do not drown out hotdesk's own log. Each line starts with the
name of its session instead, or with `background`.

## Where logs are stored

Logs are stored under `~/.local/state/hotdesk/log/`, or in the [other folder](../storage/overview.md#other-folders) that
you have chosen for this:

- **One file per session**, named with its start time and session name, such as `2026-12-30T14-05-12-review.log`.
  Commands targeting that session, such as `hotdesk exec` and `hotdesk forward`, write to the same file. It also
  contains what happens before the VM starts, such as preparing a dev shell, so a session that fails to start has a file
  as well.
- **`background-2026-12-30.log`**, one file per day, for everything outside a session—such as background updates or
  short commands like `hotdesk doctor`—where a file per run would only create clutter.

Multiple processes can write to the same file. Each message is written as a single line in one write so entries do not
interleave, starting with the timestamp, level, and process ID. All times are in UTC, also those in file names. The
first line of a session names its project, whatever the level, so that `hotdesk log` can find it again. Messages longer
than 16 KB are truncated with a note, since longer entries are hard to read and waste disk space.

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

During an agent session, it is easier to raise `HOTDESK_LOG` and run `hotdesk log -f` in a second terminal.

## hotdesk's programs in the VM

hotdesk's own programs inside the VM—such as those for pasting and the [editor](../vm/editor.md)—log `info` and above
to the systemd journal. Errors also go to standard error, never standard output, because other programs read stdout. To
see more detail from one of them, set `HOTDESK_STDERR_LOG` inside the VM:

```sh
HOTDESK_STDERR_LOG=debug git commit   # why did my editor not open?
```

Here, a value that hotdesk cannot parse only causes a message, and the program continues with the default: opening your
file is more important than the log.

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
names; hotdesk escapes this text so it cannot inject terminal control sequences or forge separate log lines. The same
escaping applies when hotdesk displays a VM's journal, though an agent inside the VM can still write arbitrary entries
to or delete its own journal.

To keep an agent from filling your disk by triggering excessive logging, each hotdesk process writes at most 10 MB per
file, ending with a line noting that further output was dropped.

## Limits

- An agent can use up the size limit of its session on purpose. What hotdesk logs after that is missing.
- If hotdesk cannot write to the log (for example, because the disk is full), it warns you once and continues without
  logging.
- What the VM logs in the last half second before its session ends may be missing with `-f`, because the journal passes on
  new messages with a short delay, and does not get more time at the end.
- If a VM crashes, its journal is lost, though hotdesk still prints the VM's [last diagnostic output](../vm/overview.md)
  when the session ends.
