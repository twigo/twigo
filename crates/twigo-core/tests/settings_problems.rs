//! The problems of `settings.json` reach the run's list, which the window
//! reads: each take of the settings puts on it what holds and takes off what
//! does not, whatever the list held before. Every core of a process puts its
//! settings problems on that one list at each take, so this binary holds this
//! test alone.
//!
//! cargo test -p twigo-core --test settings_problems

use std::time::{Duration, Instant};

use twigo_core::testing::TestCore;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_log::problems;

fn listed(code: ErrorCode) -> Option<String> {
    problems::watch()
        .borrow()
        .iter()
        .find(|problem| problem.code == code)
        .map(|problem| problem.message.clone())
}

async fn until(what: &str, mut reached: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !reached() {
        assert!(Instant::now() < deadline, "not within ten seconds: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_read_puts_the_settings_problems_on_the_run_s_list_and_takes_off_what_no_longer_holds()
{
    let dir = tempfile::tempdir().unwrap();
    let test = TestCore::new(dir.path()).settings("{\n  // broken\n  oops\n}");
    let file = test.config_dir().join("settings.json");
    let (_core, _windows) = test.start();
    let unreadable = || listed(ErrorCode::SettingsUnreadable).is_some();
    let words = listed(ErrorCode::SettingsUnreadable).unwrap();
    assert!(
        words.contains("does not parse at line 3, column 3"),
        "{words}"
    );

    std::fs::write(&file, r#"{"mystery": 1}"#).unwrap();
    until("a key Twigo does not know", || {
        !unreadable() && listed(ErrorCode::SettingsInvalid).is_some()
    })
    .await;
    std::fs::write(&file, "{}").unwrap();
    until("a file with no problem", || {
        listed(ErrorCode::SettingsInvalid).is_none()
    })
    .await;

    problems::report(IpcError::new(ErrorCode::SettingsUnreadable, "left behind"));
    std::fs::write(&file, "{}").unwrap();
    until("a read takes off what no longer holds", || !unreadable()).await;

    std::fs::write(&file, "{").unwrap();
    until("a file that does not parse", unreadable).await;
    problems::clear(ErrorCode::SettingsUnreadable);
    std::fs::write(&file, "{").unwrap();
    until("a read puts back what the list lost", unreadable).await;
}
