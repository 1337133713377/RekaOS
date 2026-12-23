use proptest::prelude::*;

use super::*;
use crate::config::{Config, WorkspaceOptions};
use crate::geometry::Edges;

const LEFT: Rect = Rect::new(0, 0, 1000, 600);
const RIGHT: Rect = Rect::new(1000, 0, 1000, 600);
const SMALL: Size = Size { w: 1, h: 1 };

fn monitor(id: &str, bounds: Rect) -> MonitorInfo {
    MonitorInfo {
        id: id.into(),
        bounds,
        work: Rect { h: bounds.h - 40, ..bounds },
        scale: 1.0,
        primary: id == "A",
    }
}

fn two_monitors() -> Vec<MonitorInfo> {
    vec![monitor("A", LEFT), monitor("B", RIGHT)]
}

fn options() -> LayoutOptions {
    LayoutOptions { gaps_inner: 10, gaps_outer: 10, ..LayoutOptions::default() }
}

fn wm(monitors: Vec<MonitorInfo>) -> Wm {
    Wm::new(options(), monitors).unwrap()
}

fn single() -> Wm {
    wm(vec![monitor("A", LEFT)])
}

fn id(n: i64) -> WindowId {
    WindowId(n)
}

fn new_window(n: i64) -> NewWindow {
    NewWindow {
        id: id(n),
        rect: Rect::new(50, 50, 300, 200),
        min_size: Size { w: 1, h: 1 },
        floating: false,
        target: Target::Focused,
        share: None,
        focus: true,
    }
}

fn open(wm: &mut Wm, n: i64) {
    wm.add_window(new_window(n));
}

fn open_floating(wm: &mut Wm, n: i64) {
    wm.add_window(NewWindow { floating: true, ..new_window(n) });
}

fn run(wm: &mut Wm, actions: &str) {
    for action in actions.split(", ") {
        assert!(wm.run(&action.parse().unwrap()), "{action}");
        check(wm);
    }
}

fn place(wm: &mut Wm, n: i64) -> Placement {
    wm.arrange().into_iter().find(|p| p.id == id(n)).unwrap()
}

fn visible(wm: &mut Wm) -> Vec<i64> {
    let mut v: Vec<i64> = wm
        .arrange()
        .into_iter()
        .filter(|p| p.visibility == Visibility::Visible)
        .map(|p| p.id.0)
        .collect();
    v.sort_unstable();
    v
}

fn workspace_of(wm: &Wm, n: i64) -> u8 {
    wm.windows[&id(n)].workspace
}

/// Everything that must hold after any sequence of operations.
fn check(wm: &mut Wm) {
    assert!(!wm.monitors.is_empty());
    assert!(wm.focused_monitor < wm.monitors.len());

    // Each monitor shows a distinct workspace that belongs to it.
    for (i, m) in wm.monitors.iter().enumerate() {
        assert_ne!(m.active, SCRATCHPAD);
        assert_eq!(wm.workspaces[&m.active].monitor, m.info.id);
        assert!(wm.monitors[i + 1..].iter().all(|o| o.active != m.active));
    }

    let mut listed = Vec::new();
    for (n, ws) in &wm.workspaces {
        assert!(wm.monitor(&ws.monitor).is_some(), "workspace {n} on a missing monitor");
        let is_shown = wm.monitors.iter().any(|m| m.active == *n);
        assert!(wm.has_windows(*n) || is_shown || wm.is_persistent(*n));
        if *n == SCRATCHPAD && wm.scratchpad_open {
            assert!(ws.focus.is_some());
            assert_eq!(ws.monitor, wm.monitors[wm.focused_monitor].info.id);
        }
        let tiles = ws.tiling.windows();
        for w in &tiles {
            assert!(!wm.windows[w].floating && !wm.windows[w].minimized);
        }
        for w in &ws.floating {
            assert!(wm.windows[w].floating && !wm.windows[w].minimized);
        }
        let all: Vec<WindowId> = tiles.iter().chain(&ws.floating).copied().collect();
        for w in &all {
            assert_eq!(wm.windows[w].workspace, *n);
        }
        // Focus exists exactly when there is something to focus, and is coherent.
        match ws.focus {
            None => assert!(all.is_empty(), "workspace {n} lost its focus"),
            Some(f) => {
                assert!(all.contains(&f));
                if tiles.contains(&f) {
                    assert_eq!(ws.tiling.focused(), Some(f));
                }
            }
        }
        assert_eq!(ws.tiling.focused().is_some(), !tiles.is_empty());
        // A fullscreen window never hides the focused one.
        for w in &all {
            assert!(wm.windows[w].fullscreen != Some(Fullscreen::Managed) || ws.focus == Some(*w));
        }
        listed.extend(all);
    }

    // Every window is listed exactly once, unless minimized.
    listed.sort_unstable();
    let expected: Vec<WindowId> =
        wm.windows.iter().filter(|(_, w)| !w.minimized).map(|(id, _)| *id).collect();
    assert_eq!(listed, expected);
    for w in wm.windows.values() {
        assert!(wm.workspaces.contains_key(&w.workspace));
    }

    // Once windows are raised, there is nothing left to raise.
    let mut displayed: Vec<WindowId> = wm.windows.keys().copied().collect();
    for id in wm.to_raise(&displayed) {
        displayed.retain(|other| *other != id);
        displayed.insert(0, id);
    }
    assert_eq!(wm.to_raise(&displayed), []);

    assert!(!wm.scratchpad_open || wm.workspaces.contains_key(&SCRATCHPAD));
    assert_ne!(wm.previous_workspace, Some(SCRATCHPAD));

    let placements = wm.arrange();
    assert_eq!(placements, wm.arrange(), "arrange must be idempotent");
    assert_eq!(placements.len(), expected.len());
    let bounds: Vec<Rect> = wm.monitor_bounds().collect();
    for p in &placements {
        assert!(p.rect.w > 0 && p.rect.h > 0);
        let home = wm.bounds_for(p.id).unwrap();
        assert_eq!(p.scratchpad, wm.windows[&p.id].workspace == SCRATCHPAD);
        if p.scratchpad {
            assert_eq!(p.visibility != Visibility::Inactive, wm.scratchpad_open);
            assert!(!p.bare);
        }
        if p.visibility == Visibility::Visible && !p.floating && !p.self_placed() {
            // Tiles never leak onto another monitor.
            assert!(p.rect.intersects(&home));
            assert!(bounds.iter().all(|b| *b == home || !b.intersects(&p.rect)));
        }
    }
    // Windows slide out of sight with their workspace, without crossing other monitors.
    for p in &placements {
        let home = wm.bounds_for(p.id).unwrap();
        let Some(dy) = p.away else { continue };
        assert!(p.visibility == Visibility::Inactive && p.fullscreen.is_none());
        assert_eq!(dy.abs(), home.h);
        let path = p.rect.union(&p.rect.offset(0, dy));
        assert!(bounds.iter().all(|b| *b == home || !b.intersects(&path)));
    }
    // The focused window can always be seen, entirely when it is a tile.
    if let Some(f) = wm.focused_window() {
        let p = placements.iter().find(|p| p.id == f).unwrap();
        assert_eq!(p.visibility, Visibility::Visible);
        assert!(p.floating || p.self_placed() || wm.bounds_for(f).unwrap().contains_rect(&p.rect));
    }
    // The overview shows each of them once, where it is.
    let stages = wm.stages();
    assert_eq!(stages.len(), wm.monitors.len());
    let mut shown = Vec::new();
    for (stage, monitor) in stages.iter().zip(&wm.monitors) {
        assert_eq!(stage.workspaces.iter().filter(|s| s.active).count(), 1);
        assert!(stage.workspaces.windows(2).all(|two| two[0].number < two[1].number));
        for scene in &stage.workspaces {
            assert_ne!(scene.number, SCRATCHPAD);
            let known = wm.workspaces.get(&scene.number);
            assert!(known.is_none_or(|ws| ws.monitor == monitor.info.id));
            assert!(known.is_some() || scene.windows.is_empty());
            shown.extend(scene.windows.iter().map(|w| w.id));
        }
    }
    shown.extend(
        wm.windows
            .iter()
            .filter_map(|(id, w)| (w.workspace == SCRATCHPAD && !w.minimized).then_some(*id)),
    );
    shown.sort_unstable();
    assert_eq!(shown, listed);
    // Tiles of a workspace never overlap, as long as they have a sane size.
    for (i, a) in placements.iter().enumerate() {
        for b in &placements[i + 1..] {
            let tiled = |p: &Placement| !p.floating && p.fullscreen.is_none();
            let sane = |p: &Placement| p.rect.w > 5 && p.rect.h > 5;
            if tiled(a)
                && tiled(b)
                && sane(a)
                && sane(b)
                && wm.windows[&a.id].workspace == wm.windows[&b.id].workspace
            {
                assert!(!a.rect.intersects(&b.rect), "{a:?} overlaps {b:?}");
            }
        }
    }
}

