use std::time::Duration;

use serde::Deserialize;
use twigo_ipc::{ColorTheme, ContextSettings, ForwardsOnStart, Placed, TextRange, UserRule};

use super::jsonc::Places;
use super::layers::{CLOSED, Fault, Place};
use super::*;
use crate::testing::{TestCore, next, until};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Case {
    name: String,
    text: String,
    problems: Vec<ErrorCode>,
    schema: Option<bool>,
    reader_alone: Option<String>,
}

#[derive(Deserialize)]
struct Cases {
    cases: Vec<Case>,
}

fn codes(text: &str) -> Vec<ErrorCode> {
    match layers::read(text) {
        Err(_) => vec![ErrorCode::SettingsUnreadable],
        Ok((_, faults)) if faults.is_empty() => Vec::new(),
        Ok(_) => vec![ErrorCode::SettingsInvalid],
    }
}

#[test]
fn the_reader_and_the_schema_agree_on_every_case() {
    let Cases { cases } =
        serde_json::from_str(include_str!("../../tests/cases/settings-cases.json")).unwrap();
    let validator = jsonschema::draft202012::new(&Settings::schema()).unwrap();
    for case in cases {
        let name = &case.name;
        assert_eq!(codes(&case.text), case.problems, "{name}");
        let judged = match jsonc::parse(&case.text) {
            Ok(Some(root)) => Some(validator.is_valid(&jsonc::value(&root))),
            Ok(None) | Err(_) => None,
        };
        assert_eq!(judged, case.schema, "{name}");
        let clean = case.problems.is_empty();
        match (judged, &case.reader_alone) {
            (Some(accepted), None) => assert_eq!(accepted, clean, "{name}"),
            (Some(accepted), Some(_)) => assert!(accepted && !clean, "{name}"),
            (None, Some(_)) => assert!(!clean, "{name}"),
            (None, None) => {}
        }
    }
}

fn faults(text: &str) -> Vec<Place> {
    let (_, faults) = layers::read(text).unwrap();
    faults
        .into_iter()
        .map(|Fault { place, .. }| place)
        .collect()
}

#[test]
fn each_key_is_read_on_its_own_and_sections_set_theirs_over_the_top_in_the_file_s_order() {
    let text = r#"{
        "list.flash": "no",
        "workbench.colorTheme": "dark",
        "forwards.onStart": "stopped",
        "[context:prod-*]": {"forwards.onStart": "none", "terminal.usePolicyProxy": true},
        "[context:prod-eu]": {"forwards.onStart": "restore"},
        "[context:*-eu]": {"forwards.onStart": 1},
        "mystery": true
    }"#;
    let (layers, _) = layers::read(text).unwrap();
    assert_eq!(
        layers.top,
        Settings {
            context: ContextSettings {
                terminal_use_policy_proxy: false,
                forwards_on_start: ForwardsOnStart::Stopped,
            },
            workbench_color_theme: ColorTheme::Dark,
            list_flash: true,
        }
    );
    assert_eq!(
        faults(text),
        [Place::Unfit, Place::Unfit, Place::UnknownKey]
    );
    let of = |context| layers.for_context(context);
    assert_eq!(
        of("prod-us").settings,
        ContextSettings {
            terminal_use_policy_proxy: true,
            forwards_on_start: ForwardsOnStart::None,
        }
    );
    assert_eq!(
        of("prod-eu").settings.forwards_on_start,
        ForwardsOnStart::Restore,
        "the later section wins"
    );
    assert_eq!(of("dev").settings, layers.top.context);
    assert!(
        ["prod-us", "prod-eu", "dev"]
            .iter()
            .all(|context| !of(context).unreadable)
    );

    assert_eq!(
        faults(
            r#"{"[context:Prod-*]": {"list.flash": false, "forwards.onStart": "none"}, "[context:p[]": {}, "[context:x]": 1}"#
        ),
        [Place::SectionKey, Place::Glob, Place::NotASection]
    );
    let (cased, _) = layers::read(r#"{"[context:Prod-*]": {"forwards.onStart": "none"}}"#).unwrap();
    assert_eq!(
        cased.for_context("prod-a").settings.forwards_on_start,
        ForwardsOnStart::Restore,
        "a glob matches by case"
    );
}

