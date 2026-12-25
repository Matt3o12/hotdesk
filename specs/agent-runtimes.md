# Agent runtimes

An agent runtime describes how to run one coding agent: its command, the state it needs,
how it logs in, and what it should know about its surroundings. The rest of hotdesk does
not depend on a particular agent. Claude Code is the first and the default.

## Every agent

- **State is mounted from the host**, so logins and session history survive.
- **It learns where it runs:** a disposable Linux VM with the project at its host path,
  even if that path looks like one on macOS.
- **Commits carry the user's identity**, and the user's global Git ignore rules apply, see
  [host-configuration](host-configuration.md#git).
- **Only chosen environment variables are passed in.**
- **Several variants of an agent** are possible through profiles, see
  [configuration](configuration.md#profiles).

## Claude Code

- **The host's configuration folder** appears at Claude's usual place in the VM. The
  profile decides which one it is. If it names none, the built-in `claude` uses the one in the environment of the
  host, and profiles of the user use Claude's default. Paths of the host that lead into it work too. It has to pass the same checks as other [mounted folders](vm-runtime.md#mounts), and
  must not be reached through a link that the VM could change. If it does not exist, it is created.
  A shell without a profile gets nothing of all this, see [cli](cli.md#shells-and-profiles).
- **Claude's own state next to the folder** is only copied, if neither names a folder. What Claude
  changes there is lost. If there is a login, the copy says that Claude's first
  questions were answered. Otherwise every VM would ask for the login again.
- **Whether to trust a project is only asked once.** If one is named, Claude itself keeps the answer
  there. The folder is shared, so an agent can write answers for any project into it,
  and Claude on the host uses them too. Otherwise, hotdesk remembers for later VMs that the user has
  agreed, and for all worktrees of the repository. It does so when Claude ends. Answers in a plain
  shell are lost.
- **Remembering this answer is a deliberate exception** to the rule that nothing a VM writes changes
  what the next one may do. The answer can be forged: by an agent, or by the project's dev shell, whose
  start-up hook runs before Claude in the same VM. This is accepted, because both have the same access
  to the project and the login anyway. An agent cannot give the answer for a repository that it cannot
  write to, and Claude on the host is not told and asks itself. hotdesk never trusts a project without
  any answer, because Claude would then run the hooks of a repository that nobody has looked at.
- **The user's settings apply in the VM too**, because most of them describe how Claude
  should behave. hotdesk only changes what does not fit: Claude's own command sandbox is off,
  since the VM replaces it, and commands that only exist on the host are left out. Rules for files in
  the home folder also apply to the paths of the host. The host's file is not modified. If something
  had to be adapted, changes to the settings in the VM are lost.
- **Limits are never dropped silently.** hotdesk says which settings it leaves out, which hooks
  it cannot check, and whether limits of the sandbox or of an organization do not apply. A hook that must not fail stays, even if it then
  blocks Claude. The settings of a project are left to Claude in the VM.
- **Files that are managed with Nix work.** Links into the host's Nix store lead to copies in the VM,
  and scripts among them use the VM's interpreters. Programs from the store do not work.
- **No other links are followed.** An agent can write to the folder, and could otherwise get a copy
  of any file into the next VM. The Nix store is the exception, so an agent can read everything in
  it. Every user of the host can as well, but it may hold private things. The number of copies is
  limited. hotdesk names the links that do not work. For the same reason, a script that the settings name is only copied from the store, and
  nothing that they name is run on the host.
- **The built-in `claude` passes on the host's variables for Claude**, except for those that contain paths of the host
  or describe a session of Claude in which hotdesk was started. A [profile](configuration.md#profiles) of the user
  only gets those that the configuration names. Credentials of cloud providers are not passed
  on either, and hotdesk says so if Claude is set up to use one. The [configuration](configuration.md#variables)
  can pass on any of them.
- **Logging in:** logins stored in the configuration folder and tokens in the environment
  work directly. A login stored in the macOS Keychain is not visible in the VM, so the
  user logs in there once. This login is stored in the configuration folder.
- **On Linux, the VM and the host share one login**, because Claude always keeps it in the configuration folder. An
  agent can read it, and also replace or delete it, so that Claude on the host uses another account or asks for the
  login again. Claude stores the logins of MCP servers in the same file, so an agent gets them too. If
  the `state` of a [profile](configuration.md#profiles) names another folder, or `CLAUDE_CONFIG_DIR` for the built-in
  `claude`, VMs have a login of their own there, and settings and sessions of their own as well.
- **Sessions can be resumed** from another VM or on the host, because project paths match.

Several sessions at once share this folder. If file locks do not work between VMs, they
could overwrite each other's state. The first versions accept this.

The folder is writable. An agent can read the profile's whole history and change what later
sessions load, on the host as well.

## Later

- Other agents
- Letting the host add credentials to requests, so that the VM never sees them
- **Images from the clipboard** (milestone of the same name): pasting text works, but pasting an image
  into Claude does not, because Claude in the VM cannot reach the host's clipboard. An agent must not
  be able to read the clipboard whenever it wants, since it may contain passwords. Only what the user
  pastes should reach the VM.
