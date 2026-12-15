//! Stable native entry point, version-matched manual.
use clap::{Subcommand, ValueEnum};
use forge_app::agent_skill::Provider;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Name {
    Orchestrator,
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Agent {
    Codex,
    Claude,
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
        SkillCommand::List => println!("orchestrator"),
        SkillCommand::Show {
            name: Name::Orchestrator,
        } => {
            print!(
                "{}",
                include_str!("../../../skills/forge-controller/SKILL.md")
            );
        }
        SkillCommand::Install {
            name: Name::Orchestrator,
            agent,
        } => {
            let provider = match agent {
                Agent::Codex => Provider::Codex,
                Agent::Claude => Provider::Claude,
            };
            println!("{}", provider.install()?.display());
        }
    }
    Ok(())
}
