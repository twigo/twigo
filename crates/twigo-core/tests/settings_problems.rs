//! Each read of `settings.json` puts its problems on the run's list, which
//! the window reads, and takes off what no longer holds, whatever the list
//! held before. Every core of a process puts its settings problems on that
//! one list at each read, so this binary holds this test alone.
//!
//! cargo test -p twigo-core --test settings_problems

use std::time::{Duration, Instant};

use twigo_core::testing::TestCore;
use twigo_ipc::{ErrorCode, IpcError};
use twigo_log::problems;

fn listed() -> bool {
    problems::watch()
        .borrow()
        .iter()
        .any(|problem| problem.code == ErrorCode::SettingsUnreadable)
}

async fn until(what: &str, mut reached: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !reached() {
        assert!(Instant::now() < deadline, "not within ten seconds: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_read_puts_on_the_run_s_list_what_holds_and_takes_off_what_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let test = TestCore::new(dir.path()).settings("{");
    let file = test.config_dir().join("settings.json");
    let (_core, _windows) = test.start();
    assert!(listed());

    problems::clear(ErrorCode::SettingsUnreadable);
    std::fs::write(&file, "{").unwrap();
    until("a read puts back what the list lost", listed).await;

    std::fs::write(&file, "{}").unwrap();
    until("a file with no problem", || !listed()).await;
    problems::report(IpcError::new(ErrorCode::SettingsUnreadable, "left behind"));
    std::fs::write(&file, "{}").unwrap();
    until("a read takes off what no longer holds", || !listed()).await;
}
