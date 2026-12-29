//! Runtime management uses the same executable as the TUI.
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub enum RuntimeCommand {
    /// Start or connect to the local terminal runtime.
    Start,
    /// Inspect runtime without starting it (including legacy protocol versions).
    Status,
    /// List retained terminal sessions.
    List,
    /// End one terminal session explicitly.
    Terminate { id: String },
    /// Stop the runtime only if it has no retained sessions.
    Stop,
    /// Close retained sessions with confirmation and start the current runtime.
    Restart {
        /// Explicitly authorize closing all retained sessions, without prompting.
        #[arg(long)]
        yes: bool,
    },
}

#[cfg(unix)]
mod local {
    use super::*;
    use anyhow::{bail, ensure, Context, Result};
    use forge_runtime::{
        launcher::{ping, Endpoint},
        unix::{ManagementClient, VERSION},
        HostInfo, SessionInfo,
    };
    use std::{
        io::{self, IsTerminal, Write},
        path::Path,
        process::Command,
        thread,
        time::{Duration, Instant},
    };

    fn endpoint() -> Result<Endpoint> {
        Endpoint::new(&forge_config::user_directory().context("Forge home unavailable")?)
    }

    fn start(endpoint: &Endpoint) -> Result<()> {
        forge_config::migrate_user_directory().map_err(anyhow::Error::msg)?;
        let mut client = endpoint.connect_or_start(&std::env::current_exe()?)?;
        let info = ping(&mut client)?;
        println!("Running (PID {}, {} sessions)", info.pid, info.sessions);
        Ok(())
    }

    fn confirm_close(sessions: &[SessionInfo], yes: bool) -> Result<()> {
        if sessions.is_empty() || yes {
            return Ok(());
        }
        let archived = sessions.iter().filter(|s| s.archived()).count();
        eprintln!(
            "Restarting the runtime closes {} live/finishing session(s) and removes {} retained archive(s). Unsaved terminal work may be lost.",
            sessions.len() - archived, archived
        );
        for session in sessions {
            eprintln!("  {}  {}", session.id, session.cwd.display());
        }
        ensure!(
            io::stdin().is_terminal(),
            "Confirmation required; run forge runtime restart interactively (or --yes to explicitly close all sessions)"
        );
        eprint!("Close these sessions and stop the old runtime? [y/N] ");
        io::stderr().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        ensure!(
            matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"),
            "Cancelled; runtime and installed Forge left unchanged"
        );
        Ok(())
    }

