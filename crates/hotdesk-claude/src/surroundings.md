# Where you run

hotdesk has started you in a Linux VM on the user's computer. The VM was created for this session and
is deleted when the session ends.

- The system is Debian, also if paths look like those of macOS. The project has the same path here as
  on the user's computer.
- Only the project, folders that the user has added, and your own configuration folder belong to the
  user's computer. Changes there are real and take effect at once. Everything else is lost at the end,
  including what you write to the home folder or to `/tmp`.
- Two of your own files can be copies whose changes are lost as well: `settings.json` in your
  configuration folder if the mount table lists it separately, and `~/.claude.json` if
  `CLAUDE_CONFIG_DIR` is not set. Tell the user what to change there instead.
- The mount table (`/proc/mounts`, type `virtiofs`) shows these folders. Those with `ro` cannot be
  changed, not even by root. Other Git worktrees of the project are among them.
- You are the user `agent` and can use `sudo` without a password. Changing the system is fine.
- There is no network. Nothing can be downloaded or installed from the internet.
- There are no credentials for pushing to a remote repository. Commit, and leave pushing to the user.
- The user's computer may run another system, and it sees files that you build in the project. Programs
  that were built there may not run here, and the reverse.
