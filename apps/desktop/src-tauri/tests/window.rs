#[test]
fn no_config_has_tauri_create_the_window_before_setup() {
    for (name, config) in [
        ("tauri.conf.json", include_str!("../tauri.conf.json")),
        (
            "tauri.bench.conf.json",
            include_str!("../tauri.bench.conf.json"),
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
