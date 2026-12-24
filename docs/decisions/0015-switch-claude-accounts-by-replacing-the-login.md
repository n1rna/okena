---
id: 0015
title: Switch Claude accounts by replacing the login claude already uses
status: accepted
date: 2026-12-24
---

# 0015 — Switch Claude accounts by replacing the login claude already uses

## Context

A person with several Claude subscriptions wants to move to another one when a
usage limit is reached: by their own choice, on each machine, without signing in
again on every box, and with the stopped agents going on where they were.

Tests against Claude Code 2.1.358, with fake accounts and a fake API, showed
that a running `claude` picks up a replaced login by itself (from the
credentials file with its next request, from the macOS Keychain once its short
cache expires), and that a session stopped at the limit goes on when it is told
to. They also showed that it takes a lock directory, `.oauth_refresh.lock`,
around a renewal and waits when another process holds it.

A normal login has a refresh token that changes with each renewal, so one login
cannot live on two machines.

## Decision

We will replace the login in the place `claude` reads it from, under `claude`'s
own refresh lock, and keep the saved logins next to it. Accounts shared between
machines are long-lived `claude setup-token` tokens, which nothing renews;
normal logins stay on the machine they were made on. Every machine's daemon
switches its own login; the local daemon passes requests on to the others.

## Consequences

- Sessions keep their process, conversation, settings and MCP logins.
- All `claude` sessions of a machine that share a Claude directory move
  together; two accounts side by side need two directories or the AI proxy.
- A shared token is stored on every machine it is used on, and works until it
  expires or is revoked.
- Usage percentages may be missing for token accounts.
- We depend on undocumented details of Claude Code: where the login is, the
  lock's name and the wording of the limit message. A change in one of them
  must be followed here.

## Alternatives considered

- **Symlinked credentials file.** Does nothing on macOS, where the Keychain
  wins, and `claude` replacing the file on a renewal can break the link.
- **A `CLAUDE_CONFIG_DIR` per account.** Splits conversations, settings and MCP
  logins, and a running session cannot change directory, so every stopped agent
  would need a restart.
- **The AI proxy (ADR-0004).** Chooses accounts by itself, reaches only
  terminals opened after it was turned on, and has a pool per machine.
- **Copying normal logins between machines.** The first renewal signs the other
  machines out.