#[test]
fn the_proxy_setting_reads_true_wherever_its_value_cannot_be_read() {
    let unreadable = |text: &str, context: &str| {
        let (layers, _) = layers::read(text).unwrap();
        layers.for_context(context).unreadable
    };
    assert!(unreadable(r#"{"terminal.usePolicyProxy": "yes"}"#, "dev"));
    assert!(!unreadable(r#"{"forwards.onStart": "paused"}"#, "dev"));
    let section = r#"{"[context:prod-*]": {"terminal.usePolicyProxy": 1}}"#;
    assert!(unreadable(section, "prod-eu"));
    assert!(!unreadable(section, "dev"), "only where the glob matches");
    assert!(unreadable(
        r#"{"[context:prod-[a]": {"terminal.usePolicyProxy": true}}"#,
        "dev"
    ));
    assert!(
        !unreadable(
            r#"{"[context:prod-[a]": {"terminal.usePolicyProxy": false}}"#,
            "dev"
        ),
        "a section that could only turn it off"
    );

    let (layers, _) = layers::read(r#"{"forwards.onStart": "none"}"#).unwrap();
    let kept = layers.closed().for_context("dev");
    assert!(kept.unreadable);
    assert_eq!(kept.settings.forwards_on_start, ForwardsOnStart::None);
}

#[test]
fn the_closed_key_is_the_terminal_s_proxy_setting() {
    let on = serde_json::to_value(ContextSettings {
        terminal_use_policy_proxy: true,
        ..ContextSettings::default()
    })
    .unwrap();
    let off = serde_json::to_value(ContextSettings::default()).unwrap();
    let changed: Vec<_> = on
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, value)| off[key.as_str()] != **value)
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(changed, [CLOSED]);
}

#[test]
fn places_count_utf16_units_and_end_a_line_at_each_kind_of_ending() {
    let text = "a\r\nб🙂\rc\nd";
    let places = Places::of(text);
    let byte = |found: &str| text.find(found).unwrap();
    assert_eq!(places.at(byte("б")), (2, 1));
    assert_eq!(places.at(byte("\r")), (1, 2));
    assert_eq!(places.at(byte("c")), (3, 1));
    assert_eq!(places.at(byte("d")), (4, 1));
    assert_eq!(places.at(byte("\rc")), (2, 4), "б is one unit and 🙂 two");
    assert_eq!(
        places.span(jsonc_parser::common::Range {
            start: byte("б"),
            end: byte("c"),
        }),
        TextRange { start: 3, end: 7 }
    );
}

fn span(text: &str, found: &str) -> TextRange {
    let start = text.find(found).unwrap();
    let units = |bytes: &str| u32::try_from(bytes.encode_utf16().count()).unwrap();
    TextRange {
        start: units(&text[..start]),
        end: units(&text[..start + found.len()]),
    }
}

#[test]
fn the_rules_come_in_the_file_s_order_with_their_places_in_utf16_units() {
    let text = "// клавіші 🙂\n[\n  {\"key\": \"cmd+k\", \"command\": \"workbench.open\", \"when\": \"listFocus\", \"args\": {\"a\": [1]}},\n  {\"command\": \"-workbench.close\"},\n]";
    let (rules, problems, left_out) = keybindings::read(text);
    assert_eq!(problems, []);
    assert_eq!(left_out, 0);
    assert_eq!(
        rules,
        [
            UserRule {
                span: span(
                    text,
                    "{\"key\": \"cmd+k\", \"command\": \"workbench.open\", \"when\": \"listFocus\", \"args\": {\"a\": [1]}}"
                ),
                key: Some(Placed {
                    value: "cmd+k".to_owned(),
                    span: span(text, "\"cmd+k\""),
                }),
                command: Placed {
                    value: "workbench.open".to_owned(),
                    span: span(text, "\"workbench.open\""),
                },
                when: Some(Placed {
                    value: "listFocus".to_owned(),
                    span: span(text, "\"listFocus\""),
                }),
                args: Some(serde_json::json!({"a": [1]})),
            },
            UserRule {
                span: span(text, "{\"command\": \"-workbench.close\"}"),
                key: None,
                command: Placed {
                    value: "-workbench.close".to_owned(),
                    span: span(text, "\"-workbench.close\""),
                },
                when: None,
                args: None,
            },
        ]
    );
    assert_ne!(
        rules[0].span.start as usize,
        text.find("{\"key\"").unwrap(),
        "units, not bytes"
    );
}

#[test]
fn a_rule_rust_cannot_read_is_left_out_and_said_where() {
    let text = r#"[1, {"key": "a"}, {"key": "a", "command": 2}, {"command": "x"}, {"key": "a", "command": "x", "with": 1}, {"key": "a", "command": "x", "when": true}, {"key": "a", "comand": "x"}, {"key": "b", "command": "y"}]"#;
    let (rules, problems, left_out) = keybindings::read(text);
    assert_eq!(left_out, 7, "rules, not problems");
    assert_eq!(
        rules
            .iter()
            .map(|rule| rule.command.value.as_str())
            .collect::<Vec<_>>(),
        ["y"]
    );
    let places: Vec<_> = problems
        .iter()
        .map(|problem| (problem.code, problem.span))
        .collect();
    let invalid = |found| (ErrorCode::KeybindingsInvalid, span(text, found));
    assert_eq!(
        places,
        [
            invalid("1"),
            invalid(r#"{"key": "a"}"#),
            invalid("2"),
            invalid(r#"{"command": "x"}"#),
            invalid(r#""with""#),
            invalid("true"),
            invalid(r#""comand""#),
            invalid(r#"{"key": "a", "comand": "x"}"#),
        ]
    );
}

#[test]
fn a_keybindings_file_that_does_not_parse_or_is_no_list_has_no_rules() {
    let (rules, problems, _) = keybindings::read(r#"[{"key": 'a', "command": "x"}]"#);
    assert!(rules.is_empty());
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].code, ErrorCode::KeybindingsUnreadable);
    assert_eq!(problems[0].span.start, 9);
    let (rules, problems, _) = keybindings::read(r#"{"key": "a", "command": "x"}"#);
    assert!(rules.is_empty());
    assert_eq!(problems[0].code, ErrorCode::KeybindingsUnreadable);
    assert_eq!(
        keybindings::read(" // none yet\n"),
        (Vec::new(), Vec::new(), 0)
    );
    let text = "// a\tb\n[{\"key\": \"a\tb\", \"command\": \"x\"}]";
    let (rules, problems, _) = keybindings::read(text);
    assert!(rules.is_empty());
    assert_eq!(
        problems
            .iter()
            .map(|problem| (problem.code, problem.span))
            .collect::<Vec<_>>(),
        [(
            ErrorCode::KeybindingsUnreadable,
            TextRange { start: 18, end: 19 }
        )],
        "a raw tab in a string, not in a comment"
    );
}

fn write(dir: &Path, file: &str, text: &str) {
    fs::write(dir.join(file), text).unwrap();
}

fn reported(files: &UserFiles, code: ErrorCode) -> Option<String> {
    let reported = files
        .reported
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    [&reported.unreadable, &reported.invalid]
        .into_iter()
        .flatten()
        .find(|problem| problem.code == code)
        .map(|problem| problem.message.clone())
}

#[test]
fn a_settings_file_that_cannot_be_read_keeps_the_last_values_with_the_proxy_closed_and_says_where()
{
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "settings.json", "{\n  // broken\n  oops\n}");
    let files = UserFiles::open(dir.path().to_owned());
    let dev = || files.for_context("dev");
    assert_eq!(
        dev(),
        ForContext {
            settings: ContextSettings::default(),
            unreadable: true,
        },
        "the defaults at start"
    );
    let words = reported(&files, ErrorCode::SettingsUnreadable).unwrap();
    assert!(
        words.contains("does not parse at line 3, column 3"),
        "{words}"
    );
    assert!(
        !words.contains("oops") && !words.contains("broken"),
        "{words}"
    );

    let take = |text: &str| {
        write(dir.path(), "settings.json", text);
        files.take(UserFile::Settings, load(&dir.path().join("settings.json")));
    };
    take(r#"{"forwards.onStart": "stopped"}"#);
    assert_eq!(reported(&files, ErrorCode::SettingsUnreadable), None);
    assert!(!dev().unreadable);
    take(r#"{"forwards.onStart": "none""#);
    assert_eq!(
        dev(),
        ForContext {
            settings: ContextSettings {
                terminal_use_policy_proxy: false,
                forwards_on_start: ForwardsOnStart::Stopped,
            },
            unreadable: true,
        },
        "the last values read, with the proxy closed"
    );
    assert!(reported(&files, ErrorCode::SettingsUnreadable).is_some());

    take("{\"list.flash\": \"no\",\n \"mystery\": 1, \"a\": 1, \"b\": 1, \"c\": 1}");
    assert_eq!(reported(&files, ErrorCode::SettingsUnreadable), None);
    let words = reported(&files, ErrorCode::SettingsInvalid).unwrap();
    assert_eq!(
        words,
        "settings.json has a value that does not fit its key at line 1, column 16, a key Twigo does not know at line 2, column 2, a key Twigo does not know at line 2, column 16, and 2 more, which Twigo leaves out."
    );
    assert!(!dev().unreadable);
    take(r#"{"list.flash": false}"#);
    assert_eq!(reported(&files, ErrorCode::SettingsInvalid), None);

    fs::remove_file(dir.path().join("settings.json")).unwrap();
    fs::create_dir(dir.path().join("settings.json")).unwrap();
    files.take(UserFile::Settings, load(&dir.path().join("settings.json")));
    let words = reported(&files, ErrorCode::SettingsUnreadable).unwrap();
    assert!(
        words.starts_with("settings.json cannot be read ("),
        "{words}"
    );
    assert!(dev().unreadable);
    fs::remove_dir(dir.path().join("settings.json")).unwrap();
    files.take(UserFile::Settings, load(&dir.path().join("settings.json")));
    assert_eq!(reported(&files, ErrorCode::SettingsUnreadable), None);
    assert_eq!(
        *files.layers.borrow(),
        Layers::default(),
        "a missing file sets nothing"
    );
}

#[test]
fn a_leading_byte_order_mark_is_dropped_and_places_count_from_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let settings = r#"{"list.flash": false}"#;
    let keybindings = r#"[{"key": "a", "command": "x"}]"#;
    let marked = |text: &str| format!("\u{feff}{text}");
    write(dir.path(), "settings.json", &marked(settings));
    write(dir.path(), "keybindings.json", &marked(keybindings));
    let files = UserFiles::open(dir.path().to_owned());

    assert!(!files.layers.borrow().top.list_flash);
    assert_eq!(*files.reported.lock().unwrap(), Problems::default());
    assert_eq!(
        *files.settings_text.borrow(),
        Some(Content {
            text: settings.to_owned(),
            version: version(marked(settings).as_bytes()),
        }),
        "the text as the editor's model holds it, the version of the bytes"
    );
    let rules = files.keybindings.borrow();
    assert_eq!(rules.problems, []);
    assert_eq!(
        rules.rules[0].span,
        span(keybindings, r#"{"key": "a", "command": "x"}"#)
    );
}

#[test]
fn a_save_writes_back_the_byte_order_mark_the_file_began_with() {
    let dir = tempfile::tempdir().unwrap();
    let marked = "\u{feff}{}";
    write(dir.path(), "settings.json", marked);
    let files = UserFiles::open(dir.path().to_owned());
    let saved = files
        .save(SaveUserFile {
            file: UserFile::Settings,
            text: r#"{"list.flash": false}"#.to_owned(),
            base: Some(version(marked.as_bytes())),
        })
        .unwrap();
    let on_disk = fs::read(dir.path().join("settings.json")).unwrap();
    assert_eq!(on_disk, "\u{feff}{\"list.flash\": false}".as_bytes());
    assert_eq!(saved.version, version(&on_disk));
}

#[test]
fn a_save_sends_what_it_wrote_so_the_old_bytes_put_back_before_the_next_read_are_sent() {
    let dir = tempfile::tempdir().unwrap();
    let old = r#"{"list.flash": false}"#;
    write(dir.path(), "settings.json", old);
    let files = UserFiles::open(dir.path().to_owned());
    let mut texts = files.settings_text.subscribe();
    let text = |texts: &mut watch::Receiver<Option<Content>>| {
        texts
            .borrow_and_update()
            .as_ref()
            .map(|content| (content.text.clone(), content.version))
    };

    let saved = files
        .save(SaveUserFile {
            file: UserFile::Settings,
            text: "{}".to_owned(),
            base: Some(version(old.as_bytes())),
        })
        .unwrap();
    assert!(texts.has_changed().unwrap());
    assert_eq!(text(&mut texts), Some(("{}".to_owned(), saved.version)));

    write(dir.path(), "settings.json", old);
    assert_eq!(files.read(), Read::Taken);
    assert!(texts.has_changed().unwrap());
    assert_eq!(
        text(&mut texts),
        Some((old.to_owned(), version(old.as_bytes())))
    );
}

#[cfg(unix)]
#[test]
fn a_file_behind_a_link_whose_end_is_missing_cannot_be_read_while_a_missing_one_holds_nothing() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let (config, dotfiles) = (root.path().join("config"), root.path().join("dotfiles"));
    fs::create_dir(&config).unwrap();
    fs::create_dir(&dotfiles).unwrap();
    write(
        &dotfiles,
        "settings.json",
        r#"{"terminal.usePolicyProxy": true, "forwards.onStart": "stopped"}"#,
    );
    write(
        &dotfiles,
        "keybindings.json",
        r#"[{"key": "a", "command": "x"}]"#,
    );
    for file in FILES {
        symlink(dotfiles.join(name(file)), config.join(name(file))).unwrap();
    }
    let files = UserFiles::open(config.clone());
    let take = || {
        for file in FILES {
            files.take(file, load(&files.path(file)));
        }
    };
    let set = ContextSettings {
        terminal_use_policy_proxy: true,
        forwards_on_start: ForwardsOnStart::Stopped,
    };
    let root_words = root.path().to_str().unwrap();
    let unreadable = || {
        let reported = files.reported.lock().unwrap();
        let keybindings = files.keybindings.borrow();
        let words: Vec<_> = reported
            .unreadable
            .iter()
            .map(|problem| &problem.message)
            .chain(keybindings.problems.iter().map(|problem| &problem.message))
            .collect();
        assert!(
            words.iter().all(|words| !words.contains(root_words)),
            "{words:?}"
        );
        (
            files.for_context("dev"),
            reported.unreadable.as_ref().map(|problem| problem.code),
            keybindings.rules.len(),
            keybindings
                .problems
                .iter()
                .map(|problem| problem.code)
                .collect::<Vec<_>>(),
        )
    };

    fs::remove_dir_all(&dotfiles).unwrap();
    take();
    let closed = (
        ForContext {
            settings: set.clone(),
            unreadable: true,
        },
        Some(ErrorCode::SettingsUnreadable),
        0,
        vec![ErrorCode::KeybindingsUnreadable],
    );
    assert_eq!(unreadable(), closed, "a link to a file");

    fs::remove_dir_all(&config).unwrap();
    symlink("dotfiles", &config).unwrap();
    take();
    assert_eq!(unreadable(), closed, "a link to a directory");

    fs::remove_file(&config).unwrap();
    take();
    assert_eq!(
        unreadable(),
        (
            ForContext {
                settings: ContextSettings::default(),
                unreadable: false,
            },
            None,
            0,
            Vec::new(),
        ),
        "no file at all"
    );
}

#[test]
fn a_text_with_no_value_is_torn_until_it_reads_the_same_again_and_then_sets_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let settings =
        "// mine\n{\"terminal.usePolicyProxy\": true, \"forwards.onStart\": \"stopped\"}";
    let keybindings = "// mine\n[{\"key\": \"a\", \"command\": \"x\"}]";
    write(dir.path(), "settings.json", settings);
    write(dir.path(), "keybindings.json", keybindings);
    let files = UserFiles::open(dir.path().to_owned());
    let read = |settings: &str, keybindings: &str| {
        write(dir.path(), "settings.json", settings);
        write(dir.path(), "keybindings.json", keybindings);
        files.read()
    };
    let dev = || files.for_context("dev");
    let rules = || files.keybindings.borrow().rules.len();

    for cut in ["", "// mine\n", "// mine\n{\"terminal.usePolicyProxy\": tr"] {
        assert!(matches!(read(cut, cut), Read::Torn(_)), "{cut:?}");
        assert!(dev().settings.terminal_use_policy_proxy, "{cut:?}");
        assert_eq!(
            dev().settings.forwards_on_start,
            ForwardsOnStart::Stopped,
            "{cut:?}"
        );
        assert_eq!(rules(), 1, "{cut:?}");
        assert_eq!(read(settings, keybindings), Read::Taken);
    }

    assert!(matches!(read("// mine\n", "// mine\n"), Read::Torn(_)));
    assert_eq!(
        read("// mine\n", "// mine\n"),
        Read::Taken,
        "a write that stops after its truncate"
    );
    assert_eq!(
        dev(),
        ForContext {
            settings: ContextSettings::default(),
            unreadable: false,
        }
    );
    assert_eq!(*files.reported.lock().unwrap(), Problems::default());
    assert_eq!(
        *files.keybindings.borrow(),
        KeybindingsFile {
            version: Some(version(b"// mine\n")),
            rules: Vec::new(),
            problems: Vec::new(),
            left_out: 0,
        }
    );

    let cut = r#"[{"key": "a", "#;
    assert_eq!(read(settings, keybindings), Read::Taken);
    assert!(matches!(read(settings, cut), Read::Torn(_)));
    assert_eq!(rules(), 1);
    assert_eq!(read(settings, cut), Read::Taken, "it stays as it is");
    let keybindings = files.keybindings.borrow();
    assert!(keybindings.rules.is_empty());
    assert_eq!(
        keybindings.problems[0].code,
        ErrorCode::KeybindingsUnreadable
    );
}

#[test]
fn a_file_that_goes_missing_is_torn_for_2_s_through_a_text_with_no_value_and_then_holds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let settings = r#"{"terminal.usePolicyProxy": true, "forwards.onStart": "stopped"}"#;
    let keybindings = r#"[{"key": "a", "command": "x"}]"#;
    write(dir.path(), "settings.json", settings);
    write(dir.path(), "keybindings.json", keybindings);
    let files = UserFiles::open(dir.path().to_owned());
    let remove = || {
        for file in FILES {
            fs::remove_file(files.path(file)).unwrap();
        }
    };
    let held = || {
        (
            files.for_context("dev"),
            files.keybindings.borrow().rules.len(),
            files.settings_text.borrow().is_some(),
        )
    };
    let set = (
        ForContext {
            settings: ContextSettings {
                terminal_use_policy_proxy: true,
                forwards_on_start: ForwardsOnStart::Stopped,
            },
            unreadable: false,
        },
        1,
        true,
    );

    remove();
    assert!(matches!(files.read(), Read::Torn(_)));
    assert!(
        matches!(files.read(), Read::Torn(_)),
        "missing at a second read"
    );
    assert_eq!(held(), set);
    write(dir.path(), "settings.json", "// mine\n");
    write(dir.path(), "keybindings.json", "// mine\n");
    assert!(matches!(files.read(), Read::Torn(_)));
    assert!(
        matches!(files.read(), Read::Torn(_)),
        "made again with comments alone, at a second read"
    );
    assert_eq!(held(), set);
    write(dir.path(), "settings.json", settings);
    write(dir.path(), "keybindings.json", keybindings);
    assert_eq!(
        files.read(),
        Read::Taken,
        "a writer that deletes and writes again"
    );
    assert_eq!(held(), set);

    remove();
    assert!(matches!(files.read(), Read::Torn(_)));
    let Read::Torn(left) = files.read() else {
        panic!("taken as missing at a second read");
    };
    assert_eq!(held(), set);
    std::thread::sleep(left);
    assert_eq!(files.read(), Read::Taken);
    assert_eq!(
        held(),
        (
            ForContext {
                settings: ContextSettings::default(),
                unreadable: false,
            },
            0,
            false,
        )
    );
}

#[cfg(unix)]
#[test]
fn a_link_whose_end_is_gone_keeps_the_proxy_closed_through_an_empty_end_until_2_s_have_passed() {
    let root = tempfile::tempdir().unwrap();
    let (config, dotfiles) = (root.path().join("config"), root.path().join("dotfiles"));
    fs::create_dir(&config).unwrap();
    fs::create_dir(&dotfiles).unwrap();
    let end = dotfiles.join("settings.json");
    std::os::unix::fs::symlink(&end, config.join("settings.json")).unwrap();
    let files = UserFiles::open(config);
    let closed = || {
        let dev = files.for_context("dev");
        dev.settings.terminal_use_policy_proxy || dev.unreadable
    };
    let settings = r#"{"terminal.usePolicyProxy": true}"#;

    assert!(closed(), "the end missing at start");
    fs::write(&end, "").unwrap();
    assert!(matches!(files.read(), Read::Torn(_)));
    assert!(
        matches!(files.read(), Read::Torn(_)),
        "made empty after the start, at a second read"
    );
    assert!(closed());
    fs::write(&end, settings).unwrap();
    assert_eq!(files.read(), Read::Taken);

    fs::remove_file(&end).unwrap();
    assert_eq!(files.read(), Read::Taken);
    assert!(files.for_context("dev").unreadable);
    fs::write(&end, "").unwrap();
    assert!(matches!(files.read(), Read::Torn(_)));
    let Read::Torn(left) = files.read() else {
        panic!("made empty again, taken at a second read");
    };
    assert!(closed());
    std::thread::sleep(left);
    assert_eq!(files.read(), Read::Taken);
    assert!(!closed());
}

#[test]
fn a_file_missing_or_empty_as_last_taken_is_taken_at_once_at_each_change_of_the_other() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "settings.json", "{}");
    let files = UserFiles::open(dir.path().to_owned());

    assert_eq!(
        files.read(),
        Read::Taken,
        "no keybindings.json, as open found it"
    );
    write(dir.path(), "settings.json", r#"{"list.flash": false}"#);
    assert_eq!(files.read(), Read::Taken, "no keybindings.json");

    write(dir.path(), "keybindings.json", "");
    assert!(matches!(files.read(), Read::Torn(_)));
    assert_eq!(files.read(), Read::Taken);
    write(dir.path(), "settings.json", r#"{"list.flash": true}"#);
    assert_eq!(files.read(), Read::Taken, "an empty keybindings.json");
    assert!(files.layers.borrow().top.list_flash);
}

#[test]
fn a_panic_under_the_settling_lock_leaves_the_next_read_settling_afresh() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "settings.json", r#"{"list.flash": false}"#);
    write(dir.path(), "keybindings.json", "[]");
    let files = UserFiles::open(dir.path().to_owned());
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = files.settling.lock().unwrap();
        panic!("a panic under the settling lock");
    }));
    assert!(poisoned.is_err());

    write(dir.path(), "settings.json", r#"{"list.flash": true}"#);
    assert_eq!(files.read(), Read::Taken);
    assert!(files.layers.borrow().top.list_flash);
    write(dir.path(), "settings.json", "");
    assert!(matches!(files.read(), Read::Torn(_)));
    assert_eq!(files.read(), Read::Taken, "and settles on");
}

#[test]
fn a_problem_of_settings_json_is_logged_as_it_starts_and_as_it_ends_and_not_at_each_take() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "settings.json", "{}");
    let files = UserFiles::open(dir.path().to_owned());
    let take = |text: &str| {
        write(dir.path(), "settings.json", text);
        files.take(UserFile::Settings, load(&dir.path().join("settings.json")));
    };
    let logged = twigo_log::capture();

    take("{");
    take("{ ");
    take("{}");
    take("{} ");
    let levels: Vec<_> = logged
        .lines()
        .iter()
        .map(|line| line["level"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(levels, ["WARN", "INFO"]);
}

#[test]
fn a_panic_under_the_problems_locks_leaves_the_next_read_reporting_what_holds() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "settings.json", "{");
    write(dir.path(), "keybindings.json", "[]");
    let files = UserFiles::open(dir.path().to_owned());
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _unseen = files.unseen.lock().unwrap();
        let mut reported = files.reported.lock().unwrap();
        *reported = Problems::default();
        panic!("a panic under the problems locks");
    }));
    assert!(poisoned.is_err());
    let read = || {
        files.unseen(&[]);
        files.read()
    };

    assert_eq!(read(), Read::Taken);
    assert!(reported(&files, ErrorCode::SettingsUnreadable).is_some());
    write(dir.path(), "settings.json", "{}");
    assert_eq!(read(), Read::Taken);
    assert_eq!(reported(&files, ErrorCode::SettingsUnreadable), None);
}

