# Agent runtimes

An agent runtime describes how to run one coding agent: its command, the state it needs,
how it logs in, and what it should know about its surroundings. The rest of hotdesk does
not depend on a particular agent. Claude Code is the first and the default.

## Every agent

- **State is mounted from the host**, so logins and session history survive.
- **It learns where it runs:** a disposable Linux VM with the project at its host path,
  even if that path looks like one on macOS.
- **Commits carry the user's identity**, as Git on the host resolves it for this project.
  If the host has none, commits fail instead of using an invented one.
- **The user's global Git ignore rules apply**, so that an agent does not commit files that
  Git hides on the host.
- **Only chosen environment variables are passed in.**
- **Several variants of an agent** are possible through profiles, see
  [configuration](configuration.md#profiles).

## Claude Code

- **The host's configuration folder** appears at Claude's usual place in the VM. The
  environment decides which one it is, and later the profile.
- **The user's settings apply in the VM too**, because most of them describe how Claude
  should behave. hotdesk only changes what does not fit: Claude's own command sandbox is off,
  since the VM replaces it, and commands that only exist on the host are left out. The host's
  file is not modified.
- **Logging in:** logins stored in the configuration folder and tokens in the environment
  work directly. A login stored in the macOS Keychain is not visible in the VM, so the
  user logs in there once.
- **Sessions can be resumed** from another VM or on the host, because project paths match.

Several sessions at once share this folder. If file locks do not work between VMs, they
could overwrite each other's state. The first versions accept this.

The folder is writable. An agent can read the profile's whole history and change what later
sessions load, on the host as well.

## Later

- Other agents
- Letting the host add credentials to requests, so that the VM never sees them
