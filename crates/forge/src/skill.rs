//! Stable native entry point, version-matched manual.
use clap::{Subcommand, ValueEnum};
use forge_app::agent_skill::Provider;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Name {
    Orchestrator,
    Context,
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Agent {
    Codex,
    Claude,
    All,
}

#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// List available Forge skills.
    List,
    /// Print the current binary's coordination manual.
    Show { name: Name },
    /// Install a native discovery stub without overwriting an existing skill.
    Install {
        name: Name,
        #[arg(long, value_enum)]
        agent: Agent,
    },
}

pub fn run(command: SkillCommand) -> anyhow::Result<()> {
    match command {
        SkillCommand::List => println!("orchestrator\ncontext"),
        SkillCommand::Show {
            name: Name::Context,
        } => {
            print!(
                "{}",
                forge_app::executable::render_commands(include_str!(
                    "../../../skills/forge-context/SKILL.md"
                ))
            );
        }
        SkillCommand::Show {
            name: Name::Orchestrator,
        } => {
            print!(
                "{}",
                include_str!("../../../skills/forge-controller/SKILL.md")
            );
        }
        SkillCommand::Install {
            name,
            agent: Agent::All,
        } => {
            anyhow::ensure!(
                matches!(name, Name::Context),
                "--agent all is available for context"
            );
            for path in Provider::install_context_all()? {
                println!("{}", path.display());
            }
        }
        SkillCommand::Install { name, agent } => {
            let provider = match agent {
                Agent::Codex => Provider::Codex,
                Agent::Claude => Provider::Claude,
                Agent::All => unreachable!(),
            };
            let path = match name {
                Name::Orchestrator => provider.install()?,
                Name::Context => provider.install_context()?,
            };
            println!("{}", path.display());
        }
    }
    Ok(())
}
