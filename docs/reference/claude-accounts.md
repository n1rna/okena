# Claude accounts

Save several Claude logins and choose which one `claude` runs on, per machine.
Switching is always done by a person; okena never switches by itself. Why it
replaces the login instead of running separate installs or a proxy:
[ADR-0015](../decisions/0015-switch-claude-accounts-by-replacing-the-login.md).
To spread requests over accounts automatically, use the
[AI proxy](ai-proxy.md) instead.

## Use it

1. In a terminal, run `claude setup-token` and sign in to the account to add in
   the browser. It prints a token that lasts a year.
2. **Settings → Claude Accounts → Add Account**: enter a name, paste the token,
   click **Save**. It is saved on this machine and on every connected one.
3. When an account reaches its limit, click **Use** next to another one, under
   the machine to switch, or **Use Everywhere**.

With **Continue Stopped Agents** on (the default), the agents on that machine
that stopped at the usage limit are told to continue.

The same from a shell: `okena accounts ls | add | save | use | share | rm`
(`--help` for each). `okena ai accounts` is something else: the proxy's pool.

## Two kinds of account

| | Token | Login |
|---|---|---|
| Comes from | `claude setup-token` | `claude`'s own `/login` on that machine |
| Works on | every machine it is copied to | the machine it was made on |
| Renewed | no, add a new one after a year | by `claude` |
| Can do | run prompts (`user:inference`) | everything, usage percentages included |

A login cannot be copied: its refresh token changes with every renewal, so the
second machine to renew it would be signed out. `claude`'s current login is
saved automatically before a switch replaces it, or by hand with
`okena accounts save <name>`.

A machine connected later, or that was offline when a token was added, gets the
tokens with **Copy Tokens to All Machines** (`okena accounts share`).

## What a switch does

Code: `crates/okena-agent-usage/src/claude_login.rs`.

1. Takes `.oauth_refresh.lock` in the Claude directory, the lock `claude` holds
   while it renews its login, so the two never write at once.
2. Saves the login being replaced, with its latest tokens.
3. Replaces `claudeAiOauth` where `claude` keeps it: the Keychain on macOS,
   `.credentials.json` elsewhere. Other keys, such as MCP logins, stay.
4. Sets `oauthAccount` in `.claude.json`, or removes it for a token, whose owner
   is not known.

Running `claude` sessions follow without a restart: with their next request
where the login is a file, and within 35 seconds on macOS, where `claude`
caches the Keychain. Which account is in use is read from the live login, so a
`/login` made outside okena shows up too.

Not reached by a switch: terminals routed through the AI proxy, and a `claude`
started with `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` or
`CLAUDE_CODE_OAUTH_TOKEN`, which come before the login.

## Continuing stopped agents

The daemon (`crates/okena-daemon-core/src/claude_accounts.rs`) looks for
terminals whose `claude` shows the usage limit message at an empty prompt, waits
until `claude` sees the new login (1 second, or 35 on macOS), looks again, and
sends `continue`. A session that somebody picked up or is typing in is left
alone. The message is recognized by its English wording
(`okena_core::claude_accounts::stopped_at_limit`); if Claude Code changes it,
the switch still works and the agents need a `continue` by hand.

## Other machines

Clients talk to their local daemon, which asks each connected machine's daemon
with the same `claude_accounts` action. A token is sent only over TLS, to a
loopback address (an SSH tunnel) or to a Tailscale address; otherwise the
machine is skipped with a message. A machine with an older okena reports that it
needs an update.

## Files and secrets

Saved accounts are in `okena-accounts.json` in the Claude directory
(`~/.claude` by default), readable by the owner only, and shared by every okena
profile that uses that directory. The credentials in it are not encrypted, also
on macOS. No reply to a client contains a credential, and actions print them as
`<redacted>`. Anyone who can read the file can use the accounts: revoke a token
on claude.ai when a machine is lost.
