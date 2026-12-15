//! Runtime management uses the same executable as the TUI.
use clap::Subcommand;

#[derive(Debug, Subcommand)]
pub enum RuntimeCommand {
    /// Start or connect to the local terminal runtime.
    Start,
    /// Inspect runtime without starting it.
    Status,
    /// List retained terminal sessions.
    List,
    /// End one terminal session explicitly.
    Terminate { id: String },
    /// Stop the runtime only if it has no retained sessions.
    Stop,
}

#[cfg(unix)]
pub fn run(command: RuntimeCommand) -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use forge_runtime::{
        launcher::{ping, Endpoint},
        unix::{Request, Response},
    };
    let home = forge_config::user_directory().context("Forge home unavailable")?;
    // Do not create the new home before the normal configuration migration.
    if matches!(command, RuntimeCommand::Start) {
        forge_config::migrate_user_directory().map_err(anyhow::Error::msg)?;
    }
    let endpoint = Endpoint::new(&home)?;
    if matches!(command, RuntimeCommand::Start) {
        let mut client = endpoint.connect_or_start(&std::env::current_exe()?)?;
        let info = ping(&mut client)?;
        println!("Running (PID {}, {} sessions)", info.pid, info.sessions);
        return Ok(());
    }
    let Some(mut client) = endpoint.connect_existing()? else {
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
            let info = ping(&mut client)?;
            println!("Running (PID {}, {} sessions)", info.pid, info.sessions);
            println!(
                "Agent wake: {}",
                if info.agent_wake {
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
        RuntimeCommand::List => match client.call(Request::List, &[])?.0 {
            Response::Sessions(sessions) => {
                for session in sessions {
                    println!(
                        "{}\t{:?}\t{:?}\t{}",
                        session.id,
                        session.pid,
                        session.exit_code,
                        session.cwd.display()
                    );
                }
            }
            _ => bail!("invalid session list"),
        },
        RuntimeCommand::Terminate { id } => {
            if !matches!(client.call(Request::Terminate { id }, &[])?.0, Response::Ok) {
                bail!("invalid terminate response");
            }
        }
        RuntimeCommand::Stop => {
            if !matches!(client.call(Request::Shutdown, &[])?.0, Response::Ok) {
                bail!("invalid shutdown response");
            }
            println!("Shutdown accepted");
        }
        RuntimeCommand::Start => unreachable!(),
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn run(_: RuntimeCommand) -> anyhow::Result<()> {
    anyhow::bail!("persistent runtime transport is not yet available on this platform")
}
