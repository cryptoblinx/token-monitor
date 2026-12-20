# Design notes

token-monitor is a small, read-only console tool. These notes record the decisions and the facts
behind its numbers.

## Goals

- Answer: which Claude Code sessions are using tokens right now, what did each cost, what do
  different kinds of work cost, and how much of the week is gone.
- Be light: one small executable, about 20 MB of RAM, about half a percent of one core at rest,
  no ports.
- Never change anything on the machine and never touch the app's own credentials.

## Where the numbers come from

1. **Claude Code transcripts**, `~/.claude/projects/*/<session>.jsonl` and
   `<session>/subagents/*.jsonl`. Every assistant line carries `usage` (input, output, cache read,
   cache write 5 min / 1 h, `speed`) and the model. They are read incrementally from byte offsets,
   never rescanned, and only files modified in the last `--days` are considered. Subagent tokens
   count for the parent session (their lines carry the parent `sessionId`).
2. **Duplicates.** One message appears on several lines (one per content block) with identical
   usage, and resumed sessions copy their history into a new file. Totals are therefore
   deduplicated by message id, globally, with files read oldest first so the original session keeps
   the message.
3. **Titles.** The desktop app's session records
   (`%LOCALAPPDATA%\Claude-Data\claude_*\claude-code-sessions\...\local_*.json`) are read for three
   fields only: `title`, `scheduledTaskId`, `cliSessionId`. Without the app the title falls back to
   the transcript's `custom-title` line, then to the folder name.
4. **Cost** = tokens × the public price table in `src/usage.rs` (USD per million tokens, copied from
   the pricing page). Fast mode counts double, Haiku 5.5 has a tier above 100k prompt tokens, and a
   model that is not in the table counts its tokens with cost 0 and is flagged. On a subscription
   this is the **API-equivalent cost**, not money paid; it is the common unit for comparing kinds of
   work.
5. **Subscription week %** is an **estimate** (shown with `≈`). The real percentage is not readable
   from outside the app: no local file has it, and the only network source would need the app's
   OAuth token, which this tool deliberately does not touch. You calibrate once with the percentage
   the app shows (`--calibrate 40` works out how many API-priced dollars make 100 %), and repeat now
   and then. The plan's per-model weights are not public, so the estimate drifts when your model mix
   changes.
6. **Console API spend.** `GET /v1/organizations/cost_report` of the Admin API (amounts in cents,
   grouped by description). It needs an Admin API key in `ANTHROPIC_ADMIN_KEY`; such keys exist only
   for organizations. The key is given to `curl` through its stdin config (`curl --config -`), never
   on a command line, in a file or in output. Refreshed every 5 minutes.

## Jobs and phases

A session title of the form `Video: product demo · sketch 2` means job `Video: product demo`,
phase `sketch 2` (the separator is a space, a middle dot, a space). Every message is credited to the
title the session had **when it was written**: the transcript repeats its `custom-title` line, and
a rename writes a new one. Renaming a session at each stage therefore splits its cost per stage.
Sessions with the same job name fold together (`×2`); messages written before the first title count
under it; a job with only one unnamed phase shows no sub-lines. Nothing is guessed: no title
convention, no breakdown.

## Structure

- `view.rs` builds the screen as plain data and is tested as text; `tui.rs` only draws (crossterm)
  and restores the terminal on quit, error and panic.
- `source.rs` runs in a background thread: it scans, keeps the totals and sends snapshots to the
  screen, which never waits for a file.
- Totals are stored per UTC hour × model per session (and per hour × phase), so *today*, *week* and
  *30 days* are just hour ranges.
- The first run reads 30 days with a progress line (about a minute and a half cold, a few seconds
  warm); later runs load `cache.json` and start almost instantly. Steady state: files with news in
  the last 10 minutes are checked every 3 s, the rest every 30 s, the folder tree every 9 s.

## Verification

- Today's totals were checked against an independent recomputation (message count, fresh tokens
  and cache-read tokens matched exactly).
- A deliberate break of one price made the worked-example test fail, then was restored.
- The unit tests run the real parsing, store, scan, cache and layout code on synthetic transcripts;
  a separate script drives the real executable in a hidden console.
