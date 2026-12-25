# Keymap — the `ctrl+space` leader

`ctrl+space` is the leader key; every binding below is `ctrl+space` followed by the
second key. `ctrl+space ?` (`help.show`) is the source of truth — the help dialog
lists every binding, and `j`/`k`/`/` move and filter in it. Definitions live in
`crates/rally-tui/src/keymap/defs.rs`. The old leader was `ctrl+x`; inside tmux
`ctrl+space` is swallowed by tmux's own prefix, so leader keys must be sent
outside tmux or tmux's prefix must be changed — accepted with the user.

## Environments

| Key | Action |
|---|---|
| `ctrl+tab` | Next active chat in the rail (`fleet.next`) |
| `ctrl+shift+tab` | Previous active chat in the rail (`fleet.previous`) |
| `ctrl+space e` | Open the environment picker (`fleet.focus`) |
| `ctrl+space shift+e` | Refresh the fleet (`fleet.refresh`) |

The left rail is always on and shows the connected environment first, then
every other machine with its open chats — so you can see other machines' agents
from your own machine. `ctrl+space e` opens a centered picker, the switching
surface, with every machine, its status and chat count: `↑`/`↓` or `j`/`k` move,
`enter` switches, `esc` closes. `enter` on a remote chat in the rail switches to
that machine through the same path. New sessions come from `ctrl+space n`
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
(the palette still runs them). `ctrl+1…9` / `ctrl+0` still select a tab directly;
the leader+digit bindings were removed at the user's request. The old `alt+1…9`
(`fleet.jump.N`) are gone; the `fleet.jump` command survives without a key.

Each environment remembers its own workspace — the tabs you left open, which
chat was in front, the scroll position of each and any unsent draft — and
switching back restores it, instead of landing on an empty Home. That state is
in memory only; it is not written to disk. A remembered chat the new server
does not have is dropped, so a switch never routes to an id that belongs to a
different server.

## Voice

| Key | Action |
|---|---|
| `ctrl+d` | Voice dictation start/finish (`voice.dictate`; on by default, mic key shown in the prompt footer; `esc` cancels). Opt out with `voice.enabled: false` or `/voice` |
| `/voice` | Voice settings and speech-model install (download asks first, showing size and RAM) |

## Sessions

| Key | Action |
|---|---|
| `ctrl+space n` | New session (`session.new`) |
| `ctrl+space l` | List all sessions (`session.list`) |
| `ctrl+space o` | Recent sessions and projects (`open.menu`) |
| `ctrl+space w` | Close the current session tab (`session.tab.close`) |
| `ctrl+space r` | Rename session (`session.rename`) |
| `ctrl+space shift+c` | Compact the session (`session.compact`) |
| `ctrl+space shift+g` | Show the session timeline (`session.timeline`) |
| `ctrl+space z` / `ctrl+space shift+z` | Undo / redo message (`session.undo` / `session.redo`) |
| `ctrl+space y` | Copy message (`messages.copy`) |
| `ctrl+space x` | Export session to the editor (`session.export`) |
| `ctrl+space i` | Import chats from another app (`session.import`) |
| `ctrl+space q` | Queue prompt (`prompt.queue`) |
| `ctrl+space v` | Open the external editor (`prompt.editor`) |
| `ctrl+space b` | Toggle the session sidebar (`session.sidebar.toggle`) |
| `ctrl+space shift+i` | View image attachments (`prompt.images.view`) |

`ctrl+1…9` / `ctrl+0` select session tabs 1–10 directly. Cycling through the
open tabs (`session.tab.next` / `session.tab.previous`) has no key: `ctrl+tab`
walks the environment rail instead (see Environments). Both commands are still
in the palette. The leader+digit bindings were removed, so they do nothing.

## Models

| Key | Action |
|---|---|
| `ctrl+space m` | List available models (`model.list`) |
| `ctrl+space down` / `ctrl+t` | Cycle reasoning effort, i.e. the model variant (`variant.cycle`) |

`/variants` (`variant.list`) is still there to pick a variant from a list; it has no key of its
own.

## Status

| Key | Action |
|---|---|
| `ctrl+space ?` | Help dialog (`help.show`) |
| `ctrl+space s` | Settings (`opencode.settings`) |
| `ctrl+space shift+s` | Status (`opencode.status`) |
| `ctrl+space u` | Usage limits (`usage.show`) |
| `ctrl+space shift+r` | Reload configuration (`location.reload`) |

## Panes and terminal

| Key | Action |
|---|---|
| `ctrl+space left` / `ctrl+space right` | Focus the session pane / the right pane (`pane.focus.left` / `pane.focus.right`) |
| `ctrl+space up` | Close the terminal pane (`terminal.close`) |
| `ctrl+space t` | Open the terminal (`terminal.toggle`) |
| `ctrl+space shift+t` | Select the terminal (`terminal.select`) |

`ctrl+space t` opens a terminal, and when the session already has one it opens a picker instead of
starting a second one: the terminals by title plus a `+ New terminal` row. Choosing an existing row
focuses it; choosing `+ New terminal` starts another. With the pane open and focused the same key
closes it. In a project with no sessions it creates a session first, so the key always opens a
shell. `ctrl+space n` likewise creates and shows a session from Home instead of doing nothing.

A focused terminal owns every key, the leader included — programs that bind `ctrl+space` keep it.
Two exits are reserved: `ctrl+space left` returns focus to the chat and `ctrl+space up` closes the
pane (`ctrl+space t` also closes it when the pane is focused). Every other leader sequence goes to
the shell while the terminal has focus; focus the chat first to use the rest of the map.

## Outside the leader

- `alt+up` / `alt+down` — previous / next message (`session.message.previous` /
  `session.message.next`).
- `ctrl+space /` — copy mode (`copy.mode`): vim motions, `esc` or `q` closes it. Visual
  selection (`v` + motions) stays inside the chat pane — the rail and the terminal are never
  highlighted or copied. On Home it selects the prompt, not the whole screen.