#[test]
fn the_overview_has_everything() {
    let mut wm = wm(two_monitors());
    // Nothing to add when the last workspace is empty.
    assert_eq!(wm.stages().iter().map(|s| s.workspaces.len()).collect::<Vec<_>>(), [1, 1]);
    for n in 1..=3 {
        open(&mut wm, n);
    }
    open_floating(&mut wm, 4);
    run(&mut wm, "focus-left, toggle-fullscreen");
    wm.minimize(id(1));
    let stages = wm.stages();
    let numbers = |stage: &Stage| stage.workspaces.iter().map(|s| s.number).collect::<Vec<_>>();
    // An empty one at the end of the focused monitor only. The other one has the second.
    assert_eq!([numbers(&stages[0]), numbers(&stages[1])], [vec![1, 3], vec![2]]);
    assert_eq!(stages[0].area, Rect { h: 560, ..LEFT });
    let scene = &stages[0].workspaces[0];
    assert!(scene.active && !stages[0].workspaces[1].active);
    let focused = wm.focused_window().unwrap();
    let ids: Vec<WindowId> = scene.windows.iter().map(|w| w.id).collect();
    assert_eq!(ids.len(), 3);
    // What is above comes last, and a fullscreen window is as large as its workspace.
    assert_eq!(ids[2], focused);
    assert_eq!(scene.windows[2].rect, stages[0].area);
    assert!(scene.windows.iter().all(|w| w.recency <= scene.windows[2].recency));
}

#[test]
fn any_window_can_be_sent_away() {
    let mut wm = single();
    for n in 1..=3 {
        open(&mut wm, n);
    }
    wm.send(id(1), 5, false);
    check(&mut wm);
    assert_eq!((workspace_of(&wm, 1), wm.focused_window()), (5, Some(id(3))));
    assert_eq!(visible(&mut wm), [2, 3]);
    wm.send(id(3), 5, true);
    check(&mut wm);
    assert_eq!((wm.focused_workspace(), wm.focused_window()), (5, Some(id(3))));
    // Back to a workspace that is shown.
    run(&mut wm, "focus-workspace 1");
    wm.send(id(1), 1, false);
    check(&mut wm);
    assert_eq!(visible(&mut wm), [1, 2]);
    // Nonsense changes nothing.
    wm.send(id(42), 2, true);
    wm.send(id(1), 200, true);
    assert_eq!((workspace_of(&wm, 1), wm.focused_workspace()), (1, 1));
    check(&mut wm);
}

/// Options with sections for workspaces.
fn options_with(sections: &str) -> LayoutOptions {
    let layout = Config::parse(sections).unwrap().layout;
    LayoutOptions { workspaces: layout.workspaces, ..options() }
}

#[test]
fn workspaces_are_chosen_in_advance() {
    let sections = "
        [workspaces.1]
        monitor = 2
        [workspaces.2]
        monitor = 4
        [workspaces.3]
        persistent = true
        layout = 'dwindle'
        [workspaces.4]
        persistent = true
        monitor = 2
        [workspaces.5]
        monitor = 3
    ";
    let there = |wm: &Wm| {
        let all = wm.workspaces.iter().map(|(n, ws)| (*n, ws.monitor.clone()));
        all.map(|(n, monitor)| format!("{n}{monitor}")).collect::<Vec<_>>().join(" ")
    };
    let shown = |wm: &Wm| wm.monitors.iter().map(|m| m.active).collect::<Vec<_>>();
    let mut wm = Wm::new(options_with(sections), two_monitors()).unwrap();
    // Each one has the first one meant for it, or for nobody.
    assert_eq!((there(&wm).as_str(), shown(&wm)), ("1B 3A 4B", vec![3, 1]));
    assert_eq!(wm.workspaces[&3].tiling.kind(), LayoutKind::Dwindle);
    run(&mut wm, "focus-workspace 4");
    assert_eq!((there(&wm).as_str(), shown(&wm)), ("3A 4B", vec![3, 4]));
    run(&mut wm, "focus-workspace 2");
    // Its monitor is not there: on the one that has the focus.
    assert_eq!((there(&wm).as_str(), shown(&wm)), ("2B 3A 4B", vec![3, 2]));

    // The next one after the last is not one meant for another monitor.
    run(&mut wm, "focus-workspace 3");
    open(&mut wm, 1);
    run(&mut wm, "focus-workspace-next");
    assert_eq!(wm.focused_workspace(), 6);
    assert_eq!(wm.stages()[0].workspaces.iter().map(|s| s.number).collect::<Vec<_>>(), [3, 6]);

    // Without its monitor, it goes to the other one, and comes back with it.
    wm.set_monitors(vec![monitor("A", LEFT)]);
    check(&mut wm);
    assert_eq!(there(&wm), "3A 4A 6A");
    wm.set_monitors(two_monitors());
    check(&mut wm);
    assert_eq!(there(&wm), "1B 3A 4B 6A");
    // It can still be moved by hand.
    run(&mut wm, "focus-workspace 4, move-workspace-to-monitor-left");
    wm.set_monitors(two_monitors());
    check(&mut wm);
    assert!(there(&wm).contains("4A"), "{}", there(&wm));

    // They change with the configuration.
    wm.set_options(options_with("[workspaces.9]\npersistent = true"));
    check(&mut wm);
    assert!(there(&wm).ends_with("9A"), "{}", there(&wm));
    wm.set_options(options());
    check(&mut wm);
    assert!(!there(&wm).contains('9'), "{}", there(&wm));
}

