# Login

Inside the VM, Antigravity authenticates using a Google account or a Gemini API key.

## Google account

On the host, Antigravity normally stores its login in the system keyring on both macOS and Linux, which the VM
cannot access. Log in once inside a VM: Antigravity prints a URL, you open it in your host browser, and you paste
the resulting code back into the terminal.

Because the VM has no keyring, Antigravity stores these credentials as a file in its [state folder](overview.md),
where later sessions look for them. A login in the host's keyring is separate from this file. A Linux host
without a keyring uses the same file as the VM, so logging out on one side also logs out the other.

An agent can read the credentials stored in the state folder. Because the Google OAuth login also grants Google
Cloud access, its scope may be broader than you expect; use a separate Google account to limit exposure. Keeping
the login on the host is [a future idea](../../networking/secrets.md#later).

Give each account its own [profile with a `state` folder](../../configuration/profiles.md#separate-accounts).

## Gemini API key

Antigravity only uses an API key when configured to do so in its settings, reading it from `GEMINI_API_KEY`;
setting the variable alone has no effect. If the settings require a key and none is available to the session,
hotdesk fails with an error before starting the VM, since Antigravity would otherwise exit immediately. A
[shell](../../cli/shell.md) with the profile still starts. So does a session with a
[dev shell](../../dev-shells/overview.md), because that could set the key: hotdesk then only shows a notice.

In the opposite case, when hotdesk's configuration sets a key that the settings do not use, hotdesk warns that
Antigravity will ignore it. This easily happens with a new `state` folder, which has no settings yet. To use the
key, add this to `antigravity-cli/settings.json` in the state folder:

```json
{ "modelProvider": "gemini" }
```

Antigravity silently ignores a settings file that contains comments, and then does not use the key either.

## Variables

The built-in `antigravity` profile forwards Antigravity's own environment variables from the host, including the
API key and API URL, while omitting variables that contain host paths or describe an outer session. Custom
profiles only receive [variables](../../host-configuration/variables.md) explicitly listed in the configuration,
and wildcards do not match Antigravity's variables.

Google Cloud credentials are never forwarded automatically. If Antigravity is configured to use them, hotdesk
instructs you to pass the required file and variables in the configuration. hotdesk also warns if the API URL
points to localhost, since inside the VM localhost refers to the VM itself.

Each agent only receives [its own variables](../../host-configuration/variables.md#variables-of-agents):
Claude sessions never receive Gemini keys, and Antigravity sessions never receive Anthropic tokens.
