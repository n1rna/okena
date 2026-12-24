---
id: 0015
title: Share Claude accounts between machines as long-lived tokens in each AI proxy
status: accepted
date: 2026-12-24
---

# 0015 — Share Claude accounts between machines as long-lived tokens in each AI proxy

## Context

A person with several Claude subscriptions wants to use them on every machine
okena runs on, without signing in on each one, to choose the account by hand,
and to have the agents that stopped at a usage limit go on.

The AI proxy ([ADR-0004](0004-ai-proxy-process.md)) already has a pool of
accounts per machine and moves to the next one at a limit. Its accounts are
normal logins: their refresh token changes with each renewal, so one login
cannot live on two machines, and each machine needed its own sign-in.

## Decision

We will share accounts as long-lived tokens, the ones `claude setup-token`
makes, which nothing renews. The local daemon lets `claude` do the sign-in in
the browser, and copies the token to the proxy of every connected machine. Each
proxy keeps choosing and serving by itself. There is one list of accounts per
machine, the proxy's.

## Consequences

- One sign-in serves every machine, and a machine goes on without the one the
  sign-in was made on.
- A machine where nobody signed in to `claude` can run it.
- A token is stored on every machine it is copied to, and works there until it
  ends after a year or is revoked.
- Such a token may not read the usage endpoint: its usage is known from
  responses only, and its plan not at all.
- Only terminals opened with the proxy on are reached.
- We depend on what `claude setup-token` prints, and on the wording of the
  limit message. Without them, a token can be pasted and an agent told by hand.

## Alternatives considered

- **Replacing the login `claude` itself uses.** It works, also for terminals
  outside the proxy, but it was a second list of accounts next to the proxy's,
  took up to 35 seconds on macOS, and depended on where and how `claude` stores
  and locks its login.
- **Copying normal logins.** The first renewal signs the other machines out.
- **One proxy for all machines.** Every machine would stop with the one that
  runs it, and prompts would go through it.
- **A `CLAUDE_CONFIG_DIR` per account.** Splits conversations and settings, and
  a running session cannot change directory.
