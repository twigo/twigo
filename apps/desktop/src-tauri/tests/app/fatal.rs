//! The invoke handler and the page-load and window callbacks run on the main
//! thread, where a panic takes the fatal path (ARCHITECTURE 2.1).

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let from = text.find(start).expect(start) + start.len();
    let to = from + text[from..].find(end).expect(end);
    &text[from..to]
}

#[test]
fn the_invoke_handler_and_every_callback_meet_a_panic_through_the_fatal_path() {
    let main = include_str!("../../src/main.rs");
    assert!(
        main.contains(".invoke_handler(fatal.guarded_handler(ipc::handler))"),
        "the invoke handler runs guarded"
    );
    for callback in [".on_page_load(", ".on_window_event("] {
        assert!(
            between(main, callback, "\n        .").contains("fatal.guarded("),
            "{callback} runs guarded"
        );
    }
}