#[test]
fn a_panic_under_the_lock_a_save_takes_leaves_the_next_save_writing() {
    let dir = tempfile::tempdir().unwrap();
    let files = UserFiles::open(dir.path().to_owned());
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = files.settling.lock().unwrap();
        panic!("a panic under the lock a save takes");
    }));
    assert!(poisoned.is_err());

    files
        .save(SaveUserFile {
            file: UserFile::Settings,
            text: "{}".to_owned(),
            base: None,
        })
        .unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("settings.json")).unwrap(),
        "{}"
    );
    assert!(files.settling.is_poisoned(), "the next read settles afresh");
}

#[test]
fn a_save_waits_for_a_read_that_holds_the_settling() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "settings.json", "{}");
    let files = UserFiles::open(dir.path().to_owned());
    let base = Some(version(b"{}"));
    let held = files.settling.lock().unwrap();
    std::thread::scope(|scope| {
        let saving = scope.spawn(|| {
            files.save(SaveUserFile {
                file: UserFile::Settings,
                text: "{ }".to_owned(),
                base,
            })
        });
        std::thread::sleep(Duration::from_millis(100));
        assert!(!saving.is_finished());
        assert_eq!(
            fs::read_to_string(dir.path().join("settings.json")).unwrap(),
            "{}"
        );
        drop(held);
        saving.join().unwrap().unwrap();
    });
    assert_eq!(
        fs::read_to_string(dir.path().join("settings.json")).unwrap(),
        "{ }"
    );
}

