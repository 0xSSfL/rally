//! The `ctrl+x` prefix map: every binding resolves to a real, dispatchable command, no two bindings
//! collide, and the help dialog lists them.

use super::tests::{app, render, session};
use super::*;
use crate::keymap::{Keybinds, Stroke, defs};

/// The ids a key press can actually reach: `GLOBAL`, `BASE` and `INPUT`, plus the two families the
/// dispatch loop synthesizes. A binding outside this set is dead — it parses and matches, but
/// `on_key` never offers the id to the keymap, so the key does nothing.
fn is_dispatchable(id: &str) -> bool {
    input::GLOBAL.contains(&id)
        || input::BASE.contains(&id)
        || input::INPUT.contains(&id)
        || id.starts_with("session.tab.select.")
        || id.starts_with("session.quick_switch.")
        || id.starts_with("fleet.jump.")
}

/// Every `<leader>…` binding in the shipped table, as `(id, raw binding, parsed sequence)`.
fn leader_bindings() -> Vec<(&'static str, String, crate::keymap::Sequence)> {
    let mut out = Vec::new();
    for (id, default, _) in defs::DEFINITIONS {
        for part in default.split(',') {
            let part = part.trim();
            if !part.starts_with("<leader>") {
                continue;
            }
            let seq = crate::keymap::parse_sequence(part)
                .unwrap_or_else(|e| panic!("{id}: {part:?} does not parse: {e}"));
            out.push((*id, part.to_string(), seq));
        }
    }
    out
}

/// A whole prefix-map key: the leader stroke followed by the parsed remainder.
fn prefix_key(rest: &str) -> crate::keymap::Sequence {
    let mut seq = vec![Stroke::ctrl("x")];
    seq.extend(crate::keymap::parse_sequence(rest).expect("parses"));
    seq
}

#[test]
fn every_leader_binding_is_dispatchable() {
    // A binding whose id is in no dispatch list parses and matches but never runs. This is the failure
    // `location.reload` and `session.import` had before they were added to BASE.
    let dead: Vec<String> = leader_bindings()
        .into_iter()
        .filter(|(id, _, _)| !is_dispatchable(id))
        .map(|(id, binding, _)| format!("{binding} -> {id}"))
        .collect();
    assert!(dead.is_empty(), "leader bindings that can never fire: {dead:?}");
}

#[test]
fn no_two_leader_bindings_collide() {
    // Two ids on one stroke sequence means whichever the dispatch loops over first wins and the other is
    // unreachable. Compare the full stroke (name + modifiers), so `shift+f` and `f` stay distinct.
    //
    // `session.quick_switch.N` and `session.tab.select.N` deliberately share `<leader>N`: they are
    // mutually exclusive by mode (tabs off vs on), which the dispatch layer enforces before matching.
    // `app.exit`'s `<leader>q` is upstream's fallback behind `session.queued_prompts`: the queue handles
    // the key when it has entries and returns false otherwise, so exit runs.
    let upstream_overlap = |a: &str, b: &str| {
        let mode_pair = |x: &str| x.starts_with("session.quick_switch.") || x.starts_with("session.tab.select.");
        let exit_pair = |x: &str| x == "app.exit" || x == "session.queued_prompts";
        (mode_pair(a) && mode_pair(b)) || (exit_pair(a) && exit_pair(b))
    };
    let mut seen: std::collections::HashMap<crate::keymap::Sequence, &'static str> = Default::default();
    let mut clashes = Vec::new();
    for (id, binding, seq) in leader_bindings() {
        if let Some(other) = seen.insert(seq, id)
            && !upstream_overlap(other, id)
        {
            clashes.push(format!("{binding}: {other} and {id}"));
        }
    }
    assert!(clashes.is_empty(), "colliding leader bindings: {clashes:?}");
}

#[test]
fn the_requested_keymap_is_reachable_from_ctrl_x() {
    // The user's final map, verbatim. It overrides the upstream defaults: where a wanted letter was
    // already taken, the upstream command moved to a free key (checked in the table below).
    let kb = Keybinds::new(None, 2000, true);
    let expected = [
        ("session.new", "ctrl+x n"),
        ("session.list", "ctrl+x l"),
        ("session.tab.close", "ctrl+x w"),
        ("model.list", "ctrl+x m"),
        ("help.show", "ctrl+x ?"),
        ("provider.add", "ctrl+x a"),
        ("provider.connect", "ctrl+x c"),
        ("variant.list", "ctrl+x t"),
        ("session.import", "ctrl+x i"),
        ("fleet.focus", "ctrl+x e"),
        ("fleet.refresh", "ctrl+x shift+e"),
        ("usage.show", "ctrl+x u"),
        ("session.rename", "ctrl+x r"),
        ("open.menu", "ctrl+x o"),
        ("agent.list", "ctrl+x g"),
        ("opencode.settings", "ctrl+x s"),
        ("location.reload", "ctrl+x shift+r"),
    ];
    for (id, keys) in expected {
        assert_eq!(kb.shortcut(id), keys, "{id}");
    }
    // Every one of these is a real command key under the leader, not just a formatted string.
    for (id, _) in expected {
        assert!(is_dispatchable(id), "{id} is bound but unreachable");
    }
}

