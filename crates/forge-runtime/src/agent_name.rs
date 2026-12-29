//! Stable, human-friendly Agent names, separate from CLI profile and dynamic terminal titles.
use std::collections::HashSet;

pub const MAX_LEN: usize = 80;

/// Short, memorable, unambiguous default names allocated when no explicit `--name` is supplied.
pub const POOL: &[&str] = &[
    "Atlas", "Nova", "Orion", "Vega", "Lyra", "Kestrel", "Sable", "Cinder", "Lumen", "Milo",
    "Quinn", "Rowan", "Talia", "Kira", "Oren", "Zara", "Echo", "Bram", "Cleo", "Dune", "Ezra",
    "Fern", "Gale", "Halo", "Iris", "Juno", "Kite", "Lark", "Moss", "Nyx", "Opal", "Pike", "Reed",
    "Sage", "Tide", "Vale", "Wren", "Zephyr",
];

/// Lowercase addressing handle (alphanumeric segments joined by `-`).
pub fn slug(text: &str) -> String {
    let s: String = text
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    s.split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// Canonical collision key used for group-scoped uniqueness checks.
pub fn key(text: &str) -> String {
    let s = slug(text);
    if !s.is_empty() {
        return s;
    }
    text.trim().to_lowercase()
}

/// Validate an explicit Agent name (creation `--name` or manual rename).
pub fn validate(raw: &str) -> Result<String, &'static str> {
    if raw.chars().any(char::is_control) {
        return Err("Agent name cannot contain control characters");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Agent name cannot be empty");
    }
    if trimmed.starts_with('@') {
        return Err("Agent name cannot start with '@'");
    }
    if trimmed.chars().count() > MAX_LEN {
        return Err("Agent name exceeds 80 characters");
    }
    Ok(trimmed.to_owned())
}

/// Allocate the first unused short name from [`POOL`], falling back to numbered suffixes.
pub fn allocate<'a>(used: impl IntoIterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = used
        .into_iter()
        .map(key)
        .filter(|k| !k.is_empty())
        .collect();
    for &candidate in POOL {
        if !taken.contains(&key(candidate)) {
            return candidate.to_owned();
        }
    }
    for n in 2usize.. {
        for &base in POOL {
            let candidate = format!("{base}-{n}");
            if !taken.contains(&key(&candidate)) {
                return candidate;
            }
        }
    }
    unreachable!("unbounded suffix range")
}

/// Validate an explicitly requested name and reject duplicates in the same scope.
pub fn resolve_requested<'a>(
    requested: &str,
    used: impl IntoIterator<Item = &'a str>,
) -> Result<String, String> {
    let name = validate(requested).map_err(str::to_owned)?;
    let target = key(&name);
    if used
        .into_iter()
        .any(|existing| !existing.trim().is_empty() && key(existing) == target)
    {
        return Err(format!(
            "Agent name '{name}' is already in use in this group"
        ));
    }
    Ok(name)
}

/// Exclusive, cross-process section for "read names, choose one, apply it".
///
/// Group uniqueness is checked against a snapshot; without serializing the
/// whole check-and-apply step, two creators or renamers (CLI and sidebar
/// alike) can both see a name as free. The lock lives in the Forge home and is
/// released when dropped or when the process dies.
pub struct NameLock(std::fs::File);

impl NameLock {
    pub fn acquire(home: &std::path::Path) -> anyhow::Result<Self> {
        use anyhow::Context;
        std::fs::create_dir_all(home).context("create Forge home for the name lock")?;
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(home.join("agent-names.lock"))
            .context("open Agent name lock")?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self(file)),
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    anyhow::bail!("another Forge process is changing Agent names; retry")
                }
                Err(std::fs::TryLockError::Error(error)) => {
                    return Err(error).context("lock Agent names")
                }
            }
        }
    }
}

impl Drop for NameLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_lock_is_exclusive_until_dropped() {
        let home = tempfile::tempdir().unwrap();
        let first = NameLock::acquire(home.path()).unwrap();
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(home.path().join("agent-names.lock"))
            .unwrap();
        assert!(matches!(
            file.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(first);
        file.try_lock().unwrap();
    }

    #[test]
    fn allocates_short_unique_names_and_handles_exhaustion() {
        assert_eq!(allocate(std::iter::empty()), "Atlas");
        assert_eq!(allocate(["atlas"]), "Nova");
        assert_eq!(allocate(["Atlas", "Nova"]), "Orion");
        assert_eq!(allocate(POOL.iter().copied()), "Atlas-2");
    }

    #[test]
    fn validates_and_rejects_case_or_slug_collisions() {
        assert_eq!(validate("  Vega  ").unwrap(), "Vega");
        assert!(validate("").is_err());
        assert!(validate("   ").is_err());
        assert!(validate("@Atlas").is_err());
        assert!(validate("bad\nname").is_err());
        assert!(validate(&"a".repeat(MAX_LEN + 1)).is_err());
        assert!(resolve_requested("atlas", ["Atlas"]).is_err());
        assert!(resolve_requested("Auth Reviewer", ["auth-reviewer"]).is_err());
        assert_eq!(
            resolve_requested("Auth Reviewer", ["Atlas"]).unwrap(),
            "Auth Reviewer"
        );
    }
}
