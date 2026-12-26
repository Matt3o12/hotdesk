# Agent runtimes

An agent runtime describes how to run one coding agent: its command, the state it needs, how it logs in, and what it
should know about its surroundings. Claude Code is the only one so far.

## Every agent

- **Its state is shared with the host**, so logins and the history of sessions survive.
- **It only gets chosen environment variables** of the host.
- **It learns where it runs**, what survives the session, and what the user can switch on. This is all that a
  [shell without a profile](cli.md#shells-and-profiles) gets of what is described here.
- **It can have several accounts**, through [profiles](configuration.md#profiles).

## Claude Code

### State

- **Claude uses a configuration folder of the host.** The [profile](configuration.md#profiles) decides which one. If it
  names none, the built-in `claude` follows `CLAUDE_CONFIG_DIR` of the host, and profiles of the user use `~/.claude`. A
  missing folder is created.
- **It has to pass the same checks as other [mounts](vm-runtime.md#mounts)**, and must not be reached through a link that
  the VM could change.
- **Sessions can be resumed** in another VM or on the host.
- **`~/.claude.json` is only copied**, so what Claude changes there is lost. It may contain keys. If the profile or
  `CLAUDE_CONFIG_DIR` names a folder, Claude keeps this file in there instead, and nothing is lost.
- **The folder is writable.** An agent can read the whole history in it and change what later sessions load, on the host
  as well. Several sessions at once may overwrite each other's state, which is accepted for now.

### Login

- **Logins in the folder and tokens in the environment work directly.** A login in the macOS Keychain is not visible in the
  VM, so the user logs in there once. Later VMs find that login in the folder.
- **On Linux, the VM and the host share one login**, because Claude always keeps it in the folder. An agent can read it,
  and also replace or delete it, so that Claude on the host uses another account or asks for the login again. The same
  goes for the logins of MCP servers. A folder of its own for VMs avoids this, but then settings and sessions are separate
  as well.
- **The built-in `claude` gets the host's variables for Claude**, except for those that contain paths of the host or
  describe a session of Claude in which hotdesk was started. Profiles of the user only get what the
  [configuration](configuration.md#variables) names.
- **Credentials of cloud providers are only passed on if the configuration names them.** hotdesk says so if Claude is set
  up to use one, and also if the address of Claude's API means the computer itself, which is the VM in there.

### Settings

- **The user's settings apply in the VM too**, because most of them describe how Claude should behave. hotdesk only changes
  what does not fit: Claude's own command sandbox is off, since the VM replaces it, and commands and variables that only
  make sense on the host are left out. Rules for files in the home folder also apply to the paths of the host.
- **Git uses no pager**, because nobody can scroll in one for Claude.
- **The host's file is not modified.** If something had to be adapted, changes to the settings in the VM are lost.
- **Limits are never dropped silently.** hotdesk says which settings it leaves out, which hooks it cannot check, and whether
  limits of the sandbox or of an organization do not apply. A hook that must not fail stays, even if it then blocks Claude.
- **Nothing that the settings name is run on the host**, because an agent can change them.
- **Settings of a project, plugins and MCP servers are not checked.** An MCP server that needs a program of the host does
  not start in the VM, and hotdesk does not mention it.

### Links in the folder

- **Files that are managed with Nix work**, because the VM gets copies of what links into the Nix store lead to. Scripts
  work if the VM has their interpreter, other programs do not.
- **Nothing else outside of the folder is copied.** An agent can create links, and could otherwise get any file of the user
  into the next VM. hotdesk names the links that do not work.
- **An agent can therefore read everything in the Nix store**, up to a limit for each start. Every user of the host can as
  well, but it may hold private things.

### Trust in a project

Claude asks whether the user trusts a project before it uses the project's hooks. **hotdesk never trusts one without any
answer**, because nobody may have looked at them. But the user is only asked once:

- **If the profile or `CLAUDE_CONFIG_DIR` names a folder, Claude keeps the answer there.** An agent can write answers for
  any project into it, and Claude on the host uses them too.
- **Otherwise, hotdesk remembers the answer** for later VMs and all worktrees of the repository, when Claude ends. Answers
  in a shell are lost. Claude on the host is not told and asks itself.

**This is a deliberate exception** to the rule that nothing a VM writes changes what the next one may do. An agent can forge
the answer, and so can the project's dev shell, which runs before Claude in the same VM. This is accepted, because both have
the same access to the project and the login anyway. What hotdesk remembers can only be forged for a repository that they
can write to.

## Later

- Other agents
- Letting the [proxy](networking.md#logins) add Claude's login to requests, so that the VM never sees it
- **Images from the clipboard:** pasting text works, but pasting an image into Claude does not. The clipboard may contain
  passwords, so the VM must never be able to ask for it by itself. Only a key press of the user on the host would make one
  image available to the VM, for a few seconds, and never text.