    /// The caller holds a connection to the exact host it inspected. Never
    /// signal a PID, unlink the socket, or terminate sessions added after consent.
    fn stop_host(
        endpoint: &Endpoint,
        mut client: ManagementClient,
        info: HostInfo,
        yes: bool,
    ) -> Result<()> {
        let sessions = client.list()?;
        confirm_close(&sessions, yes)?;
        let current = client.status()?;
        ensure!(
            current.generation == info.generation,
            "Runtime changed; inspect it again"
        );
        let ids = |sessions: &[SessionInfo]| {
            let mut ids: Vec<_> = sessions.iter().map(|s| s.id.clone()).collect();
            ids.sort();
            ids
        };
        ensure!(
            ids(&client.list()?) == ids(&sessions),
            "Sessions changed during confirmation; inspect them again"
        );
        for session in sessions {
            client
                .terminate(session.id)
                .context("Failed to close a retained session; update/restart stopped")?;
        }
        // The host refuses shutdown if a new session appeared during cleanup.
        client
            .shutdown()
            .context("Runtime refused shutdown; check remaining sessions")?;
        drop(client);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if endpoint.connect_existing()?.is_none() {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "Runtime did not stop; inspect forge runtime status"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    pub(super) fn ensure_compatible() -> Result<()> {
        let endpoint = endpoint()?;
        if let Some((client, info)) = endpoint.management()? {
            if client.version() != VERSION {
                eprintln!(
                    "Runtime protocol {} is incompatible with Forge protocol {}.",
                    client.version(),
                    VERSION
                );
                stop_host(&endpoint, client, info, false)?;
                start(&endpoint)?;
            }
        }
        Ok(())
    }

    pub(super) fn prepare_update(binary: &Path) -> Result<()> {
        let endpoint = endpoint()?;
        let Some((client, info)) = endpoint.management()? else {
            return Ok(());
        };
        // Query the checksum-verified candidate itself. Product version numbers
        // are not protocol numbers; never infer compatibility from semver.
        let result = Command::new(binary)
            .arg("__runtime-protocol")
            .output()
            .context("Cannot inspect the downloaded Forge runtime protocol")?;
        let target = std::str::from_utf8(&result.stdout)
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok());
        let target = target.filter(|_| result.status.success())
            .context("Downloaded Forge does not report its runtime protocol; stop the runtime explicitly before updating")?;
        if target == client.version() {
            println!("Runtime protocol {target} is compatible; retaining existing sessions.");
            return Ok(());
        }
        eprintln!(
            "Runtime protocol changes from {} to {target}.",
            client.version()
        );
        stop_host(&endpoint, client, info, false)
    }

    pub(super) fn run(command: RuntimeCommand) -> Result<()> {
        let endpoint = endpoint()?;
        match command {
            RuntimeCommand::Start => {
                ensure_compatible()?;
                return start(&endpoint);
            }
            RuntimeCommand::Restart { yes } => {
                if let Some((client, info)) = endpoint.management()? {
                    stop_host(&endpoint, client, info, yes)?;
                }
                return start(&endpoint);
            }
            _ => {}
        }
        let Some((mut client, info)) = endpoint.management()? else {
            return match command {
                RuntimeCommand::Status | RuntimeCommand::Stop => {
                    println!("Not running");
                    Ok(())
                }
                RuntimeCommand::List => {
                    println!("No live runtime");
                    Ok(())
                }
                _ => bail!("runtime is not running"),
            };
        };
        match command {
            RuntimeCommand::Status => {
                println!("Running (PID {}, {} sessions)", info.pid, info.sessions);
                println!(
                    "Runtime protocol: {} (client: {})",
                    client.version(),
                    VERSION
                );
                if client.version() != VERSION {
                    println!("Incompatible runtime; run forge runtime restart to recover");
                }
                println!(
                    "Agent wake: {}",
                    if info.agent_wake {
                        "available"
                    } else {
                        "unavailable on this host"
                    }
                );
                println!(
                    "Group @all coordination: {}",
                    if info.group_coordination {
                        "available"
                    } else {
                        "unavailable on this host"
                    }
                );
                println!(
                    "Guarded input: {}",
                    if info.guarded_input {
                        "available"
                    } else {
                        "unavailable on this host"
                    }
                );
            }
            RuntimeCommand::List => {
                for session in client.list()? {
                    println!(
                        "{}\t{:?}\t{:?}\t{}",
                        session.id,
                        session.pid,
                        session.exit_code,
                        session.cwd.display()
                    );
                }
            }
            RuntimeCommand::Terminate { id } => client.terminate(id)?,
            RuntimeCommand::Stop => {
                client.shutdown()?;
                println!("Shutdown accepted");
            }
            RuntimeCommand::Start | RuntimeCommand::Restart { .. } => unreachable!(),
        }
        Ok(())
    }
}

#[cfg(unix)]
pub fn run(command: RuntimeCommand) -> anyhow::Result<()> {
    local::run(command)
}

#[cfg(unix)]
pub fn ensure_compatible() -> anyhow::Result<()> {
    local::ensure_compatible()
}

#[cfg(unix)]
pub fn prepare_update(binary: &std::path::Path) -> anyhow::Result<()> {
    local::prepare_update(binary)
}

#[cfg(not(unix))]
pub fn run(_: RuntimeCommand) -> anyhow::Result<()> {
    anyhow::bail!("persistent runtime transport is not yet available on this platform")
}