#[test]
fn the_scratchpad_comes_and_goes() {
    let mut wm = single();
    // There is nothing to show yet.
    run(&mut wm, "toggle-scratchpad");
    assert!(!wm.is_scratchpad_open());
    for n in 1..=3 {
        open(&mut wm, n);
    }
    run(&mut wm, "move-to-scratchpad");
    assert_eq!((wm.focused_window(), visible(&mut wm)), (Some(id(2)), vec![1, 2]));
    assert_eq!(wm.workspaces.keys().copied().collect::<Vec<_>>(), [SCRATCHPAD, 1]);
    // From above, in the middle of the screen.
    assert_eq!(place(&mut wm, 3).away, Some(-600));
    run(&mut wm, "toggle-scratchpad");
    assert_eq!((wm.focused_window(), visible(&mut wm)), (Some(id(3)), vec![1, 2, 3]));
    assert_eq!(place(&mut wm, 3).rect, Rect::new(108, 64, 784, 432));

    // New windows open there, and actions are about them.
    open(&mut wm, 4);
    assert_eq!(workspace_of(&wm, 4), SCRATCHPAD);
    let right = place(&mut wm, 4).rect;
    run(&mut wm, "move-left");
    assert_ne!(place(&mut wm, 4).rect, right);
    run(&mut wm, "focus-right");
    assert_eq!(wm.focused_window(), Some(id(3)));
    run(&mut wm, "toggle-scratchpad");
    assert_eq!((wm.focused_window(), visible(&mut wm)), (Some(id(2)), vec![1, 2]));

    // It goes away with the focus, wherever that goes.
    for action in ["focus-window 1", "focus-workspace 1", "focus-workspace-prev"] {
        run(&mut wm, "toggle-scratchpad");
        assert!(wm.is_scratchpad_open());
        run(&mut wm, action);
        assert_eq!((wm.is_scratchpad_open(), wm.focused_workspace()), (false, 1), "{action}");
    }
    run(&mut wm, "focus-workspace 5, toggle-scratchpad, focus-workspace 7, focus-workspace-last");
    assert_eq!(wm.focused_workspace(), 5);

    // Windows leave it for the workspace below, and it closes with the last one.
    run(&mut wm, "toggle-scratchpad, move-to-scratchpad");
    assert_eq!((workspace_of(&wm, 3), wm.is_scratchpad_open()), (5, false));
    run(&mut wm, "toggle-scratchpad");
    wm.remove_window(id(4));
    check(&mut wm);
    assert!(!wm.is_scratchpad_open() && !wm.workspaces.contains_key(&SCRATCHPAD));
    assert_eq!(wm.focused_window(), Some(id(3)));
}

#[test]
fn the_scratchpad_is_above_everything() {
    let mut wm = single();
    // What to raise, given what is displayed: the frontmost first.
    let raise = |wm: &Wm, displayed: &[i64]| {
        let displayed: Vec<WindowId> = displayed.iter().map(|n| id(*n)).collect();
        wm.to_raise(&displayed).iter().map(|id| id.0).collect::<Vec<_>>()
    };
    let nothing: [i64; 0] = [];
    for n in 1..=2 {
        open(&mut wm, n);
        open_floating(&mut wm, n + 10);
    }
    // Floating windows can be in any order.
    assert_eq!(raise(&wm, &[1, 11, 2, 12]), nothing);
    run(&mut wm, "focus-window 1");
    assert_eq!(raise(&wm, &[1, 11, 2, 12]), [12, 11]);
    assert_eq!(raise(&wm, &[12, 1, 11, 2]), [11, 12]);
    assert_eq!(raise(&wm, &[12, 11, 1, 2]), nothing);
    assert_eq!(raise(&wm, &[11, 12, 1, 2]), nothing);
    assert_eq!(raise(&wm, &[1, 2]), nothing);

    for n in 3..=4 {
        open(&mut wm, n);
        run(&mut wm, "move-to-scratchpad");
        open_floating(&mut wm, n + 10);
        run(&mut wm, "move-to-scratchpad");
    }
    // It goes away in front of the others.
    run(&mut wm, "focus-window 1");
    assert_eq!(raise(&wm, &[1, 13, 3, 11, 12]), [12, 11, 3, 13]);
    assert_eq!(raise(&wm, &[13, 3, 11, 12, 1]), nothing);
    run(&mut wm, "toggle-scratchpad");
    assert_eq!(wm.focused_window(), Some(id(14)));
    assert_eq!(raise(&wm, &[14, 1, 12, 11, 3, 4, 13]), [4, 3, 13, 14]);
    assert_eq!(raise(&wm, &[14, 13, 4, 3, 1, 12, 11]), nothing);
    run(&mut wm, "focus-window 13");
    assert_eq!(raise(&wm, &[14, 13, 4, 3, 1, 12, 11]), [13]);
    run(&mut wm, "focus-window 3");
    assert_eq!(raise(&wm, &[3, 14, 13, 4, 1, 12, 11]), [13, 14]);
    assert!(wm.is_under_scratchpad(id(1)) && !wm.is_under_scratchpad(id(3)));
    run(&mut wm, "toggle-fullscreen");
    assert_eq!(raise(&wm, &[14, 13, 4, 3, 1, 12, 11]), [3]);
    run(&mut wm, "toggle-scratchpad, focus-window 1, toggle-fullscreen");
    assert_eq!(raise(&wm, &[1, 11, 2, 12]), nothing);
}

#[test]
fn the_scratchpad_follows_the_focus_to_another_monitor() {
    let mut wm = wm(two_monitors());
    open_floating(&mut wm, 1);
    open(&mut wm, 2);
    run(&mut wm, "move-to-scratchpad, move-to-scratchpad");
    let before = place(&mut wm, 1).rect;
    run(&mut wm, "focus-monitor-right, toggle-scratchpad");
    assert_eq!(place(&mut wm, 1).rect, before.offset(1000, 0));
    assert_eq!(place(&mut wm, 2).rect.x, 1108);
    // Moved with the mouse, on the same monitor and then to the other one.
    wm.float_moved(id(1), Rect::new(1010, 10, 300, 200));
    check(&mut wm);
    assert_eq!(workspace_of(&wm, 1), SCRATCHPAD);
    wm.float_moved(id(1), Rect::new(10, 10, 300, 200));
    check(&mut wm);
    assert_eq!((workspace_of(&wm, 1), wm.is_scratchpad_open()), (1, false));
    // A tile dropped outside of it goes to the workspace below.
    run(&mut wm, "focus-monitor-right, toggle-scratchpad");
    let tile = place(&mut wm, 2).rect;
    wm.drag_end(id(2), tile, tile.offset(20, 20), Point { x: 1300, y: 300 });
    assert_eq!(workspace_of(&wm, 2), SCRATCHPAD);
    wm.drag_end(id(2), tile, tile.offset(-90, 20), Point { x: 1020, y: 300 });
    check(&mut wm);
    assert_eq!((workspace_of(&wm, 2), wm.focused_window()), (2, Some(id(2))));

    // The monitor that has it goes away: it is on the one that remains.
    run(&mut wm, "move-to-scratchpad, toggle-scratchpad");
    wm.set_monitors(vec![monitor("A", LEFT)]);
    check(&mut wm);
    assert_eq!((wm.is_scratchpad_open(), wm.focused_window()), (true, Some(id(2))));
    assert_eq!(place(&mut wm, 2).rect.x, 108);
    run(&mut wm, "toggle-scratchpad");
    assert_eq!(wm.focused_window(), Some(id(1)));
}

