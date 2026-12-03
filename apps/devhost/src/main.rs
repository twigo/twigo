//! `twigo-devhost`: the core and the command table over a WebSocket on
//! 127.0.0.1, for the webview in a browser. It prints one line on stdout,
//! `twigo-devhost listening on ws://127.0.0.1:<port>`, and keeps its state,
//! log and cache in a directory of its own, which it removes as it exits.

use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::mpsc;
use twigo_commands::Table;
use twigo_core::Core;
use twigo_devhost::{Config, Downloads, serve};
use twigo_keyboard::LayoutWatch;
use twigo_log::{Facts, Log};

/// The name of a duty or an item that panics each time it runs, as the app's
/// check build takes it.
#[cfg(feature = "inject")]
const INJECTED_PANIC: &str = "TWIGO_PANIC";

/// How long the exit waits for the runtime's tasks before it removes their
/// directory.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    // Before anything else: the login shell's probe runs this binary again,
    // and that copy never opens the log.
    #[cfg(unix)]
    {
        let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
        if let [_, flag, head, tail] = &args[..]
            && flag == twigo_env::DUMP_ENV
        {
            return match twigo_env::dump(head, tail) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    say(&format!("could not print the environment: {error}"));
                    ExitCode::FAILURE
                }
            };
        }
    }

    twigo_log::install_hook(env!("CARGO_PKG_VERSION"));
    #[cfg(feature = "inject")]
    arm_panic();
    let config = match Config::read(std::env::args_os().skip(1), |name| std::env::var_os(name)) {
        Ok(config) => config,
        Err(refused) => {
            say(&refused);
            return ExitCode::from(2);
        }
    };
    let data = match tempfile::Builder::new().prefix("twigo-devhost-").tempdir() {
        Ok(data) => data,
        Err(error) => {
            say(&format!(
                "twigo-devhost could not make its directory: {error}"
            ));
            return ExitCode::FAILURE;
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            say(&format!(
                "twigo-devhost could not start its runtime: {error}"
            ));
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(run(config, data.path()));
    runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
    code
}

/// Serves until SIGINT or SIGTERM, or until something takes the fatal path,
/// which logs why, says it on stderr as the log goes with the directory, and
/// fails.
async fn run(config: Config, data: &Path) -> ExitCode {
    let facts = Facts::detect(env!("CARGO_PKG_VERSION"), option_env!("TWIGO_COMMIT"), None);
    let log = Arc::new(Log::start(&data.join("logs"), &facts));
    let (core, windows) = Core::new(
        &data.join("data"),
        &data.join("cache"),
        &data.join("policy.json"),
        Ok(LayoutWatch::fixed(config.layout.clone())),
    );
    let listening = async {
        let downloads = Downloads::new(data.join("downloads"))?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "twigo-devhost listening on ws://127.0.0.1:{port}")?;
        stdout.flush()?;
        Ok::<_, io::Error>((downloads, listener, port))
    };
    let (downloads, listener, port) = match listening.await {
        Ok(listening) => listening,
        Err(error) => {
            tracing::error!(%error, "the development host could not listen");
            say(&format!("twigo-devhost could not listen: {error}"));
            return ExitCode::FAILURE;
        }
    };
    let table = Table::new(Arc::clone(&core), log, Arc::new(downloads));

    let (fatal, mut fatally) = mpsc::unbounded_channel::<String>();
    #[expect(
        clippy::disallowed_methods,
        reason = "the supervisor's own task: `Core::start` contains its first step and `Supervisor::run` takes the fatal path on its own panic; the exit aborts it"
    )]
    let duties = tokio::spawn(core.start(
        Some(config.kubeconfig.clone()),
        Some(twigo_netmon::Watch::start),
        {
            let fatal = fatal.clone();
            move |why| {
                let _ = fatal.send(why.to_string());
            }
        },
    ));
    let serving = twigo_panic::contain(
        "development host",
        serve(listener, config.gate(port), windows, table, move |why| {
            let _ = fatal.send(why.to_owned());
        }),
    );
    let code = tokio::select! {
        () = interrupted() => {
            tracing::info!("the development host ends, as asked");
            ExitCode::SUCCESS
        }
        Some(why) = fatally.recv() => {
            fail(&core, &why);
            ExitCode::FAILURE
        }
        _ = serving => {
            fail(&core, "the development host's listener panicked");
            ExitCode::FAILURE
        }
    };
    duties.abort();
    if catch_unwind(AssertUnwindSafe(|| core.shutdown())).is_err() {
        tracing::error!("could not end the sessions on exit, which panicked");
    }
    match catch_unwind(AssertUnwindSafe(|| core.state_flush())) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::error!(%error, "could not save the state"),
        Err(_) => tracing::error!("could not save the state, which panicked"),
    }
    code
}

/// The fatal path with no window to ask in: as the app's, it fails closed
/// first.
fn fail(core: &Core, why: &str) {
    tracing::error!(why, "Twigo cannot go on");
    core.fail_closed();
    say(&format!("twigo-devhost cannot go on: {why}"));
}

/// SIGINT, or SIGTERM where there is one.
async fn interrupted() {
    let interrupt = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::warn!(%error, "SIGINT cannot end the development host");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                terminate.recv().await;
            }
            Err(error) => {
                tracing::warn!(%error, "SIGTERM cannot end the development host");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = interrupt => {}
        () = terminate => {}
    }
}

/// A line on stderr, which whoever started the host shows.
fn say(line: &str) {
    let _ = writeln!(io::stderr(), "{line}");
}

#[cfg(feature = "inject")]
fn arm_panic() {
    if let Some(name) = std::env::var(INJECTED_PANIC)
        .ok()
        .filter(|name| !name.is_empty())
    {
        twigo_panic::inject::arm(&name, u32::MAX);
    }
}
