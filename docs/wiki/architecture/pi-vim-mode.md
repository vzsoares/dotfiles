---
title: pi vim mode
category: architecture
updated: 2026-12-04
related: [overview, agent-roles]
---

# pi vim mode

`agents/pi/extensions/vim-mode/` gives pi's prompt editor vim NORMAL/INSERT modes with Claude Code's
command set, including visual mode (`v`, `V`). `agents/link pi` links the directory to
`~/.pi/agent/extensions/vim-mode`. On by default; `/vim` toggles it for the session, `PI_VIM=0` opts out.

## Design

1. **Pure core** (`motions`, `textobjects`, `operators`, `text`, `types`): functions over
   `(lines, cursor)` returning positions, ranges and edit plans. No pi imports.
2. **Controller** (`parser`, `controller`): the key state machine (mode, count, operator, `.` record,
   unnamed register, last `f/t`). It talks to the buffer only through `BufferPort`; tests use a fake.
3. **Adapter + shell** (`editor-port`, `vim-editor`, `index`): `EditorPort` implements `BufferPort` on
   pi-tui's `Editor`; `VimEditor extends CustomEditor` decodes keys, hands them to the controller and
   draws the mode label; `index` registers it via `setEditorComponent`.

## Visual mode

`v` (charwise) and `V` (linewise) set `mode` to `visual`/`vline` and store `anchor`; the selection is the
anchor to the port cursor, both ends inclusive (`selectionRange`). Motions move the cursor end only, `o`
swaps ends, and `y d x X D c s S C Y > <` reuse `planOperator`/`planIndent`. `j`/`k` press Down/Up only
when a logical line exists in that direction, so visual never browses prompt history. Esc leaves visual
without reaching pi; any other non-printable key leaves it first, then passes through, so no stale
anchor survives an external buffer change.

pi's `Editor` has no selection concept and draws only through private layout state, so there is no
highlight. The bottom-border label carries the size instead: `VISUAL 12c`, `V-LINE 3L`
(`selectionSize`). Visual operators call `apply` with `recordDot = false`: `.` keeps repeating the last
NORMAL change.

## Public API only

The adapter uses `getText/getLines/getCursor/insertTextAtCursor/handleInput` and nothing else. Moves are
arrow presses, deletes are backspaces, undo is the editor's own `ctrl+-`. `setText` is avoided: it drops
`[paste #N]` markers and jumps the cursor. Reflecting into `state` would break silently on a pi upgrade.
Printable keys arrive as CSI-u under the Kitty keyboard protocol, so the controller decodes them with
`decodeKittyPrintable` first. A vim change is one `u`: the port records the text before each change and
presses undo until it matches again.

## Upgrade check

`editor-port.test.ts` and `vim-editor.test.ts` run against the real pi-tui `Editor` and `CustomEditor`
(pinned in `package.json`). After bumping pi: `cd agents/pi/extensions/vim-mode && bun install && bun test`.
A failure there means a private behaviour changed.

## Gates

`bun test`, `bunx tsc --noEmit`, `bunx @biomejs/biome check agents/pi` (plain `bunx biome` resolves an
unrelated package), `bash agents/test/link.sh`.