#[test]
fn needs_a_monitor() {
    assert!(Wm::new(options(), vec![]).is_none());
    assert!(Wm::new(options(), vec![monitor("A", Rect::new(0, 0, 0, 0))]).is_none());
}

#[test]
fn opening_and_closing() {
    let mut wm = single();
    assert_eq!(wm.focused_window(), None);
    for n in 1..=3 {
        open(&mut wm, n);
        assert_eq!(wm.focused_window(), Some(id(n)));
        check(&mut wm);
    }
    assert_eq!(visible(&mut wm), [2, 3]);
    assert_eq!(place(&mut wm, 1).visibility, Visibility::Scrolled);
    wm.remove_window(id(3));
    check(&mut wm);
    assert_eq!(wm.focused_window(), Some(id(2)));
    assert_eq!(visible(&mut wm), [1, 2]);
    // Unknown and duplicate windows are ignored.
    wm.remove_window(id(42));
    open(&mut wm, 1);
    assert_eq!(wm.focused_window(), Some(id(2)));
    check(&mut wm);
}

#[test]
fn background_windows_do_not_steal_focus() {
    let mut wm = single();
    open(&mut wm, 1);
    wm.add_window(NewWindow { focus: false, ..new_window(2) });
    check(&mut wm);
    assert_eq!(wm.focused_window(), Some(id(1)));
    // On another workspace, they do not switch to it either.
    wm.add_window(NewWindow { focus: false, target: Target::Workspace(4), ..new_window(3) });
    check(&mut wm);
    assert_eq!((wm.focused_workspace(), workspace_of(&wm, 3)), (1, 4));
    wm.add_window(NewWindow { target: Target::Workspace(4), ..new_window(4) });
    check(&mut wm);
    assert_eq!(wm.focused_workspace(), 4);
}

#[test]
fn workspaces_switch_and_vanish_when_empty() {
    let mut wm = single();
    open(&mut wm, 1);
    run(&mut wm, "focus-workspace 5");
    assert_eq!((wm.focused_window(), visible(&mut wm)), (None, vec![]));
    assert_eq!(place(&mut wm, 1).visibility, Visibility::Inactive);
    run(&mut wm, "focus-workspace-last");
    assert_eq!(wm.focused_workspace(), 1);
    assert_eq!(wm.workspaces.keys().copied().collect::<Vec<_>>(), [1]);
    run(&mut wm, "focus-workspace-last");
    assert_eq!(wm.focused_workspace(), 5);
}

#[test]
fn stepping_through_workspaces() {
    let mut wm = single();
    open(&mut wm, 1);
    run(&mut wm, "focus-workspace 4");
    open(&mut wm, 2);
    run(&mut wm, "focus-workspace-prev");
    assert_eq!(wm.focused_workspace(), 1);
    run(&mut wm, "focus-workspace-prev");
    assert_eq!(wm.focused_workspace(), 1);
    run(&mut wm, "focus-workspace-next, focus-workspace-next");
    assert_eq!(wm.focused_workspace(), 5);
    // An empty workspace is already the end of the list.
    run(&mut wm, "focus-workspace-next");
    assert_eq!(wm.focused_workspace(), 5);
}

#[test]
fn moving_windows_between_workspaces() {
    let mut wm = single();
    open(&mut wm, 1);
    open(&mut wm, 2);
    run(&mut wm, "move-to-workspace-silent 3");
    assert_eq!((wm.focused_workspace(), wm.focused_window()), (1, Some(id(1))));
    assert_eq!(workspace_of(&wm, 2), 3);
    run(&mut wm, "move-to-workspace 3");
    assert_eq!((wm.focused_workspace(), wm.focused_window()), (3, Some(id(1))));
    // Same workspace, or nothing to move: no-op.
    run(&mut wm, "move-to-workspace 3, focus-workspace 7, move-to-workspace 8");
    assert_eq!(wm.focused_workspace(), 7);
}

#[test]
fn focusing_a_hidden_window_shows_its_workspace() {
    let mut wm = single();
    open(&mut wm, 1);
    run(&mut wm, "focus-workspace 2");
    open(&mut wm, 2);
    wm.focus(id(1));
    check(&mut wm);
    assert_eq!((wm.focused_workspace(), visible(&mut wm)), (1, vec![1]));
}

#[test]
fn edges_lead_to_the_next_monitor() {
    let mut wm = wm(two_monitors());
    open(&mut wm, 1);
    run(&mut wm, "focus-right");
    assert_eq!(wm.focused_workspace(), 2);
    open(&mut wm, 2);
    run(&mut wm, "focus-right");
    assert_eq!(wm.focused_window(), Some(id(2)));
    run(&mut wm, "focus-left");
    assert_eq!(wm.focused_window(), Some(id(1)));
    run(&mut wm, "move-right");
    assert_eq!(workspace_of(&wm, 1), 2);
    assert_eq!(wm.focused_window(), Some(id(1)));
    assert!(place(&mut wm, 1).rect.x >= 1000);
}

#[test]
fn scrolled_columns_never_leak_onto_the_next_monitor() {
    let mut wm = wm(two_monitors());
    for n in 1..=3 {
        open(&mut wm, n);
    }
    run(&mut wm, "focus-left, focus-left");
    // Columns 1 and 2 fill monitor A; 3 would start on B, so it is hidden.
    assert_eq!(visible(&mut wm), [1, 2]);
    // A partially visible column is hidden on the side of another monitor only.
    run(&mut wm, "resize-width +20%");
    assert_eq!(visible(&mut wm), [1]);
    let mut wm = single();
    open(&mut wm, 1);
    open(&mut wm, 2);
    run(&mut wm, "focus-left, resize-width +20%");
    assert_eq!(visible(&mut wm), [1, 2]);
}

#[test]
fn focusing_a_workspace_goes_to_its_monitor() {
    let mut wm = wm(two_monitors());
    assert_eq!(wm.focused_workspace(), 1);
    run(&mut wm, "focus-workspace 2");
    assert_eq!(wm.focused_monitor, 1);
    run(&mut wm, "focus-workspace 3");
    assert_eq!(wm.workspaces[&3].monitor, "B");
    open(&mut wm, 1);
    run(&mut wm, "move-workspace-to-monitor-left");
    assert_eq!((wm.workspaces[&3].monitor.as_str(), wm.focused_monitor), ("A", 0));
}

