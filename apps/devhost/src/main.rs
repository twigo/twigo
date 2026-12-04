//! `twigo-devhost`: the core and the command table over a WebSocket on
//! 127.0.0.1, for the webview in a browser. It prints one line on stdout,
//! `twigo-devhost listening on ws://127.0.0.1:<port>`, and keeps its state,
//! log and cache in a directory of its own, which it removes as it exits and
//! which `TWIGO_DEVHOST_SEED` fills from a directory before the core reads it.

use std::future::Future;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use twigo_commands::Table;
use twigo_core::Core;
use twigo_devhost::{Config, Downloads, IDENTIFIER, mcp_socket, plant, serve};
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
    // and that copy never opens the log, nor does the shim of an agent.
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
        if let [_, mode, rest @ ..] = &args[..]
            && mode == twigo_mcp::MODE
        {
            return mcp(rest);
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
    let registered = {
        let _entered = runtime.enter();
        interrupts()
    };
    let interrupted = match registered {
        Ok(interrupted) => interrupted,
        Err(error) => {
            say(&format!(
                "twigo-devhost could not listen for its signals: {error}"
            ));
            return ExitCode::FAILURE;
        }
    };
    let stop = CancellationToken::new();
    #[expect(
        clippy::disallowed_methods,
        reason = "left to tokio (ARCHITECTURE 2.1): the process owns the task, which only waits for a signal or the input's close; a panic cancels `stop` as it unwinds, which ends the host as if it had been asked, and the log shows it"
    )]
    runtime.spawn(ends(interrupted, stop.clone()));
    let data = match tempfile::Builder::new().prefix("twigo-devhost-").tempdir() {
        Ok(data) => data,
        Err(error) => {
            say(&format!(
                "twigo-devhost could not make its directory: {error}"
            ));
            return ExitCode::FAILURE;
        }
    };
    if let Some(seed) = &config.seed
        && let Err(refused) = plant(seed, data.path(), &stop)
    {
        say(&refused);
        return ExitCode::from(2);
    }
    if stop.is_cancelled() {
        return ExitCode::SUCCESS;
    }
    let code = runtime.block_on(run(config, data.path(), stop));
    runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
    code
}

/// Serves until `stop` is cancelled, or until something takes the fatal path,
/// which logs why, says it on stderr as the log goes with the directory, and
/// fails.
async fn run(config: Config, data: &Path, stop: CancellationToken) -> ExitCode {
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
        let address = listener.local_addr()?;
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "twigo-devhost listening on ws://{address}")?;
        stdout.flush()?;
        Ok::<_, io::Error>((downloads, listener, address.port()))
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
    #[cfg(unix)]
    let agents = match twigo_mcp::endpoint(IDENTIFIER, config.mcp.clone()) {
        Ok(path) =>
        {
            #[expect(
                clippy::disallowed_methods,
                reason = "the duty of the MCP socket: `Server::run` supervises it, a panic starts it again and past the limit the log says no agent connects; the exit aborts it"
            )]
            Some(tokio::spawn(
                twigo_mcp::Server::new(Arc::clone(&core)).run(path),
            ))
        }
        Err(error) => {
            tracing::warn!(%error, "no MCP server: its socket has no place");
            None
        }
    };
    let serving = twigo_panic::contain(
        "development host",
        serve(listener, config.gate(port), windows, table, move |why| {
            let _ = fatal.send(why.to_owned());
        }),
    );
    let code = tokio::select! {
        () = stop.cancelled() => ExitCode::SUCCESS,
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
    #[cfg(unix)]
    if let Some(agents) = agents {
        agents.abort();
    }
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

/// Registers SIGINT, and where there are more SIGTERM and SIGHUP, which
/// closing the terminal that runs the host sends, and returns the future that
/// resolves at the first. The host calls it before it makes its directory:
/// a signal that comes after stops the copy of the seed at its next entry or
/// ends `run`, and the host ends as any other end does, which removes the
/// directory, where the default action would kill it with the directory in
/// place.
#[cfg(unix)]
fn interrupts() -> io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
    })
}

#[cfg(not(unix))]
fn interrupts() -> io::Result<impl Future<Output = ()>> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    Ok(async move {
        interrupt.recv().await;
    })
}

/// Cancels `stop` once `interrupted` resolves or the standard input closes.
async fn ends(interrupted: impl Future<Output = ()>, stop: CancellationToken) {
    let _cancels = stop.drop_guard();
    tokio::select! {
        () = interrupted => tracing::info!("the development host ends, as asked"),
        () = orphaned() => tracing::info!("the development host ends, as its standard input closed"),
    }
}

/// Resolves once the standard input closes. Whoever starts the host holds
/// the write end of a pipe there, so a parent that dies without cleaning up,
/// as one killed with SIGKILL does, still ends the host.
async fn orphaned() {
    let (closed, wait) = tokio::sync::oneshot::channel();
    #[expect(
        clippy::disallowed_methods,
        reason = "left to tokio (ARCHITECTURE 2.1): the process owns the thread, which only reads the input to its end; a panic drops its sender, which ends the host as if the input had closed, and the log shows it"
    )]
    std::thread::spawn(move || {
        let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        let _ = closed.send(());
    });
    let _ = wait.await;
}

/// `twigo-devhost mcp --client <id>`, which the snippets the host gives run:
/// the exit code of the shim that pipes an agent's stdio to the host's MCP
/// socket, as `twigo mcp` does for the app.
#[cfg(unix)]
fn mcp(args: &[std::ffi::OsString]) -> ExitCode {
    let Some(client) = twigo_mcp::client_argument(args) else {
        say("usage: twigo-devhost mcp --client <id>");
        return ExitCode::from(2);
    };
    let explicit = mcp_socket(|name| std::env::var_os(name));
    let path = match twigo_mcp::endpoint(IDENTIFIER, explicit) {
        Ok(path) => path,
        Err(error) => {
            say(&error.to_string());
            return ExitCode::FAILURE;
        }
    };
    match twigo_mcp::pipe_stdio(&path, &client) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            say(&error.to_string());
            ExitCode::FAILURE
        }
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
