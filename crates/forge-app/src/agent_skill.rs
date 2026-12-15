//! Native skill discovery is independent of PTY launch and user instructions.
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const STUB: &str = include_str!("../../../skills/forge-orchestrator/SKILL.md");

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
        let home = std::env::home_dir().context("home directory unavailable")?;
        let root = match self {
            Self::Codex => home.join(".agents/skills"),
            Self::Claude => std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"))
                .join("skills"),
        };
        ensure!(root.is_absolute(), "skill directory must be absolute");
        install_stub(&root)
    }
}

fn existing_matches(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && !meta.file_type().is_symlink(),
                "existing skill is not a regular file: {}",
                path.display()
            );
            let mut content = Vec::new();
            fs::File::open(path)?
                .take(STUB.len() as u64 + 1)
                .read_to_end(&mut content)?;
            ensure!(
                content == STUB.as_bytes(),
                "existing skill differs; refusing to overwrite: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn install_stub(root: &Path) -> Result<PathBuf> {
    let dir = root.join("forge-orchestrator");
    fs::create_dir_all(&dir)?;
    let path = dir.join("SKILL.md");
    if existing_matches(&path)? {
        return Ok(path);
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(STUB.as_bytes())?;
    tmp.flush()?;
    match tmp.persist_noclobber(&path) {
        Ok(_) => Ok(path),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
            if existing_matches(&path)? {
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
