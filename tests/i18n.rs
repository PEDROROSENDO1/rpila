//! Pila's own text in the user's language (`i18n.rs`): the language the
//! locale variables ask for, Pila's own or `[environment]`'s, at startup and
//! on a reload; English where there's no catalog, and in the log.

mod common;

use common::*;

fn spanish() -> Vec<(String, String)> {
    vec![("LANG".into(), "es_AR.UTF-8".into())]
}

#[test]
fn pilas_text_is_in_the_locales_language() {
    // A file with a mistake: the notification at startup says so.
    let mut pila = TestPila::start_with(Options {
        config: "[[window-rule]]\nno-such-field = 1\n".into(),
        env: spanish(),
        ..Options::default()
    });
    pila.wait_log("summary=\"Configuración no válida; se usan los valores predeterminados\"");
    // The log itself stays in English.
    pila.wait_log("language of Pila's own text language=\"es\"");

    // A panel: the cheatsheet, as drawn.
    pila.combo("Super+Shift+slash");
    let state = pila.wait("shown", |s| s["shortcuts_view"]["shown"] == true);
    let view = &state["shortcuts_view"];
    assert_eq!(view["heading"], "Atajos", "{view}");
    let rows = view["rows"].as_array().unwrap();
    assert!(
        rows.contains(&serde_json::json!(["Super+Return", "Terminal"])),
        "{view}"
    );
    assert!(
        rows.contains(&serde_json::json!(["Super+arrastrar", "Mover una ventana"])),
        "{view}"
    );
    assert_eq!(
        view["sections"],
        serde_json::json!(["Ventanas", "Espacios de trabajo", "Ratón", "Pila"]),
        "{view}"
    );
}

#[test]
fn english_first_in_language_or_a_c_locale_keeps_english() {
    let mut pila = TestPila::start_with(Options {
        config: "[[window-rule]]\nno-such-field = 1\n".into(),
        env: vec![
            ("LANG".into(), "es_AR.UTF-8".into()),
            ("LANGUAGE".into(), "en_GB:es".into()),
        ],
        ..Options::default()
    });
    pila.wait_log("summary=\"Invalid config, using the defaults\"");

    let mut pila = TestPila::start_with(Options {
        config: "[[window-rule]]\nno-such-field = 1\n".into(),
        env: vec![
            ("LANG".into(), "es_AR.UTF-8".into()),
            ("LC_ALL".into(), "C".into()),
        ],
        ..Options::default()
    });
    pila.wait_log("summary=\"Invalid config, using the defaults\"");
}

#[test]
fn the_environment_sections_locale_is_pilas_too_and_a_reload_applies_it() {
    let mut pila = TestPila::start();
    // The programs Pila starts get it, and Pila takes it up.
    pila.write_config("[environment]\nLANG = \"es_ES.UTF-8\"\n");
    pila.wait_log("summary=\"Configuración recargada\"");
    pila.combo("Super+Shift+slash");
    let state = pila.wait("shown", |s| s["shortcuts_view"]["shown"] == true);
    assert_eq!(state["shortcuts_view"]["heading"], "Atajos");
    pila.combo("Escape");
    pila.wait("hidden", |s| s["shortcuts_view"]["shown"] == false);

    // Removed: Pila's own LANG (C.UTF-8 here) again, English.
    pila.write_config("");
    pila.wait_log("summary=\"Config reloaded\"");
    pila.combo("Super+Shift+slash");
    let state = pila.wait("shown", |s| s["shortcuts_view"]["shown"] == true);
    assert_eq!(state["shortcuts_view"]["heading"], "Shortcuts");
}
