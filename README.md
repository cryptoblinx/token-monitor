# token-monitor

A read-only console screen for Windows that shows **where your Claude Code tokens go and what they
cost**, live, while you work.

Claude Code writes every message's token usage into local transcripts. token-monitor reads them and
answers, in numbers:

- which sessions are using tokens right now, and how fast (tokens and dollars per minute);
- what each session, **job** and **phase of a job** cost, so you can say "this video cost X, the
  second sketch cost Y";
- what kinds of work cost the most (by purpose, from keyword rules you can edit);
- which model eats the most;
- about how much of the week's allowance is gone (an estimate, see below);
- optionally, this month's Console API spend per model.

It is read-only. It never changes anything and never touches the app's own credentials. The binary is
about 0.8 MB, uses about 20 MB of RAM at rest, opens no ports and sends nothing anywhere.

## Download

Grab `token-monitor.exe` from the [latest release](https://github.com/cryptoblinx/token-monitor/releases/latest)
(Windows x64, SHA-256 attached), or build it yourself as shown below.

## Sample screen

This is rendered from synthetic transcripts (not real usage). The **By job** tab folds a session's
renames into phases: the second session was titled `Video: product demo · sketch 1` and later
renamed `Video: product demo · sketch 2`.

```text
 Claude spend   what each thing costs, at API prices                        21:25
 Subscription, this week  not calibrated (use --calibrate with the % you see in the app)   resets in 3 h 34 min
 Today $5.29 (458 k)   Week $5.29 (458 k)   30 days $5.29 (458 k)
 Console API: admin key missing (variable ANTHROPIC_ADMIN_KEY)
  Sessions  [By job]  By purpose   Models   API    window: Week
   Job                                            Tokens    Cache       Cost
 ● Fix the invoice rounding bug                    216 k    8.1 M      $3.24
 ● Video: product demo                             122 k    3.6 M      $1.60
      sketch 1                                      74 k    1.9 M      $0.90
      sketch 2                                      48 k    1.7 M      $0.70
   Write the migration guide                       101 k    990 k      $0.45
   Research competitor pricing                      18 k    200 k      $0.01
```

## Costs are API-equivalent

Cost is tokens times the public price table in [`src/usage.rs`](src/usage.rs) (fast mode counts
double, Haiku 5.5 has a tier above 100k prompt tokens). On a subscription that is **not money you
paid**; it is a common unit to compare kinds of work. A model that is missing from the table counts
its tokens with cost 0 and is flagged, so nothing is guessed.

## Jobs and phases

Name your sessions `Job name · phase` (a space, a middle dot, a space). Every message is credited to
the title the session had **when it was written**, so renaming at each stage splits the cost per
stage. Sessions with the same job name fold together. No title convention, no breakdown.

## Build

You need Rust (edition 2024, so a recent stable toolchain) on Windows.

```powershell
cargo build --release
```

The executable is `target\release\token-monitor.exe`. Copy it anywhere. Its state (a cache so the
next start is instant, `plan.json`, an optional `categories.json`) lives in `..\var\token-monitor`
next to the folder holding the exe, or in the folder named by `TOKEN_MONITOR_HOME`.

## Usage

```text
token-monitor [--lang en|es] [--days N] [--reset-at TIME]
              [--once | --frame [--tab T] [--window W] | --calibrate PCT]
```

| Option | What it does |
|---|---|
| (none) | Live screen. Reads new transcript bytes every few seconds. |
| `--lang en\|es` | Screen language, English (default) or Spanish. |
| `--days N` | Days of history to read (default 30). The first run takes a minute or two; the cache makes later starts instant. |
| `--once` | Prints one snapshot as JSON and exits. |
| `--frame` | Prints the screen as plain text and exits. With `--tab sessions\|jobs\|purposes\|models\|api` and `--window today\|week\|30d`. |
| `--calibrate PCT` | Tell it the weekly percentage the Claude app shows right now; it learns how many API-priced dollars make 100 %. |
| `--reset-at TIME` | The moment your weekly allowance resets, ISO 8601 with a zone, e.g. `2026-12-25T13:00:00Z`. |

Keys in the live screen: ←/→ or Tab change tab, `t` / `w` / `m` pick today, week or 30 days, ↑/↓ and
PageUp/PageDown scroll, `r` refreshes, `q`, Esc or Ctrl+C quit. The terminal is restored on quit,
on error and on panic. For the lowest footprint run it in the classic console host
(`conhost.exe token-monitor.exe`) instead of Windows Terminal.

## The weekly percentage is an estimate

The real percentage is not readable from outside the app, and the only network source would need the
app's OAuth token, which this tool deliberately does not touch. So you calibrate once
(`--calibrate 40` while the app shows 40 %) and the week's cost gives an estimate, drawn with `≈`.
The plan's per-model weights are not public, so the estimate drifts when your model mix changes.
Set the reset moment with `--reset-at` so "resets in" and the week window are right.

## Console API spend (optional)

If you pay for the API through an organization, set an **Admin API key** in the environment variable
`ANTHROPIC_ADMIN_KEY` and the **API** tab shows this month's spend per model from the Cost Report.
The key is handed to `curl` through its stdin config, never on a command line, in a file or in
output. Admin keys exist only for organizations; without one the tab says so.

## How it reads data

- **Transcripts**: `~/.claude/projects/*/<session>.jsonl` and their `subagents` folders. Files are
  read incrementally from byte offsets and deduplicated by message id (resumed sessions copy their
  history).
- **Titles**: the desktop app's local session records, for three fields only (`title`,
  `scheduledTaskId`, `cliSessionId`), falling back to the transcript's own title.
- **Purposes**: keyword rules in [`etc/categories.json`](etc/categories.json), built in. To change
  them, copy the file to `var/token-monitor/categories.json` (see Build); no rebuild needed.

See [docs/design.md](docs/design.md) for the reasoning behind the numbers.

## Privacy

- It reads only your local Claude Code transcripts and session records.
- Nothing leaves the machine except the optional Console API request.
- Session titles appear on the screen. Keep that in mind before sharing a screenshot.

## Known limits

- Windows only for now (paths and the desktop app's records).
- No drill-down inside a session; per-job cost depends on the title convention above.
- The weekly percentage is an estimate; the Fable-only limit is not tracked.
- It measures Claude tokens only, not other paid tools.

## Development

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## License

MIT. See [LICENSE](LICENSE).
