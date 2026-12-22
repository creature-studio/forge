//! Native skill discovery is independent of PTY launch and user instructions.
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const STUB: &str = include_str!("../../../skills/forge-orchestrator/SKILL.md");
const CONTEXT_STUB: &str = include_str!("../../../skills/forge-context/SKILL.md");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Codex,
    Claude,
}

impl Provider {
    pub fn from_profile(profile: &str, name: Option<&str>) -> Option<Self> {
        match (profile, name) {
            ("agent:codex", Some("Codex")) => Some(Self::Codex),
            ("agent:claude", Some("Claude Code")) => Some(Self::Claude),
            _ => None,
        }
    }

    pub fn install(self) -> Result<PathBuf> {
        self.install_named("forge-orchestrator", STUB)
    }

    pub fn install_context(self) -> Result<PathBuf> {
        self.install_named("forge-context", CONTEXT_STUB)
    }

    /// The common Agent Skills root covers Codex, Antigravity, Gemini,
    /// OpenCode and Droid. Claude and compatible Grok Build use the Claude root.
    /// Respect an explicit Claude config directory as well.
    pub fn install_context_all() -> Result<Vec<PathBuf>> {
        let home = std::env::home_dir().context("home directory unavailable")?;
        ensure!(home.is_absolute(), "home directory must be absolute");
        let universal = Self::Codex.install_context()?;
        let claude = Self::Claude.install_context()?;
        let default_claude = home.join(".claude/skills");
        let mut installed = vec![universal, claude.clone()];
        if claude != default_claude.join("forge-context/SKILL.md") {
            installed.push(install_skill(
                &default_claude,
                "forge-context",
                CONTEXT_STUB,
            )?);
        }
        Ok(installed)
    }

    fn install_named(self, name: &str, content: &str) -> Result<PathBuf> {
        let home = std::env::home_dir().context("home directory unavailable")?;
        let root = match self {
            Self::Codex => home.join(".agents/skills"),
            Self::Claude => std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"))
                .join("skills"),
        };
        ensure!(root.is_absolute(), "skill directory must be absolute");
        install_skill(&root, name, content)
    }
}

fn existing_matches(path: &Path, expected: &str) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && !meta.file_type().is_symlink(),
                "existing skill is not a regular file: {}",
                path.display()
            );
            let mut content = Vec::new();
            fs::File::open(path)?
                .take(expected.len() as u64 + 1)
                .read_to_end(&mut content)?;
            ensure!(
                content == expected.as_bytes(),
                "existing skill differs; refusing to overwrite: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn install_skill(root: &Path, name: &str, content: &str) -> Result<PathBuf> {
    let dir = root.join(name);
    fs::create_dir_all(&dir)?;
    let path = dir.join("SKILL.md");
    if existing_matches(&path, content)? {
        return Ok(path);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(content.as_bytes())?;
    tmp.flush()?;
    match tmp.persist_noclobber(&path) {
        Ok(_) => Ok(path),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            if existing_matches(&path, content)? {
                Ok(path)
            } else {
                bail!("skill changed during installation")
            }
        }
        Err(e) => Err(e.error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn install_stub(root: &Path) -> Result<PathBuf> {
        install_skill(root, "forge-orchestrator", STUB)
    }
    #[test]
    fn stable_stub_is_idempotent_and_preserves_user_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = install_stub(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), STUB);
        assert!(STUB.contains("forge skill show orchestrator"));
        assert_eq!(install_stub(dir.path()).unwrap(), path);
        fs::write(&path, "user-owned skill").unwrap();
        assert!(install_stub(dir.path()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "user-owned skill");
    }
}
