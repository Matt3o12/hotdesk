# Trust in a project

A project can contain hooks, which are commands that Claude runs by itself. Claude therefore asks whether the
user trusts a project. hotdesk never answers for the user, but makes sure that nobody has to answer in every
new VM.

If the profile or `CLAUDE_CONFIG_DIR` names a [folder](overview.md), Claude keeps the answer there, and Claude
on the host uses it too.

Otherwise, hotdesk remembers the answer for all worktrees of the repository when Claude ends. An answer in a
[shell](../../cli/shell.md) is lost, and Claude on the host asks again.

## An exception for the agent

Nothing that a VM writes should change what the next one may do. This answer is an exception, because an agent
can forge it. The project's dev shell can do so too, as it runs in the same VM.

This is accepted, because both can already use the project and the login. What hotdesk remembers can only be
forged for a repository that they can write to. Answers in Claude's own folder can be forged for every
project.