#[test]
fn unplugging_and_replugging_a_monitor() {
    let mut wm = wm(two_monitors());
    open(&mut wm, 1);
    run(&mut wm, "focus-monitor-right");
    open(&mut wm, 2);
    open_floating(&mut wm, 3);
    wm.float_moved(id(3), Rect::new(1500, 100, 300, 200));
    check(&mut wm);

    assert!(wm.set_monitors(vec![monitor("A", LEFT)]));
    check(&mut wm);
    assert_eq!(wm.workspaces[&2].monitor, "A");
    assert_eq!(place(&mut wm, 3).rect, Rect::new(500, 100, 300, 200));
    assert_eq!(wm.focused_workspace(), 1);

    assert!(wm.set_monitors(two_monitors()));
    check(&mut wm);
    assert_eq!(wm.workspaces[&2].monitor, "B");
    assert_eq!(visible(&mut wm), [1, 2, 3]);
    assert_eq!(place(&mut wm, 3).rect, Rect::new(1500, 100, 300, 200));

    // Screens asleep: nothing changes.
    assert!(!wm.set_monitors(vec![]));
    check(&mut wm);
    assert_eq!(visible(&mut wm), [1, 2, 3]);
}

#[test]
fn floating() {
    let mut wm = single();
    open(&mut wm, 1);
    open(&mut wm, 2);
    run(&mut wm, "toggle-floating");
    assert_eq!(place(&mut wm, 2).rect, Rect::new(50, 50, 300, 200));
    assert_eq!(place(&mut wm, 1).rect.w, 485);
    run(&mut wm, "move-right, resize-width +10%, switch-focus-floating");
    assert_eq!(place(&mut wm, 2).rect, Rect::new(50, 50, 400, 200));
    assert_eq!(wm.focused_window(), Some(id(1)));
    run(&mut wm, "switch-focus-floating, toggle-floating");
    assert!(!wm.is_floating(id(2)));
    assert_eq!(wm.focused_window(), Some(id(2)));
}

#[test]
fn closing_a_dialog_returns_to_its_window() {
    let mut wm = single();
    open(&mut wm, 1);
    open(&mut wm, 2);
    open(&mut wm, 3);
    wm.focus(id(1));
    open_floating(&mut wm, 4);
    wm.remove_window(id(4));
    check(&mut wm);
    assert_eq!(wm.focused_window(), Some(id(1)));
}

#[test]
fn floating_windows_change_workspace_across_monitors() {
    let mut wm = wm(two_monitors());
    open_floating(&mut wm, 1);
    wm.float_moved(id(1), Rect::new(900, 100, 300, 200));
    check(&mut wm);
    assert_eq!((workspace_of(&wm, 1), wm.focused_workspace()), (2, 2));
}

#[test]
fn minimizing() {
    let mut wm = single();
    open(&mut wm, 1);
    open(&mut wm, 2);
    run(&mut wm, "resize-width +10%");
    wm.minimize(id(2));
    check(&mut wm);
    assert_eq!(wm.focused_window(), Some(id(1)));
    // Restored from another workspace: it comes back where it was.
    run(&mut wm, "focus-workspace 2");
    wm.unminimize(id(2));
    check(&mut wm);
    assert_eq!(wm.focused_workspace(), 2);
    wm.focus(id(2));
    check(&mut wm);
    assert_eq!((wm.focused_workspace(), visible(&mut wm)), (1, vec![1, 2]));
    assert_eq!(place(&mut wm, 2).rect.w, 584);
}

#[test]
fn a_workspace_with_only_minimized_windows_survives() {
    let mut wm = single();
    open(&mut wm, 1);
    wm.minimize(id(1));
    run(&mut wm, "focus-workspace 2, focus-workspace 1");
    assert_eq!(wm.focused_window(), None);
    wm.focus(id(1)); // Still minimized: ignored.
    assert_eq!(wm.focused_window(), None);
    check(&mut wm);
}

#[test]
fn fullscreen() {
    let mut wm = single();
    open(&mut wm, 1);
    open(&mut wm, 2);
    run(&mut wm, "toggle-fullscreen");
    assert_eq!(place(&mut wm, 2).rect, LEFT);
    run(&mut wm, "focus-left");
    assert_eq!(wm.fullscreen(id(2)), None);
    // A fullscreen application keeps its state when something else is focused.
    wm.set_self_fullscreen(id(1), Some(Fullscreen::App));
    run(&mut wm, "toggle-fullscreen, focus-right");
    assert_eq!(wm.fullscreen(id(1)), Some(Fullscreen::App));
    // A maximized one goes back to its tile.
    wm.set_self_fullscreen(id(2), Some(Fullscreen::Maximized));
    assert!(place(&mut wm, 2).self_placed());
    run(&mut wm, "focus-left");
    assert_eq!(wm.fullscreen(id(2)), None);
}

#[test]
fn restoring_a_window_reveals_it_under_a_fullscreen_one() {
    let mut wm = single();
    open(&mut wm, 1);
    wm.minimize(id(1));
    open(&mut wm, 2);
    run(&mut wm, "toggle-fullscreen");
    wm.unminimize(id(1));
    check(&mut wm);
    assert_eq!(wm.fullscreen(id(2)), None);
}

#[test]
fn switching_layout_keeps_windows_and_focus() {
    let mut wm = single();
    for n in 1..=4 {
        open(&mut wm, n);
    }
    wm.focus(id(2));
    run(&mut wm, "toggle-layout");
    assert_eq!((visible(&mut wm), wm.focused_window()), (vec![1, 2, 3, 4], Some(id(2))));
    run(&mut wm, "toggle-split, resize-width +5%, set-layout scrolling");
    assert_eq!(wm.focused_window(), Some(id(2)));
    assert_eq!(wm.workspaces[&1].tiling.windows(), [id(1), id(2), id(3), id(4)]);
}

#[test]
fn dragging() {
    let mut wm = wm(two_monitors());
    open(&mut wm, 1);
    open(&mut wm, 2);
    let before = place(&mut wm, 2).rect;
    let moved = |x, y| Rect { x, y, ..before };

    // Dropped on itself: snaps back.
    let here = before.center();
    wm.drag_end(id(2), before, moved(before.x + 20, 30), here);
    assert_eq!(place(&mut wm, 2).rect, before);

    // Canceled with Escape, with the cursor over 1: nothing moves.
    wm.drag_end(id(2), before, before, Point { x: 20, y: 280 });
    assert_eq!(wm.workspaces[&1].tiling.windows(), [id(1), id(2)]);

    // Dropped on the left part of 1: goes before it.
    wm.drag_end(id(2), before, moved(5, 40), Point { x: 20, y: 280 });
    check(&mut wm);
    assert_eq!(wm.workspaces[&1].tiling.windows(), [id(2), id(1)]);

    // Dropped on the other monitor.
    let before = place(&mut wm, 2).rect;
    wm.drag_end(id(2), before, moved(1500, 40), Point { x: 1600, y: 60 });
    check(&mut wm);
    assert_eq!((workspace_of(&wm, 2), wm.focused_window()), (2, Some(id(2))));

    // Right edge dragged: that is a resize.
    let before = place(&mut wm, 1).rect;
    wm.drag_end(id(1), before, Rect { w: 600, ..before }, Point { x: 610, y: 100 });
    check(&mut wm);
    assert_eq!(place(&mut wm, 1).rect.w, 600);
}

