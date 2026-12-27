# Trust in a project

Projects can define hooks and MCP servers that Antigravity runs automatically, so it asks whether you trust a
project before enabling them. hotdesk never answers this prompt on your behalf.

Antigravity's documentation says that it stores the answer in its [settings](settings.md). They outlive the VM,
and the project has the same path there as on the host. So the answer should also count in later VMs and on the
host, but this is [not tested yet](overview.md#not-tested-yet). If the settings file is
[managed by Nix](settings.md#files-from-the-nix-store), the answer is not kept. Another worktree of the same
repository lives at a different path, so Antigravity may prompt again for it.

## An exception for the agent

Because the agent can write to the settings file, it can forge a trust entry for any project. This is the same
[deliberate exception](../claude/trust.md#an-exception-for-the-agent) as for Claude. When sharing the host's
state folder, a forged entry also applies to Antigravity on the host, letting it run a project's hooks without
prompting. A profile with its own [`state` folder](overview.md#limits) avoids this.