#[test]
fn the_displaced_upstream_commands_kept_a_home() {
    // The commands whose upstream key the map above took over. Each moved to a free key rather than
    // being dropped, so nothing that used to work is unreachable now.
    let kb = Keybinds::new(None, 2000, true);
    let expected = [
        // `agent.list` now has a single home: `<leader>g`, the key the map above gives it.
        ("agent.list", "ctrl+x g"),
        ("session.compact", "ctrl+x shift+c"),
        ("terminal.toggle", "ctrl+x shift+t"),
        ("prompt.images.view", "ctrl+x shift+i"),
        ("prompt.editor", "ctrl+x v"),
        ("session.undo", "ctrl+x z"),
        ("session.redo", "ctrl+x shift+z"),
        ("session.timeline", "ctrl+x shift+g"),
        ("opencode.status", "ctrl+x shift+s"),
    ];
    for (id, keys) in expected {
        assert_eq!(kb.shortcut_all(id), keys, "{id}");
    }
    for (id, _) in expected {
        assert!(is_dispatchable(id), "{id} is bound but unreachable");
    }
}

#[test]
fn every_prefix_key_matches_its_command() {
    // Walk the whole map and check the dispatcher resolves each key to exactly the id that owns it.
    let kb = Keybinds::new(None, 2000, true);
    for (id, binding, _) in leader_bindings() {
        if id.starts_with("session.quick_switch.") {
            continue; // shares its key with `session.tab.select.N`, mode-exclusive
        }
        let rest = binding.trim_start_matches("<leader>");
        let seq = prefix_key(rest);
        assert_eq!(kb.match_command(id, &seq), crate::keymap::Match::Full, "{binding} -> {id}");
    }
}

#[test]
fn shift_distinct_letters_do_not_collide() {
    // `ctrl+x shift+e` refreshes the fleet, `ctrl+x e` focuses it: the parser must keep `shift` on the
    // second stroke or the two would be one binding.
    let kb = Keybinds::new(None, 2000, true);
    let leader = Stroke::ctrl("x");
    let e = Stroke::key("e");
    let mut shift_e = Stroke::key("e");
    shift_e.shift = true;
    assert_eq!(kb.match_command("fleet.focus", &[leader.clone(), e.clone()]), crate::keymap::Match::Full);
    assert_eq!(kb.match_command("fleet.refresh", &[leader.clone(), shift_e.clone()]), crate::keymap::Match::Full);
    // And they are not interchangeable.
    assert_eq!(kb.match_command("fleet.focus", &[leader.clone(), shift_e]), crate::keymap::Match::None);
    assert_eq!(kb.match_command("fleet.refresh", &[leader, e]), crate::keymap::Match::None);
}

#[test]
fn help_lists_the_prefix_map() {
    let mut a = app();
    let _ = session(&mut a);
    a.run_command("help.show", None);
    let lines = render(&mut a, 100, 44);
    let joined = lines.join("\n");
    // The dialog names the leader and lists real bindings from the map.
    assert!(joined.contains("ctrl+x …"), "no prefix header:\n{joined}");
    for keys in ["ctrl+x n", "ctrl+x e", "ctrl+x ?"] {
        assert!(joined.contains(keys), "{keys} missing from help:\n{joined}");
    }
    assert!(joined.contains("New session") || joined.contains("Create a new session"), "descriptions missing:\n{joined}");
}

#[test]
fn help_scrolls_through_every_binding() {
    let mut a = app();
    let _ = session(&mut a);
    a.run_command("help.show", None);
    // The header counts every documented key, prefix and plain alike.
    let total = a.keybinds.all_bindings().len();
    // The header carries the visible window, so the reader can tell the list scrolls.
    let lines = render(&mut a, 100, 44);
    let joined = lines.join("\n");
    assert!(joined.contains(&format!("of {total}")), "expected a position of {total}:\n{joined}");
    // Scrolling to the end reaches the last binding, so nothing in the map is unreachable.
    a.on_key(Stroke::key("end"));
    let lines = render(&mut a, 100, 44);
    let joined = lines.join("\n");
    let last = a.keybinds.all_bindings().last().map(|(_, k, _, _)| k.clone()).unwrap();
    assert!(joined.contains(&last), "last binding {last} not reachable by scrolling:\n{joined}");
    // The position indicator is dropped on the last page (there is nowhere left to scroll), so the
    // end of the map is the assertion, not the counter.
    assert!(!joined.contains(" of "), "a position is still shown at the end:\n{joined}");
}

#[test]
fn the_count_guard_matches_the_table() {
    // `keymap::tests::matching` asserts the same number; this keeps the failure message local.
    // 245 upstream definitions plus `fleet.focus`, `fleet.refresh`, `session.import`,
    // `provider.add`, `copy.mode` and the nine `fleet.jump.N` (`alt+1…9`).
    assert_eq!(defs::DEFINITIONS.len(), 259);
}
