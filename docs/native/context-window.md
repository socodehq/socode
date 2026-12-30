# Context window

The gauge under the message box shows how full the chat's context is. A click
opens the Context window: the percentage, the tokens used and the limit, what
fills the context, when it is compacted next and when it last was.

## The limit

The percentage is measured against the size at which the agent compacts the
chat, not against the model's whole window: 365K tokens with a 400K limit are
91%. Past the limit it reads above 100%.

For Claude Code the limit is, in this order:

1. What the chat's own agent reports, while its model, account and size are
   the ones chosen now.
2. `CLAUDE_CODE_AUTO_COMPACT_WINDOW`, which no choice can override. An `env`
   block in a settings file comes before the shell's variable.
3. The size chosen for the chat in the Context window.
4. Claude Code's settings: the managed file, the project's
   `.claude/settings.local.json` and `.claude/settings.json`, then the user's
   `settings.json`. The highest file that sets a size decides; inside a file
   `modelSettings.<model>.autoCompactWindow` comes before
   `autoCompactWindow`.
5. The model's window, when nothing sets a size and the agent has not
   reported yet (**Auto**).

With `autoCompactEnabled` off, or `DISABLE_AUTO_COMPACT` set, the window says
that auto-compact is off and measures against the model's window.

Other agents have no such choice in SOCode. Their gauge is measured against
the model's window, and the Context window shows the total, **Compact
session** when the agent supports it, and the last compaction.

## Auto-compact at

A menu with **Auto**, 1M, 500K, 400K and 300K, without the sizes above the
model's window; before the first reply that window may not be known yet, and
fewer sizes are offered. A size the chat is already past is dimmed: it would
compact now.

The choice belongs to the chat and is saved with it: a fork keeps it, a new
session starts without one. It is passed to the agent as `--autocompact` (Claude Code 2.1.221 and later), which
applies to that process only, so Claude Code's own settings files are never
written. A chat without a choice follows them.

An older Claude Code stops at an option it does not know, so SOCode leaves
`--autocompact` out, and the window offers no size, when the version is in the
CLI's path (`versions/2.1.200` of the native installer, Homebrew's folder). An
npm installation's path does not tell: a chosen size needs 2.1.221 there.

Claude Code reads the size only when it starts: it accepts
`autoCompactWindow` over `apply_flag_settings` but goes on with the old limit
(seen in 2.1.358). So a new size restarts the chat's idle agent, and a running
turn finishes with the limit it started with.

## The breakdown

The categories, memory files, custom agents and skills are Claude Code's own
answer to `get_context_usage`, the request behind its `/context`. SOCode asks
the chat's idle process (starting it when needed) on opening the window and
after each turn while it is open; no message is sent and no turn runs. With
the window closed it asks for the totals only, after each turn, to learn the
limit in force. A running turn's process is not asked, so the breakdown
returns when the turn ends. Neither is a process that still runs the model or
size from before a change: after a model switch the breakdown returns with the
next turn. Without an answer only the total is shown.

Two rows are completed from the reported numbers. Above the limit Claude Code
cuts the Messages row so that the rows fit; SOCode shows the reported total
less the other rows. On Auto it can report the model's window together with
the lower limit its next request gets (`autoWindowAhead`): SOCode measures
against the lower one, and free space follows.

## Plugins

`agents.usage` is unchanged: `contextWindow` is the model's window, not the
auto-compact limit.

## Code

- `crates/socode-core/src/auto_compact.rs`: the sizes, Claude Code's settings
  and which one applies.
- `crates/socode-core/src/context.rs`: `Report`, the agent's answer.
- `crates/socode-core/src/provider/parked.rs`: asking an idle process.
- `crates/socode-gpui/src/conversation/context_window.rs`: the gauge and the
  window.
