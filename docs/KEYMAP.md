# Keymap — the `ctrl+x` leader

`ctrl+x` is the leader key; every binding below is `ctrl+x` followed by the
second key. `ctrl+x ?` (`help.show`) is the source of truth — the help dialog
lists every binding, and `j`/`k`/`/` move and filter in it. Definitions live in
`crates/rally-tui/src/keymap/defs.rs`.

## Environments

| Key | Action |
|---|---|
| `ctrl+x e` | Open the environment picker (`fleet.focus`) |
| `ctrl+x shift+e` | Refresh the fleet (`fleet.refresh`) |

The left rail is always on and shows the connected environment first, then
every other machine with its open chats — so you can see other machines' agents
from your own machine. `ctrl+x e` opens a centered picker, the switching
surface, with every machine, its status and chat count: `↑`/`↓` or `j`/`k` move,
`enter` switches, `esc` closes. `enter` on a remote chat in the rail switches to
that machine through the same path. New sessions come from `ctrl+x n`
(`session.new`) or the command palette — the rail does not carry a
`+ New session` row.

## Sessions

| Key | Action |
|---|---|
| `ctrl+x n` | New session (`session.new`) |
| `ctrl+x l` | List all sessions (`session.list`) |
| `ctrl+x o` | Recent sessions and projects (`open.menu`) |
| `ctrl+x w` | Close the current session tab (`session.tab.close`) |
| `ctrl+x r` | Rename session (`session.rename`) |
| `ctrl+x shift+c` | Compact the session (`session.compact`) |
| `ctrl+x shift+g` | Show the session timeline (`session.timeline`) |
| `ctrl+x z` / `ctrl+x shift+z` | Undo / redo message (`session.undo` / `session.redo`) |
| `ctrl+x y` | Copy message (`messages.copy`) |
| `ctrl+x x` | Export session to the editor (`session.export`) |
| `ctrl+x i` | Import chats from another app (`session.import`) |
| `ctrl+x q` | Queue prompt (`prompt.queue`) |
| `ctrl+x v` | Open the external editor (`prompt.editor`) |
| `ctrl+x b` | Toggle the session sidebar (`session.sidebar.toggle`) |
| `ctrl+x shift+i` | View image attachments (`prompt.images.view`) |
| `ctrl+x 1`–`ctrl+x 0` | Switch to session tabs 1–10 (`session.tab.select.1..10`) |

## Models

| Key | Action |
|---|---|
| `ctrl+x m` | List available models (`model.list`) |
| `ctrl+x t` | List model variants (`variant.list`) |

## Status

| Key | Action |
|---|---|
| `ctrl+x ?` | Help dialog (`help.show`) |
| `ctrl+x s` | Settings (`opencode.settings`) |
| `ctrl+x shift+s` | Status (`opencode.status`) |
| `ctrl+x u` | Usage limits (`usage.show`) |
| `ctrl+x shift+r` | Reload configuration (`location.reload`) |

## Panes and terminal

| Key | Action |
|---|---|
| `ctrl+x left` / `ctrl+x right` | Focus the session pane / the right pane (`pane.focus.left` / `pane.focus.right`) |
| `ctrl+x up` | Close the terminal pane (`terminal.close`) |
| `ctrl+x down` | Select the terminal (`terminal.select`) |
| `ctrl+x shift+t` | Toggle the terminal pane (`terminal.toggle`) |

## Two plain chords outside the leader

- `alt+up` / `alt+down` — previous / next message (`session.message.previous` /
  `session.message.next`).
- `ctrl+x /` — copy mode (`copy.mode`): vim motions, `esc` or `q` closes it.
