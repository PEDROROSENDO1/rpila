//! Hidden windows are suspended: a Wayland window shown on no output for
//! 3 s is told (xdg_toplevel's `suspended`), and told at once when it shows
//! again; one a capture shows, or the switcher previews, isn't hidden.

mod common;

use common::client::states;
use common::*;
use std::time::{Duration, Instant};

/// A window hidden for a while (on another workspace, minimized, covered by
/// an opaque one) is told it's suspended, and told at once when it shows
/// again.
#[test]
fn a_window_hidden_for_a_while_is_suspended_until_it_shows_again() {
    let mut pila = TestPila::start();
    let client = pila.client();
    let window = client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    let suspended = |s: &Value| window_in(s, "a").is_some_and(|w| w["suspended"] == true);

    // On another workspace.
    pila.combo("Super+2");
    pila.stays("not at once", Duration::from_secs(2), |s| !suspended(s));
    pila.wait("suspended", suspended);
    client.wait("told", |s| {
        s.windows[window.0]
            .configures
            .last()
            .is_some_and(|c| c.has(states::SUSPENDED))
    });
    pila.combo("Super+1");
    let shown = Instant::now();
    pila.wait("shown", |s| !suspended(s));
    client.wait("told", |s| {
        s.windows[window.0]
            .configures
            .last()
            .is_some_and(|c| !c.has(states::SUSPENDED))
    });
    assert!(
        shown.elapsed() < Duration::from_secs(1),
        "{:?}",
        shown.elapsed()
    );

    // Minimized.
    pila.combo("Super+n");
    pila.wait("suspended minimized", suspended);
    let id = pila.window("a")["id"].as_str().unwrap().to_string();
    assert!(pila.msg(&["focus", &id]).status.success());
    pila.wait("shown again", |s| !suspended(s));

    // Covered by an opaque window.
    client.window("cover").maximized().create();
    pila.wait_focus("cover");
    pila.wait("suspended covered", suspended);
    pila.combo("Super+n");
    pila.wait("uncovered", |s| !suspended(s));
}

/// A window the switcher previews isn't hidden, even one that isn't
/// selected (a selected one is shown in place anyway).
#[test]
fn a_window_the_switcher_previews_is_not_suspended() {
    let mut pila = TestPila::start();
    let client = pila.client();
    client.window("a").size(300, 200).create();
    pila.wait_focus("a");
    let suspended = |s: &Value| window_in(s, "a").is_some_and(|w| w["suspended"] == true);
    pila.combo("Super+n");
    client.window("b").size(300, 200).create();
    pila.wait_focus("b");
    client.window("c").size(300, 200).create();
    pila.wait_focus("c");
    pila.wait("suspended minimized", suspended);
    // c, b, a: Tab selects b.
    pila.key_press("Super");
    pila.key("Tab");
    pila.wait("the switcher, b selected", |s| {
        let tiles = &s["switcher_view"]["tiles"];
        tiles.as_array().is_some_and(|t| t.len() == 3)
            && tiles
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["app_id"] == "b" && t["selected"] == true)
    });
    pila.wait("previewed", |s| !suspended(s));
    pila.key_release("Super");
}