#[test]
fn drop_hints_tell_where_tiles_go() {
    let mut wm = wm(two_monitors());
    for n in 1..=3 {
        open(&mut wm, n);
    }
    run(&mut wm, "set-layout dwindle");
    let target = place(&mut wm, 1).rect;
    let edge = Point { x: target.x + 10, y: target.center().y };
    let hint = wm.drop_hint(id(3), edge).unwrap();
    assert_eq!(hint, target.half(Direction::Left));
    let before = place(&mut wm, 3).rect;
    wm.drag_end(id(3), before, before.offset(-300, 20), edge);
    check(&mut wm);
    // Up to the gap between the two.
    let after = place(&mut wm, 3).rect;
    assert!(hint.contains_rect(&after) && hint.w - after.w <= 10, "{hint:?} {after:?}");

    // Nowhere to go: over itself, or between tiles.
    assert_eq!(wm.drop_hint(id(3), after.center()), None);
    assert_eq!(wm.drop_hint(id(3), Point { x: 2, y: 2 }), None);
    // An empty monitor, entirely.
    let hint = wm.drop_hint(id(3), RIGHT.center()).unwrap();
    assert_eq!(hint, Rect::new(1010, 10, 980, 540));
    run(&mut wm, "toggle-floating");
    assert_eq!(wm.drop_hint(id(3), RIGHT.center()), None);
}

#[test]
fn edges_follow_the_mouse() {
    let mut wm = single();
    for n in 1..=3 {
        open(&mut wm, n);
    }
    run(&mut wm, "set-layout dwindle");
    // 1 is on the left, 2 above 3 on the right. By the corner between the three.
    let (before, start) = (place(&mut wm, 3).rect, wm.layout_of(id(3)).unwrap());
    let edges = Edges::near(&before, Point { x: before.x + 5, y: before.y + 5 });
    // Out of reach, then back: only the last position counts.
    for (dx, dy) in [(-20, 10), (-2000, 900), (-100, -50)] {
        let after = edges.pull(&before, dx, dy, wm.min_size(id(3)));
        assert!(wm.resize_from(id(3), &start, before, after));
        check(&mut wm);
    }
    let after = place(&mut wm, 3).rect;
    assert!((after.x - (before.x - 100)).abs() <= 1, "{before:?} {after:?}");
    assert!((after.y - (before.y - 50)).abs() <= 1, "{before:?} {after:?}");
    assert_eq!((after.right(), after.bottom()), (before.right(), before.bottom()));

    // Between two columns, what one gets the other one loses.
    run(&mut wm, "set-layout scrolling, focus-column-last");
    let other = place(&mut wm, 2).rect;
    let (before, start) = (place(&mut wm, 3).rect, wm.layout_of(id(3)).unwrap());
    for dx in [120, -2000] {
        let after = Edges { left: true, ..Edges::default() }.pull(&before, dx, 0, SMALL);
        assert!(wm.resize_from(id(3), &start, before, after));
        check(&mut wm);
        let (now, neighbor) = (place(&mut wm, 3).rect, place(&mut wm, 2).rect);
        assert!((neighbor.right() + 10 - now.x).abs() <= 1, "{neighbor:?} {now:?}");
        assert!((now.right() - before.right()).abs() <= 1, "{before:?} {now:?}");
        assert!((neighbor.w + now.w - other.w - before.w).abs() <= 1);
    }
    assert!(wm.resize_from(
        id(3),
        &start,
        before,
        Rect::new(before.x - 80, 10, before.w + 80, before.h)
    ));
    check(&mut wm);
    let after = place(&mut wm, 3).rect;
    assert!((after.w - before.w - 80).abs() <= 1);
    assert_eq!(after.right(), before.right());

    // Something opened meanwhile: the layout is another one.
    open(&mut wm, 4);
    assert!(!wm.resize_from(id(3), &start, before, before));
    run(&mut wm, "toggle-floating");
    assert!(wm.layout_of(id(4)).is_none());
}

#[test]
fn floating_windows_land_on_the_workspace_under_them() {
    let mut wm = single();
    open_floating(&mut wm, 1);
    // The user went somewhere else while holding it.
    run(&mut wm, "focus-workspace 5");
    wm.float_dropped(id(1), Rect::new(100, 100, 300, 200));
    check(&mut wm);
    assert_eq!((workspace_of(&wm, 1), wm.focused_window()), (5, Some(id(1))));
    assert_eq!(place(&mut wm, 1).rect, Rect::new(100, 100, 300, 200));
}

#[test]
fn the_wheel_acts_on_the_monitor_under_the_mouse() {
    let mut wm = wm(two_monitors());
    wm.focus_monitor_at(RIGHT.center());
    assert_eq!(wm.focused_workspace(), 2);
    wm.focus_monitor_at(RIGHT.center());
    assert_eq!(wm.focused_workspace(), 2);
}

#[test]
fn work_area_changes_reflow() {
    let mut wm = single();
    open(&mut wm, 1);
    let mut info = monitor("A", LEFT);
    info.work.h = 500;
    info.scale = 2.0;
    assert!(wm.set_monitors(vec![info]));
    check(&mut wm);
    // Gaps follow the DPI scale.
    assert_eq!(place(&mut wm, 1).rect, Rect::new(20, 20, 470, 460));
}

#[test]
fn snapshot_describes_the_state() {
    let mut wm = wm(two_monitors());
    open(&mut wm, 1);
    open_floating(&mut wm, 2);
    let s = wm.snapshot();
    assert_eq!(s.monitors.len(), 2);
    assert_eq!(s.workspaces[0].windows, [id(1), id(2)]);
    assert_eq!(s.windows.iter().filter(|w| w.focused).count(), 1);
    assert!(s.windows.iter().all(|w| w.visible && w.rect.is_some()));
}

#[derive(Clone, Debug)]
enum Op {
    Open {
        id: i64,
        floating: bool,
        focus: bool,
        workspace: Option<u8>,
        min: i32,
    },
    Close(i64),
    Focus(i64),
    Minimize(i64),
    Unminimize(i64),
    SelfFullscreen(i64, Option<bool>),
    Drag {
        id: i64,
        dx: i32,
        dy: i32,
        dw: i32,
        x: i32,
        y: i32,
    },
    /// From the closest edges to a point, given in thousandths of the window.
    Pull {
        id: i64,
        dx: i32,
        dy: i32,
        x: i32,
        y: i32,
    },
    Monitors(u8),
    Send(i64, u8, bool),
    Options(BTreeMap<u8, WorkspaceOptions>),
    Act(Action),
}

fn workspaces() -> impl Strategy<Value = BTreeMap<u8, WorkspaceOptions>> {
    let options = (prop::option::of(1u8..5), any::<bool>()).prop_map(|(monitor, persistent)| {
        WorkspaceOptions { monitor, persistent, ..WorkspaceOptions::default() }
    });
    prop::collection::btree_map(1u8..8, options, 0..5)
}

fn action() -> impl Strategy<Value = Action> {
    let simple: Vec<Action> =
        crate::action::catalog().filter_map(|(name, _)| name.parse().ok()).collect();
    prop_oneof![
        6 => prop::sample::select(simple),
        2 => (1u8..6).prop_map(Action::FocusWorkspace),
        2 => (1u8..6).prop_map(Action::MoveToWorkspace),
        1 => (1u8..6).prop_map(Action::MoveToWorkspaceSilent),
        1 => (-0.5..0.5f64).prop_map(Action::ResizeWidth),
        1 => (-0.5..0.5f64).prop_map(Action::ResizeHeight),
    ]
}

