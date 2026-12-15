//! Leader-owned shared context and separate, immutable dispatch locations.
use super::*;

impl Task {
    pub(super) fn outbox(&self) -> String {
        match &self.team {
            Some(name) => format!(".forge/tasks/{name}/results"),
            None => ".forge/dispatch-outbox".into(),
        }
    }

    pub(super) fn use_team(&mut self, name: String) -> Result<()> {
        validate_id(&name)?;
        let context = format!(".forge/tasks/{name}/CONTEXT.md");
        self.context_files.retain(|p| p != &context);
        self.context_files.insert(0, context);
        ensure!(
            self.context_files.len() <= MAX_SHARED_FILES,
            "team context allows five additional documents"
        );
        self.team = Some(name);
        self.file_report = true;
        Ok(())
    }
}

fn create_file(dir: &File, name: &str, data: &[u8]) -> std::io::Result<()> {
    let leaf = CString::new(name)?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600 as libc::c_uint, // C variadic argument: mode_t is u16 on macOS.
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(data)?;
    file.sync_all()
}

pub(super) fn ignore_generated(forge: &File) -> Result<()> {
    // Both entry points may initialize a workspace concurrently.
    if let Err(e) = create_file(forge, ".gitignore", b"") {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.into());
        }
    }
    let mut file = open_at(forge, ".gitignore".as_ref(), libc::O_RDWR | libc::O_APPEND)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() },
        "expected a regular user-owned .forge/.gitignore"
    );
    file.lock()?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_RECORD + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_RECORD,
        ".forge/.gitignore too large"
    );
    let mut extra = String::new();
    for rule in ["/tasks/", "/dispatch-outbox/"] {
        if !bytes
            .split(|&b| b == b'\n')
            .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == rule.as_bytes())
        {
            if extra.is_empty() && !bytes.is_empty() && !bytes.ends_with(b"\n") {
                extra.push('\n');
            }
            extra.push_str(rule);
            extra.push('\n');
        }
    }
    if !extra.is_empty() {
        file.write_all(extra.as_bytes())?;
        file.sync_all()?;
    }
    Ok(())
}

pub(super) fn initialize(root: &Path, name: &str, brief: &str) -> Result<serde_json::Value> {
    validate_id(name)?;
    validate_text(brief)?;
    let forge = folder_at(&anchored_workspace(root)?, ".forge", true)?;
    ignore_generated(&forge)?;
    let tasks = folder_at(&forge, "tasks", true)?;
    let leaf = CString::new(name)?;
    if unsafe { libc::mkdirat(tasks.as_raw_fd(), leaf.as_ptr(), 0o700) } < 0 {
        return Err(std::io::Error::last_os_error())
            .context("cannot create shared task directory; existing tasks are never replaced");
    }
    let dir = folder_at(&tasks, name, false)?;
    create_file(&dir, "CONTEXT.md", brief.as_bytes())?;
    folder_at(&dir, "results", true)?;
    let path = format!(".forge/tasks/{name}");
    Ok(
        serde_json::json!({"team":name,"directory":path,"context":format!("{path}/CONTEXT.md"),"results":format!("{path}/results")}),
    )
}