#[tokio::test]
async fn the_settings_watch_sees_a_rename_a_delete_a_re_create_and_a_link_to_dotfiles() {
    let root = tempfile::tempdir().unwrap();
    let (config, dotfiles) = (root.path().join("config"), root.path().join("dotfiles"));
    let files = UserFiles::open(config.clone());
    let (reporter, _reports) = twigo_panic::reports();
    files.watch(&reporter);
    let on_start = |files: &UserFiles| files.for_context("dev").settings.forwards_on_start;
    let set = |value: &str| format!(r#"{{"forwards.onStart": "{value}"}}"#);

    fs::create_dir(&config).unwrap();
    write(&config, "settings.json", &set("stopped"));
    until("a file in a directory made later", || {
        on_start(&files) == ForwardsOnStart::Stopped
    })
    .await;

    write(&config, ".settings.json.tmp", &set("none"));
    fs::rename(
        config.join(".settings.json.tmp"),
        config.join("settings.json"),
    )
    .unwrap();
    until("a save by rename", || {
        on_start(&files) == ForwardsOnStart::None
    })
    .await;

    fs::remove_file(config.join("settings.json")).unwrap();
    until("a delete", || on_start(&files) == ForwardsOnStart::Restore).await;
    write(&config, "settings.json", &set("none"));
    until("a re-create", || on_start(&files) == ForwardsOnStart::None).await;

    fs::create_dir(&dotfiles).unwrap();
    write(&dotfiles, "settings.json", &set("stopped"));
    fs::remove_file(config.join("settings.json")).unwrap();
    std::os::unix::fs::symlink(dotfiles.join("settings.json"), config.join("settings.json"))
        .unwrap();
    until("the link", || on_start(&files) == ForwardsOnStart::Stopped).await;
    write(&dotfiles, ".settings.json.tmp", &set("none"));
    fs::rename(
        dotfiles.join(".settings.json.tmp"),
        dotfiles.join("settings.json"),
    )
    .unwrap();
    until("a save at the link's end", || {
        on_start(&files) == ForwardsOnStart::None
    })
    .await;
}

#[cfg(unix)]
#[test]
fn a_save_writes_through_a_link_to_its_end_and_is_refused_once_the_file_changed() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let files = UserFiles::open(config.clone());
    let save = |text: &str, base: Option<FileVersion>| {
        files.save(SaveUserFile {
            file: UserFile::Settings,
            text: text.to_owned(),
            base,
        })
    };
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

    let saved = save("{}", None).unwrap();
    assert_eq!(saved.version, version(b"{}"));
    assert_eq!(mode(&config.join("settings.json")), 0o600);
    let refused = save("{\"list.flash\": false}", None).unwrap_err();
    assert_eq!(refused.code, ErrorCode::UserFileChanged);
    assert_eq!(
        fs::read_to_string(config.join("settings.json")).unwrap(),
        "{}"
    );
    save("{\"list.flash\": false}", Some(saved.version)).unwrap();

    let dotfiles = root.path().join("dotfiles");
    fs::create_dir(&dotfiles).unwrap();
    write(&dotfiles, "settings.json", "{}");
    fs::set_permissions(
        dotfiles.join("settings.json"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    fs::remove_file(config.join("settings.json")).unwrap();
    std::os::unix::fs::symlink("../dotfiles/settings.json", config.join("settings.json")).unwrap();
    save("// linked\n{}", Some(version(b"{}"))).unwrap();
    assert!(
        fs::symlink_metadata(config.join("settings.json"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        fs::read_to_string(dotfiles.join("settings.json")).unwrap(),
        "// linked\n{}"
    );
    assert_eq!(mode(&dotfiles.join("settings.json")), 0o644);

    fs::remove_file(config.join("settings.json")).unwrap();
    std::os::unix::fs::symlink("../gone/settings.json", config.join("settings.json")).unwrap();
    let unsaved = save("{}", None).unwrap_err();
    assert_eq!(unsaved.code, ErrorCode::UserFileUnsaved);
}

#[test]
fn reveal_shows_the_file_or_the_closest_directory_above_it() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("twigo");
    let files = UserFiles::open(config.clone());
    assert_eq!(files.to_reveal(UserFile::Keybindings), root.path());
    fs::create_dir(&config).unwrap();
    assert_eq!(files.to_reveal(UserFile::Keybindings), config);
    write(&config, "keybindings.json", "[]");
    assert_eq!(
        files.to_reveal(UserFile::Keybindings),
        config.join("keybindings.json")
    );
}

#[test]
fn the_window_is_built_in_the_theme_the_file_sets() {
    let root = tempfile::tempdir().unwrap();
    let theme = |settings: Option<&str>| {
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let test = TestCore::new(dir.path());
        let test = match settings {
            Some(text) => test.settings(text),
            None => test,
        };
        test.core().0.color_theme()
    };
    assert_eq!(theme(None), ColorTheme::System);
    assert_eq!(
        theme(Some(r#"{"workbench.colorTheme": "light"}"#)),
        ColorTheme::Light
    );
    assert_eq!(
        theme(Some(r#"{"workbench.colorTheme": "dark"}"#)),
        ColorTheme::Dark
    );
    assert_eq!(
        theme(Some(r#"{"workbench.colorTheme": "blue"}"#)),
        ColorTheme::System
    );
}

#[tokio::test]
async fn a_page_follows_the_text_the_settings_and_the_rules_from_their_first_read() {
    let dir = tempfile::tempdir().unwrap();
    let test = TestCore::new(dir.path()).settings(r#"{"list.flash": false}"#);
    let config = test.config_dir();
    let (core, windows) = test.start();
    let window = windows.open("main");
    let (texts, mut text) = tokio::sync::mpsc::unbounded_channel();
    let (key_texts, mut key_text) = tokio::sync::mpsc::unbounded_channel();
    let (all, mut settings) = tokio::sync::mpsc::unbounded_channel();
    let (keys, mut rules) = tokio::sync::mpsc::unbounded_channel();
    let first = core
        .follow_user_file(&window, UserFile::Settings, move |sent| {
            texts.send(sent).is_ok()
        })
        .await;
    let key_first = core
        .follow_user_file(&window, UserFile::Keybindings, move |sent| {
            key_texts.send(sent).is_ok()
        })
        .await;
    let all_first = core
        .follow_settings(&window, move |sent| all.send(sent).is_ok())
        .await;
    let rules_first = core
        .follow_keybindings(&window, move |sent| keys.send(sent).is_ok())
        .await;

    assert_eq!(first.text.as_deref(), Some(r#"{"list.flash": false}"#));
    assert_eq!(first.version, Some(version(br#"{"list.flash": false}"#)));
    assert_eq!(key_first.text, None);
    assert!(!all_first.list_flash);
    assert_eq!(rules_first.version, None);

    write(
        &config,
        "settings.json",
        r#"{"list.flash": false, "[context:a]": {}}"#,
    );
    let changed = next(&mut text).await.text.unwrap();
    assert!(
        changed.contains("[context:a]"),
        "each file has its follower"
    );
    write(&config, "settings.json", r#"{"list.flash": true}"#);
    assert!(
        next(&mut settings).await.list_flash,
        "a section alone sends no settings"
    );
    write(
        &config,
        "keybindings.json",
        r#"[{"key": "a", "command": "x"}]"#,
    );
    assert_eq!(next(&mut rules).await.rules.len(), 1);
    assert!(next(&mut key_text).await.text.is_some());
}

#[test]
fn the_settings_live_in_twigo_under_an_absolute_xdg_config_home_else_under_dot_config() {
    let home = || Some(PathBuf::from("/home/person"));
    let of = |xdg: Option<&str>| config_dir_of(xdg.map(OsString::from), home());
    assert_eq!(
        of(Some("/dotfiles/config")),
        Some(PathBuf::from("/dotfiles/config/twigo"))
    );
    for ignored in [None, Some(""), Some("dotfiles/config")] {
        assert_eq!(
            of(ignored),
            Some(PathBuf::from("/home/person/.config/twigo"))
        );
    }
    assert_eq!(config_dir_of(None, None), None);
}
