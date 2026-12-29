# Running commands in a session

`hotdesk exec` opens another shell in the VM of a running session. This lets you look around while an agent
works, or run a server next to it. [`hotdesk shell`](shell.md) starts a new VM instead.

```sh
hotdesk exec                    # open a shell in the session of this project
hotdesk exec make test          # run a single command
hotdesk exec --vm fix-login     # choose a session by its name
```

Without `--vm`, hotdesk uses the session of the current project and asks if there are several.
[`hotdesk list`](sessions.md) shows the names.

Options for hotdesk come before the command, and everything from the command on is passed on unchanged. So
`hotdesk exec --vm fix-login make test` runs `make test` in the session `fix-login`, while
`hotdesk exec make test --vm fix-login` passes `--vm fix-login` to `make`.

## Environment

The command starts in the current folder if it belongs to the project of the session, and otherwise in the main
folder of that project. A separate Git repository inside the project counts as a project of its own. It has the
same [dev shell](../dev-shells/overview.md) as the session.

It also has the [variables](../host-configuration/variables.md) that the session started with, except those of
the agent, such as its API token. This prevents using an account by accident. It is not a protection: the
command runs in the same VM and can read the login that is stored there.

The terminal, pipes, and the exit status work [as in any other session](../vm/terminal.md), except that
pasting images and files with Ctrl+V is not possible. Programs such as
`git commit` can open [your editor](../vm/editor.md#in-hotdesk-exec).

## When it ends

Leaving the shell does not affect the session. You can open several at the same time. If there are so many that
the session could not work properly any more, hotdesk refuses further ones.

The VM belongs to the program that the session started with. When that program exits, the session
[ends](../vm/ending.md) and closes every other shell, which then says so. hotdesk does not wait for commands
that still run there.

If the session is still starting, `hotdesk exec` waits until its VM is ready. While the dev shell or the agent
is still being prepared, there is no session to join yet, and `hotdesk exec` says so. A session that is already
ending does not accept new commands.

## Who can use it

Only the host user who started the session can run commands in it. No VM can use this to reach another one.

## Later

- Pasting images and files
- Keeping the VM until the last shell is closed