fn op() -> impl Strategy<Value = Op> {
    let id = 0i64..12;
    prop_oneof![
        5 => (id.clone(), any::<bool>(), any::<bool>(), prop::option::weighted(0.2, 1u8..6), 1i32..1500)
            .prop_map(|(id, floating, focus, workspace, min)| Op::Open { id, floating, focus, workspace, min }),
        2 => id.clone().prop_map(Op::Close),
        2 => id.clone().prop_map(Op::Focus),
        1 => id.clone().prop_map(Op::Minimize),
        1 => id.clone().prop_map(Op::Unminimize),
        1 => (id.clone(), any::<Option<bool>>()).prop_map(|(id, s)| Op::SelfFullscreen(id, s)),
        2 => (id.clone(), -900i32..900, -500i32..500, 0..1000i32, 0..1000i32)
            .prop_map(|(id, dx, dy, x, y)| Op::Pull { id, dx, dy, x, y }),
        2 => (id.clone(), -900i32..900, -500i32..500, prop_oneof![Just(0), -300i32..300], -100i32..2200, -100i32..800)
            .prop_map(|(id, dx, dy, dw, x, y)| Op::Drag { id, dx, dy, dw, x, y }),
        1 => (0u8..8).prop_map(Op::Monitors),
        2 => (id.clone(), 0u8..6, any::<bool>()).prop_map(|(id, n, follow)| Op::Send(id, n, follow)),
        1 => workspaces().prop_map(Op::Options),
        10 => action().prop_map(Op::Act),
    ]
}

/// `PROPTEST_CASES` sets the number of cases for longer runs.
fn fuzz_config() -> ProptestConfig {
    let mut config = ProptestConfig::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = 1000;
    }
    config
}

/// The rectangles of all windows, by identifier.
fn rects(wm: &mut Wm) -> Vec<(i64, Rect)> {
    let mut all: Vec<_> = wm.arrange().into_iter().map(|p| (p.id.0, p.rect)).collect();
    all.sort_by_key(|(id, _)| *id);
    all
}

#[test]
fn windows_return_to_their_place() {
    for kind in ["scrolling", "dwindle", "master"] {
        let mut wm = single();
        run(&mut wm, &format!("set-layout {kind}"));
        for n in 1..=4 {
            open(&mut wm, n);
        }
        run(&mut wm, "resize-width -20%, consume-or-expel-left, focus-left, resize-width +10%");
        for n in 1..=4 {
            wm.focus(id(n));
            let before = rects(&mut wm);
            wm.minimize(id(n));
            check(&mut wm);
            assert_eq!(rects(&mut wm).len(), 3);
            wm.unminimize(id(n));
            check(&mut wm);
            assert_eq!((rects(&mut wm), wm.focused_window()), (before.clone(), Some(id(n))));
            run(&mut wm, "toggle-floating, toggle-floating");
            assert_eq!(rects(&mut wm), before, "{kind} {n}");
        }
        // Among those that are left, or like a new one.
        wm.minimize(id(2));
        wm.remove_window(id(1));
        wm.unminimize(id(2));
        check(&mut wm);
        wm.minimize(id(3));
        wm.remove_window(id(2));
        wm.remove_window(id(4));
        wm.unminimize(id(3));
        check(&mut wm);
        assert_eq!(visible(&mut wm), [3]);
    }
}

#[test]
fn the_previous_window() {
    let mut wm = single();
    open(&mut wm, 1);
    run(&mut wm, "focus-window-last");
    assert_eq!(wm.focused_window(), Some(id(1)));
    open(&mut wm, 2);
    run(&mut wm, "move-to-workspace 4, focus-window-last");
    assert_eq!((wm.focused_window(), wm.focused_workspace()), (Some(id(1)), 1));
    run(&mut wm, "focus-window-last");
    assert_eq!((wm.focused_window(), wm.focused_workspace()), (Some(id(2)), 4));
    // From an empty workspace, to the last one.
    run(&mut wm, "focus-workspace 7, focus-window-last");
    assert_eq!(wm.focused_window(), Some(id(2)));
    wm.minimize(id(1));
    run(&mut wm, "focus-window-last");
    assert_eq!(wm.focused_window(), Some(id(2)));
}

#[test]
fn columns_in_the_middle_and_expanded() {
    let mut wm = single();
    for n in 1..=3 {
        open(&mut wm, n);
    }
    // Two columns fill the view.
    assert_eq!(place(&mut wm, 3).rect, Rect::new(505, 10, 485, 540));
    run(&mut wm, "center-window");
    assert_eq!(place(&mut wm, 3).rect, Rect::new(257, 10, 485, 540));
    // As long as it has the focus.
    run(&mut wm, "focus-left");
    assert_eq!(place(&mut wm, 2).rect.x, 10);
    run(&mut wm, "focus-right");
    assert_eq!(place(&mut wm, 3).rect.x, 505);

    // The others that are in view keep their size.
    run(&mut wm, "resize-width -30%");
    let small = place(&mut wm, 3).rect;
    run(&mut wm, "expand-column");
    let rect = place(&mut wm, 3).rect;
    assert!(rect.w > small.w);
    assert_eq!((place(&mut wm, 2).rect.x, rect.right()), (10, 990));
    let full = rects(&mut wm);
    run(&mut wm, "expand-column");
    assert_eq!(rects(&mut wm), full);
    run(&mut wm, "reset-sizes");
    assert_eq!(place(&mut wm, 3).rect, Rect::new(505, 10, 485, 540));

    // Floating windows have their own middle.
    open_floating(&mut wm, 4);
    run(&mut wm, "center-window");
    assert_eq!(place(&mut wm, 4).rect, Rect::new(350, 180, 300, 200));

    run(&mut wm, "focus-workspace 2, set-layout dwindle");
    open(&mut wm, 5);
    open(&mut wm, 6);
    let half = rects(&mut wm);
    run(&mut wm, "resize-width +20%, center-window, expand-column");
    assert_ne!(rects(&mut wm), half);
    run(&mut wm, "reset-sizes");
    assert_eq!(rects(&mut wm), half);
}

#[test]
fn smart_gaps() {
    let mut wm =
        Wm::new(LayoutOptions { smart_gaps: true, ..options() }, vec![monitor("A", LEFT)]).unwrap();
    let work = Rect { h: 560, ..LEFT };
    open(&mut wm, 1);
    // Half of the width is not everything.
    assert!(!place(&mut wm, 1).bare);
    run(&mut wm, "maximize-column");
    let p = place(&mut wm, 1);
    assert_eq!((p.rect, p.bare), (work, true));
    open_floating(&mut wm, 2);
    assert!(place(&mut wm, 1).bare && !place(&mut wm, 2).bare);
    run(&mut wm, "switch-focus-floating, toggle-fullscreen");
    assert_eq!((place(&mut wm, 1).rect, place(&mut wm, 1).bare), (LEFT, false));
    run(&mut wm, "toggle-fullscreen, set-layout dwindle");
    assert_eq!(place(&mut wm, 1).rect, work);
    open(&mut wm, 3);
    check(&mut wm);
    assert!(!place(&mut wm, 1).bare);
    assert_eq!(place(&mut wm, 1).rect, Rect::new(10, 10, 485, 540));
}

