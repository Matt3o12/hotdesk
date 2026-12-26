# Trust in a project

Projects can define hooks that Claude runs automatically, so Claude asks whether you trust a project before
running them. hotdesk never answers this prompt on your behalf, but persists your answer so you do not have to
confirm again in every new VM.

When a profile sets `state` or `CLAUDE_CONFIG_DIR` is set, Claude stores the answer directly in its
[configuration folder](overview.md), and Claude on the host shares it.

Otherwise, hotdesk records your answer when Claude exits and applies it to all worktrees of the repository. An
answer given inside a [`hotdesk shell`](../../cli/shell.md) is not saved, and Claude on the host will still
prompt.

## An exception for the agent

Normally, nothing a VM writes may expand what the next VM is allowed to do. Project trust is a deliberate
exception, because an agent (or the project's dev shell, which runs in the same VM) can forge the trust record.

This trade-off is accepted because both already have access to the project and the agent's login. Answers stored
by hotdesk can only be forged for repositories the session can write to; answers stored in Claude's own
configuration folder can be forged for any project.
