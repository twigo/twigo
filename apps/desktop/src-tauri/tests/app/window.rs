#[test]
fn no_config_has_tauri_create_the_window_before_setup() {
    for (name, config) in [
        ("tauri.conf.json", include_str!("../../tauri.conf.json")),
        (
            "tauri.bench.conf.json",
            include_str!("../../tauri.bench.conf.json"),
        ),
    ] {
        let config: serde_json::Value = serde_json::from_str(config).unwrap();
        let windows = config["app"]["windows"].as_array().unwrap();
        assert!(!windows.is_empty(), "{name} configures the window");
        for window in windows {
            assert_eq!(window["create"], false, "{name} creates {window}");
        }
    }
}

#[test]
fn setup_builds_the_window_after_the_log_and_the_app_state_and_before_the_core_starts_its_duties() {
    let main = include_str!("../../src/main.rs");
    let from = main.find(".setup(").expect("main.rs has a setup");
    let setup = &main[from..main.find(".invoke_handler(").expect("and a handler")];
    let at = |step: &str| {
        setup
            .find(step)
            .unwrap_or_else(|| panic!("setup has {step}"))
    };
    let steps = [
        "Log::start(",
        "app.manage(App {",
        "main_window::build(app)?",
        "core.start(",
    ];
    for pair in steps.windows(2) {
        assert!(at(pair[0]) < at(pair[1]), "{} before {}", pair[0], pair[1]);
    }
}
