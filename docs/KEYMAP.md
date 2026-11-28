# Keymap — the `ctrl+x` leader

`ctrl+x` is the leader key; every binding below is `ctrl+x` followed by the
second key. `ctrl+x ?` (`help.show`) is the source of truth — the help dialog
lists every binding, and `j`/`k`/`/` move and filter in it. Definitions live in
`crates/rally-tui/src/keymap/defs.rs`.

## Environments

| Key | Action |
|---|---|
| `ctrl+tab` | Next active chat in the rail (`fleet.next`) |
| `ctrl+shift+tab` | Previous active chat in the rail (`fleet.previous`) |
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

`ctrl+tab` / `ctrl+shift+tab` walk the rail's active chats top to bottom across
every machine, wrapping at both ends: past the last chat comes the first, and
behind the first comes the last. A local chat opens in place; a remote one
switches to its machine. If that machine cannot be reached from here (no switch
path) you get a toast rather than a silent no-op, and an empty rail says so.

That is a deliberate change from the old `ctrl+tab`: it used to cycle the
*sessions you opened as tabs* (`session.tab.next`), a different list. It now
walks the rail, because that is the list the panel draws and the only way to
reach a chat running on another machine. The trade-off: cycling open tabs has no
keystroke any more — `session.tab.next` / `session.tab.previous` are unbound
(the palette still runs them), and `ctrl+1…9` / `ctrl+x 1…0` still select a tab
directly. The old `alt+1…9` (`fleet.jump.N`) are gone; the `fleet.jump` command
survives without a key.

Each environment remembers its own workspace — the tabs you left open, which
chat was in front, the scroll position of each and any unsent draft — and
switching back restores it, instead of landing on an empty Home. That state is
in memory only; it is not written to disk. A remembered chat the new server
does not have is dropped, so a switch never routes to an id that belongs to a
different server.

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

`ctrl+1…9` / `ctrl+0` do the same thing without the leader. Cycling through the
open tabs (`session.tab.next` / `session.tab.previous`) has no key: `ctrl+tab`
walks the environment rail instead (see Environments). Both commands are still
in the palette.

## Models

| Key | Action |
|---|---|
| `ctrl+x m` | List available models (`model.list`) |
| `ctrl+x down` / `ctrl+t` | Cycle reasoning effort, i.e. the model variant (`variant.cycle`) |

`/variants` (`variant.list`) is still there to pick a variant from a list; it has no key of its
own.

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
| `ctrl+x t` | Open the terminal (`terminal.toggle`) |
| `ctrl+x shift+t` | Select the terminal (`terminal.select`) |

`ctrl+x t` opens a terminal, and when the session already has one it opens a picker instead of
starting a second one: the terminals by title plus a `+ New terminal` row. Choosing an existing row
focuses it; choosing `+ New terminal` starts another. With the pane open and focused the same key
closes it.

## Two plain chords outside the leader

- `alt+up` / `alt+down` — previous / next message (`session.message.previous` /
  `session.message.next`).
- `ctrl+x /` — copy mode (`copy.mode`): vim motions, `esc` or `q` closes it.
