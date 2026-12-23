# Memory

The footer's **Memory** item shows what SOCode uses and how the Mac is doing,
and opens a panel that says where the memory goes and what can safely go.

## The footer item

An icon, a word and a status dot, between Keep awake and Databases, drawn
as its neighbours are. The word is "Memory" while all is well and says
"Low memory" or "Very low memory" under the kernel's memory pressure
(`kern.memorystatus_vm_pressure_level`); the dot is green, amber or red with
it. SOCode's total and what is free are in its tooltip and the panel. The item replaced the
pressure-only "High usage" chip and its "Running work" dialog on
2026-12-21.

## The panel

- **Title row:** Memory, the state, and **⋯** (Stop idle agents, Sleep other
  projects, Performance settings).
- **Summary:** SOCode's total, what is free of the Mac's RAM, and a bar of
  SOCode's kinds (Agents, Code, Simulator, Terminals, Pages, SOCode) beside
  other apps. Hovering a legend entry lights up only those rows.
- **You can free …:** shown when something can go safely. **Review** lists
  each item, checked, with what it frees: idle agents kept ready for ten
  minutes or more ([warm agents](warm-agents.md)), projects not in front and
  unused for an hour ([project sleep](project-sleep.md)), and agent
  processes a SOCode that quit left running (`orphans`). An idle project is
  offered whole, so its agents are not offered twice.
- **By project:** each open project with its rail mark, then what runs in it,
  biggest first: chats (with the busiest tool an answer started, such as
  "cargo build at 380% CPU"), language servers and runs, simulators and
  emulators, terminals (with the job running in them) and pages. A
  project's **Sleep** sits over its total on hover, disabled with the reason
  while a chat is working. Then leftovers, SOCode itself (Interface,
  Chromium, plugins, helpers) and the asleep projects with Wake.
- **Rows:** clicking one shows its chat, terminal, page or emulator. On
  hover the figure gives way to the row's one action: Stop (an answer, an
  idle agent, a language server or run), End (a terminal, a leftover), Sleep
  (a page), Shut down (a simulator). When work would be lost (an answer in
  progress, a terminal running a job, a simulator's apps) the row asks in
  place with Cancel beside the action. Rows keep their order while the
  panel is open.
- **All processes:** every counted process with its project, PID, CPU and
  memory; filter by name, project or PID, sort by CPU or memory.
- **Disk usage:** measured on request, in the background, and cancellable:
  Cargo `target/` folders and `node_modules` of the open projects, merged
  worktrees with nothing uncommitted, Chromium's page cache (sign-ins and
  passwords stay), the simulator devices (shown in Finder) and SOCode's own
  data (kept). Worktrees go through the app's Delete Worktree dialog. The
  last result is kept in `disk-usage.json` in the data folder.

The panel is built from the theme: neutrals are the content ink at an alpha,
live work and the offer use the accent, the surface is the popover glass (the
opaque card in light themes), and each kind keeps one hue with a dark and a
light shade. Rows carry no icons: a small dot in their kind's colour (the
bar's colour) marks each one, groups are split by hairlines, and figures use
tabular digits so they line up.

## How it measures

`socode_core::memory` reads the process table from the kernel (libproc):
each process's parent, birth time, footprint (the figure Activity Monitor
shows) and CPU time, in about a millisecond, where `ps` took ~45 ms. The
shell names root processes with what they are (`shell/memory_sources.rs`):
provider processes and the idle ones kept ready, terminal shells, code
services, a page's renderer (matched by the `--renderer-client-id` its frame
identifier carries), a simulator's `launchd_sim` (by its UDID) or an
emulator's qemu, and leftovers. Each root claims its subtree in that order
and a process is counted once; what is left of SOCode's own tree is the app,
split by Chromium's `--type=`. The Mac's used memory is Activity Monitor's
"Memory Used" (app memory, wired and compressed).

Cost: a sample every 3 s while the panel is closed and every 2 s while it is
open and the window is visible, off the UI thread; closed, the item redraws
only when its figure or dot changes. Leftovers need `ps`, so they are looked
for when the panel opens and every 30 s while it is open.

Every stop is checked against the process's birth time, so a reused PID is
never signalled.

## Checking it

`python3 scripts/code-selftest/run.py --only memory` drives the panel in the
real window (a click, a row's question, All processes, Disk usage, pressure
and themes) and saves pictures; run it with `SOCODE_SELFTEST_APP` pointing
at a bundled build so Chromium is there. See
`scripts/code-selftest/README.md`.