proptest! {
    #![proptest_config(fuzz_config())]

    #[test]
    fn leaving_and_coming_back_changes_nothing(
        layout in prop::sample::select(vec!["scrolling", "dwindle", "master"]),
        actions in prop::collection::vec(prop::sample::select(vec![
            "focus-left", "focus-right", "focus-up", "move-left", "move-down", "toggle-split",
            "consume-or-expel-left", "consume-or-expel-right", "resize-width +10%",
            "resize-height -10%", "maximize-column", "focus-column-first",
        ]), 0..15),
        opened in 2i64..7,
        chosen in 1i64..7,
    ) {
        let mut wm = single();
        run(&mut wm, &format!("set-layout {layout}"));
        for n in 1..=opened {
            open(&mut wm, n);
            for action in actions.iter().skip(n as usize).step_by(opened as usize) {
                run(&mut wm, action);
            }
        }
        let n = chosen.min(opened);
        wm.focus(id(n));
        let order = wm.workspaces[&1].tiling.windows();
        let before = rects(&mut wm);
        for minimize in [true, false] {
            if minimize {
                wm.minimize(id(n));
                check(&mut wm);
                wm.unminimize(id(n));
                check(&mut wm);
            } else {
                run(&mut wm, "toggle-floating, toggle-floating");
            }
            prop_assert_eq!(&wm.workspaces[&1].tiling.windows(), &order);
            if layout != "scrolling" {
                for ((_, a), (_, b)) in before.iter().zip(rects(&mut wm)) {
                    // Proportions are not exact.
                    let close = |a: i32, b: i32| (a - b).abs() <= 1;
                    prop_assert!(close(a.x, b.x) && close(a.y, b.y), "{a:?} {b:?}");
                    prop_assert!(close(a.right(), b.right()) && close(a.bottom(), b.bottom()));
                }
            }
        }
    }

    #[test]
    fn invariants_hold_after_anything(
        smart_gaps: bool,
        default in prop::sample::select(vec![
            LayoutKind::Scrolling, LayoutKind::Dwindle, LayoutKind::Master,
        ]),
        workspaces in workspaces(),
        ops in prop::collection::vec(op(), 1..60),
    ) {
        let all = [
            monitor("A", LEFT),
            monitor("B", RIGHT),
            MonitorInfo { scale: 1.5, ..monitor("C", Rect::new(200, -900, 1600, 900)) },
        ];
        let options = LayoutOptions { smart_gaps, default, workspaces, ..options() };
        let mut wm = Wm::new(options.clone(), all.to_vec()).unwrap();
        check(&mut wm);
        for op in ops {
            match op {
                Op::Open { id: n, floating, focus, workspace, min } => wm.add_window(NewWindow {
                    floating,
                    focus,
                    target: workspace.map_or(Target::Focused, Target::Workspace),
                    min_size: Size { w: min, h: min / 2 },
                    ..new_window(n)
                }),
                Op::Close(n) => wm.remove_window(id(n)),
                Op::Focus(n) => wm.focus(id(n)),
                Op::Minimize(n) => wm.minimize(id(n)),
                Op::Unminimize(n) => wm.unminimize(id(n)),
                Op::SelfFullscreen(n, state) => wm.set_self_fullscreen(id(n), state.map(|app| {
                    if app { Fullscreen::App } else { Fullscreen::Maximized }
                })),
                Op::Drag { id: n, dx, dy, dw, x, y } => {
                    if let Some(p) = wm.arrange().into_iter().find(|p| p.id == id(n)) {
                        let r = p.rect;
                        if p.visibility == Visibility::Visible {
                            let after = Rect::new(r.x + dx, r.y + dy, (r.w + dw).max(1), r.h);
                            if p.floating {
                                wm.float_moved(p.id, after);
                            } else {
                                wm.drag_end(p.id, r, after, Point { x, y });
                            }
                        }
                    }
                }
                Op::Pull { id: n, dx, dy, x, y } => {
                    if let Some(p) = wm.arrange().into_iter().find(|p| p.id == id(n)) {
                        let r = p.rect;
                        let from = Point { x: r.x + r.w * x / 1000, y: r.y + r.h * y / 1000 };
                        let after = Edges::near(&r, from).pull(&r, dx, dy, wm.min_size(p.id));
                        if let Some(start) = wm.layout_of(p.id) {
                            prop_assert!(wm.resize_from(p.id, &start, r, after));
                            check(&mut wm);
                            // Always from the same place.
                            let once = wm.arrange();
                            prop_assert!(wm.resize_from(p.id, &start, r, after));
                            prop_assert_eq!(once, wm.arrange());
                        } else if p.floating {
                            wm.float_dropped(p.id, after);
                        }
                    }
                }
                Op::Monitors(mask) => {
                    let some = (0..3).filter(|i| mask & (1 << i) != 0).map(|i| all[i].clone());
                    wm.set_monitors(some.collect());
                }
                Op::Send(n, to, follow) => wm.send(id(n), to, follow),
                Op::Options(workspaces) => {
                    wm.set_options(LayoutOptions { workspaces, ..options.clone() });
                }
                Op::Act(action) => { wm.run(&action); }
            }
            check(&mut wm);
        }
    }
}

#[test]
fn workspaces_are_above_each_other() {
    let mut wm = single();
    open(&mut wm, 1);
    run(&mut wm, "focus-workspace 3");
    open(&mut wm, 3);
    run(&mut wm, "focus-workspace 2");
    open(&mut wm, 2);
    let away = |wm: &mut Wm| [1, 2, 3].map(|n| place(wm, n).away);
    assert_eq!(away(&mut wm), [Some(-600), None, Some(600)]);
    run(&mut wm, "focus-workspace 1");
    assert_eq!(away(&mut wm), [None, Some(600), Some(600)]);
    // What covers the monitor does not move.
    run(&mut wm, "toggle-fullscreen, focus-workspace 3");
    assert_eq!(away(&mut wm), [None, Some(-600), None]);
}

#[test]
fn windows_do_not_slide_over_another_monitor() {
    let above = Rect::new(0, -600, 1000, 600);
    let mut wm = wm(vec![monitor("A", LEFT), monitor("B", above)]);
    open(&mut wm, 1);
    run(&mut wm, "focus-workspace 3");
    open(&mut wm, 3);
    // Upwards, there is a monitor.
    assert_eq!(place(&mut wm, 1).away, None);
    run(&mut wm, "focus-workspace 1");
    assert_eq!(place(&mut wm, 3).away, Some(600));
}

#[test]
fn windows_do_not_slide_next_to_a_monitor_with_another_scale() {
    // Out of sight above A, a window would be closer to B.
    let mut b = monitor("B", Rect::new(1000, -500, 1000, 600));
    let mut wm1 = wm(vec![monitor("A", LEFT), b.clone()]);
    b.scale = 1.5;
    let mut wm2 = wm(vec![monitor("A", LEFT), b]);
    for (wm, away) in [(&mut wm1, Some(-600)), (&mut wm2, None)] {
        open(wm, 1);
        open(wm, 2);
        run(wm, "focus-workspace 3");
        assert_eq!(place(wm, 2).away, away);
    }
}
