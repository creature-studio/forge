use clap::{Parser, Subcommand};

mod agent;
mod executable;
mod group;
#[cfg(unix)]
mod group_wake;
mod runtime;
mod session;
mod skill;
mod update;

/// High-performance terminal git + file manager.
#[derive(Debug, Parser)]
#[command(name = "forge", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// Open a directory as a workspace or edit a text file (create on save if absent).
    #[arg(value_name = "PATH", conflicts_with = "demo_colors")]
    path: Option<std::path::PathBuf>,

    /// Force named 16-color VGA palette (default; works on basic GNOME Terminal).
    #[arg(long)]
    force_ansi16: bool,

    /// Force ANSI 256 indexed colors.
    #[arg(long)]
    force_ansi256: bool,

    /// Force 24-bit Color::Rgb (sets COLORTERM=truecolor for this process).
    #[arg(long)]
    force_truecolor: bool,

    /// Print colored smoke lines then exit (no TUI). Use to verify ANSI colors.
    #[arg(long)]
    demo_colors: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Discover local Agents and exchange explicit task handoffs.
    Agent {
        #[command(subcommand)]
        command: agent::AgentCommand,
    },
    /// Work with the other Agents in your Group: status, post, ask, reply, catchup.
    Group {
        #[command(subcommand)]
        command: group::GroupCommand,
    },
    /// Observe native Agent sessions without modifying the Agent.
    Session {
        #[command(subcommand)]
        command: session::SessionCommand,
    },
    /// Discover and install native Forge skills.
    Skill {
        #[command(subcommand)]
        command: skill::SkillCommand,
    },
    /// Read the current session's bound shared context.
    Context {
        /// Print the context file's path instead of its contents.
        #[arg(long)]
        path: bool,
    },
    /// Manage persistent terminal sessions (experimental).
    Runtime {
        #[command(subcommand)]
        command: runtime::RuntimeCommand,
    },
    #[cfg(unix)]
    #[command(name = "__runtime-host", hide = true)]
    RuntimeHost { directory: std::path::PathBuf },
    #[cfg(unix)]
    #[command(name = "__runtime-protocol", hide = true)]
    RuntimeProtocol,
    /// Update Forge in place from the latest GitHub release.
    Update {
        /// Report whether a newer release exists without installing it.
        #[arg(long)]
        check: bool,

        /// Reinstall the latest release even when the version already matches.
        #[arg(long)]
        force: bool,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Some(command) = cli.command {
        return match command {
            Command::Agent { command } => agent::run(command),
            Command::Group { command } => group::run(command),
            Command::Session { command } => session::run(command),
            Command::Skill { command } => skill::run(command),
            Command::Context { path } => {
                let file = forge_app::group_context::current_file()?;
                if path {
                    println!("{}", file.display());
                } else {
                    print!("{}", forge_app::group_context::read(&file)?);
                }
                Ok(())
            }
            Command::Update { check, force } => update::run(check, force),
            #[cfg(unix)]
            Command::RuntimeProtocol => {
                println!("{}", forge_runtime::unix::VERSION);
                Ok(())
            }
            Command::Runtime { command } => runtime::run(command),
            #[cfg(unix)]
            Command::RuntimeHost { directory } => {
                let host = forge_runtime::Host::with_live_limit(|| {
                    forge_config::Config::load_checked()
                        .map(|config| config.max_live_sessions)
                        .map_err(anyhow::Error::msg)
                });
                forge_runtime::launcher::run_host(directory, host, |path, host| {
                    agent::start_file_report_pump(path.to_owned(), host);
                })
            }
        };
    }
    #[cfg(unix)]
    if !cli.demo_colors {
        runtime::ensure_compatible()?;
    }
    let options = forge_app::RunOptions {
        #[cfg(unix)]
        reports: Some(agent::report_notices),
        #[cfg(not(unix))]
        reports: None,
        force_truecolor: cli.force_truecolor,
        force_ansi256: cli.force_ansi256,
        force_ansi16: cli.force_ansi16,
        demo_colors: cli.demo_colors,
    };
    match cli.path {
        Some(path) => forge_app::run_open_path(options, path),
        None => forge_app::run_with_options(options),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn file_argument_accepts_spaces_and_dash_prefixed_paths() {
        let cli =
            Cli::try_parse_from(["forge", "--force-ansi256", "settings dir/app.json"]).unwrap();
        assert_eq!(
            cli.path.as_deref(),
            Some(Path::new("settings dir/app.json"))
        );
        assert!(cli.force_ansi256);
        assert!(cli.command.is_none());

        let cli = Cli::try_parse_from(["forge", "--", "-options.json"]).unwrap();
        assert_eq!(cli.path.as_deref(), Some(Path::new("-options.json")));
    }

    #[test]
    fn existing_commands_keep_precedence() {
        let cli = Cli::try_parse_from(["forge", "update", "--check"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Update { check: true, .. })
        ));
        assert!(cli.path.is_none());
        let cli = Cli::try_parse_from(["forge", "runtime", "status"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Runtime {
                command: runtime::RuntimeCommand::Status
            })
        ));
        assert!(Cli::try_parse_from(["forge", "a.json", "b.json"]).is_err());
    }
}
