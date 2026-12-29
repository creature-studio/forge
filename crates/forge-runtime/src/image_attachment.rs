//! Private, bounded image files for the local, positively identified Codex PTY.
//! This module proves process/file identity; the caller must also bind focus,
//! session epoch, foreground recheck and delivery to the same input operation.
//! Same-UID processes are not an isolation boundary. Never read a clipboard.
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ImageOwner {
    pub pid: u32,
    start: u64,
    tty: i32,
    dev: u64,
    ino: u64,
    uid: u32,
}

pub const MAX_IMAGE_BYTES: usize = 4 * 1024 * 1024;
const MAX_AGE_SECS: u64 = 24 * 60 * 60;

pub struct StagedImage {
    owner: ImageOwner,
    path: Option<PathBuf>,
}
impl StagedImage {
    pub fn path(&self) -> &Path {
        self.path.as_deref().expect("staged image")
    }
    pub fn keep(mut self) -> PathBuf {
        self.path.take().expect("staged image")
    }
}
impl Drop for StagedImage {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            cleanup(self.owner, &path);
        }
    }
}

/// The expected executable is selected from the launch specification, never
/// from the process name or a discovered descendant.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct CodexExecutable {
    dev: u64,
    ino: u64,
}

pub fn expected_codex(
    profile: Option<&str>,
    program: &str,
    search_path: Option<&std::ffi::OsStr>,
) -> Option<CodexExecutable> {
    if profile != Some("agent:codex") {
        return None;
    }
    imp::expected(program, search_path)
}

pub fn current_launched_codex(
    expected: Option<CodexExecutable>,
    direct_child: Option<u32>,
) -> Option<ImageOwner> {
    imp::current(direct_child?, expected?)
}

pub fn current_codex(profile: Option<&str>, direct_child: Option<u32>) -> Option<ImageOwner> {
    current_launched_codex(
        expected_codex(profile, "codex", std::env::var_os("PATH").as_deref()),
        direct_child,
    )
}

pub fn stage(owner: ImageOwner, mime: &str, bytes: &[u8]) -> io::Result<StagedImage> {
    let name = match mime {
        "image/png" => "image.png",
        "image/jpeg" => "image.jpg",
        _ => return Err(invalid()),
    };
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES || !signature(name, bytes) {
        return Err(invalid());
    }
    imp::stage(owner, name, bytes)
}

pub fn validate_staged(owner: ImageOwner, path: &Path) -> bool {
    imp::validate(owner, path)
}

pub fn cleanup(owner: ImageOwner, path: &Path) {
    imp::cleanup(owner, path)
}

/// Image files that outlive the paste, for a path that is sent as Group chat
/// text and read later by same-user agents. They are deliberately not bound to
/// a Codex process: nothing here is removed when a PTY or Forge session ends.
/// Retention is bounded by age and count; the oldest files are evicted first.
pub const SHARED_MAX_AGE_SECS: u64 = 7 * 24 * 60 * 60;
pub const SHARED_MAX_FILES: usize = 64;

pub fn stage_shared(mime: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    let (name, suffix) = match mime {
        "image/png" => ("image.png", ".png"),
        "image/jpeg" => ("image.jpg", ".jpg"),
        _ => return Err(invalid()),
    };
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES || !signature(name, bytes) {
        return Err(invalid());
    }
    shared::stage(suffix, bytes)
}

const SHARED_DIR_PREFIX: &str = "forge-group-images-";
const SHARED_FILE_PREFIX: &str = "group-";

/// Whether `path` has exactly the shape of a file written by `stage_shared`:
/// a safe absolute path ending in `forge-group-images-<uid>/group-<name>.png|jpg`.
/// A pure string check for presentation; it proves nothing about the file.
pub fn is_shared_image_path(path: &str) -> bool {
    if !safe_path(path) {
        return false;
    }
    let parts: Vec<_> = path[1..].split('/').collect();
    if parts.len() < 2 || parts.iter().any(|p| matches!(*p, "" | "." | "..")) {
        return false;
    }
    let uid = parts[parts.len() - 2].strip_prefix(SHARED_DIR_PREFIX);
    let stem = parts[parts.len() - 1]
        .strip_prefix(SHARED_FILE_PREFIX)
        .and_then(|name| {
            name.strip_suffix(".png")
                .or_else(|| name.strip_suffix(".jpg"))
        });
    uid.is_some_and(|u| !u.is_empty() && u.bytes().all(|c| c.is_ascii_digit()))
        && stem.is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
}

#[cfg(unix)]
mod shared {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::time::{Duration, SystemTime};

    const PREFIX: &str = SHARED_FILE_PREFIX;

    fn directory(base: &Path) -> io::Result<PathBuf> {
        // SAFETY: geteuid takes no arguments and cannot invalidate memory.
        let uid = unsafe { libc::geteuid() };
        let dir = fs::canonicalize(base)?.join(format!("{SHARED_DIR_PREFIX}{uid}"));
        if !dir.to_str().is_some_and(safe_path) {
            return Err(invalid());
        }
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        // symlink_metadata: a planted symlink or foreign directory is never used.
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o7777 != 0o700 {
            return Err(invalid());
        }
        Ok(dir)
    }

    fn sweep(dir: &Path) -> io::Result<()> {
        let mut kept = Vec::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if !name.to_str().is_some_and(|n| n.starts_with(PREFIX)) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let stale = SystemTime::now()
                .duration_since(modified)
                .is_ok_and(|age| age > Duration::from_secs(SHARED_MAX_AGE_SECS));
            if stale {
                let _ = fs::remove_file(entry.path());
            } else {
                kept.push((modified, entry.path()));
            }
        }
        // Leave room for the file about to be written.
        kept.sort();
        let excess = (kept.len() + 1).saturating_sub(SHARED_MAX_FILES);
        for (_, path) in kept.into_iter().take(excess) {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }

    pub(super) fn stage(suffix: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        stage_in(&std::env::temp_dir(), suffix, bytes)
    }

    pub(super) fn stage_in(base: &Path, suffix: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let dir = directory(base)?;
        sweep(&dir)?;
        // tempfile creates the file exclusively with mode 0600.
        let mut file = tempfile::Builder::new()
            .prefix(PREFIX)
            .suffix(suffix)
            .rand_bytes(16)
            .tempfile_in(&dir)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        debug_assert_eq!(
            file.as_file().metadata()?.permissions().mode() & 0o777,
            0o600
        );
        let (_, path) = file.keep().map_err(|e| e.error)?;
        if !path.to_str().is_some_and(safe_path) {
            let _ = fs::remove_file(&path);
            return Err(invalid());
        }
        Ok(path)
    }
}

#[cfg(not(unix))]
mod shared {
    use super::*;
    pub(super) fn stage(_: &str, _: &[u8]) -> io::Result<PathBuf> {
        Err(invalid())
    }
}

pub fn bracketed_path(owner: ImageOwner, path: &Path) -> io::Result<Vec<u8>> {
    if !validate_staged(owner, path) {
        return Err(invalid());
    }
    let path = path.to_str().filter(|s| safe_path(s)).ok_or_else(invalid)?;
    let mut result = b"\x1b[200~".to_vec();
    result.extend_from_slice(path.as_bytes());
    result.extend_from_slice(b"\x1b[201~");
    Ok(result)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "Invalid image attachment")
}

fn safe_path(s: &str) -> bool {
    s.len() <= 4096
        && s.starts_with('/')
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_' | b'.'))
}

fn signature(name: &str, data: &[u8]) -> bool {
    match name {
        "image.png" => {
            data.len() >= 33
                && data.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
                && data[16..20] != [0; 4]
                && data[20..24] != [0; 4]
        }
        "image.jpg" => {
            data.len() >= 8 && data.starts_with(b"\xff\xd8\xff") && data.ends_with(b"\xff\xd9")
        }
        _ => false,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::ffi::{CString, OsStr};
    use std::fs::{self, File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    use std::time::{Duration, SystemTime};

    fn uid() -> u32 {
        // SAFETY: libc geteuid takes no arguments and cannot invalidate memory.
        unsafe { libc::geteuid() }
    }

    fn stat_identity(pid: u32) -> Option<(u64, i32)> {
        let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // A comm can contain parentheses/spaces, so split after its last ')'.
        let (cmd, fields) = text.rsplit_once(')')?;
        if cmd.split_once(' ')?.0.parse::<u32>().ok()? != pid {
            return None;
        }
        let fields: Vec<_> = fields.split_whitespace().take(20).collect();
        let field = |i: usize| fields.get(i).copied();
        let state = field(0)?;
        let pgrp = field(2)?.parse::<u32>().ok()?;
        let tty = field(4)?.parse::<i32>().ok()?;
        let foreground = field(5)?.parse::<u32>().ok()?;
        let start = field(19)?.parse::<u64>().ok()?;
        if matches!(state, "Z" | "X" | "x")
            || pgrp != pid
            || foreground != pid
            || tty == 0
            || start == 0
        {
            return None;
        }
        Some((start, tty))
    }

    fn executable(path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
    }

    fn elf(path: &Path) -> Option<CodexExecutable> {
        let mut file = File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        let mut magic = [0; 4];
        file.read_exact(&mut magic).ok()?;
        if !meta.is_file() || meta.mode() & 0o111 == 0 || magic != *b"\x7fELF" {
            return None;
        }
        Some(CodexExecutable {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }

    fn manifest(path: &Path) -> Option<serde_json::Value> {
        const LIMIT: u64 = 128 * 1024;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > LIMIT {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }

    // Codex's official npm launcher uses execve on supported Node versions.
    // Recognize only the canonical package entry and its declared, matching
    // platform package; arbitrary shell/node wrappers remain unsupported.
    fn npm_vendor(launcher: &Path) -> Option<CodexExecutable> {
        let launcher = fs::canonicalize(launcher).ok()?;
        if launcher.file_name()?.to_str()? != "codex.js" {
            return None;
        }
        let bin = launcher.parent()?;
        if bin.file_name()?.to_str()? != "bin" {
            return None;
        }
        let pkg = bin.parent()?;
        if pkg.file_name()?.to_str()? != "codex"
            || pkg.parent()?.file_name()?.to_str()? != "@openai"
        {
            return None;
        }
        let root = manifest(&pkg.join("package.json"))?;
        if root["name"].as_str()? != "@openai/codex"
            || root["bin"]["codex"].as_str()? != "bin/codex.js"
        {
            return None;
        }
        let version = root["version"].as_str()?;
        if version.is_empty()
            || version.len() > 80
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        {
            return None;
        }
        let (arch, triple) = match std::env::consts::ARCH {
            "x86_64" => ("x64", "x86_64-unknown-linux-musl"),
            "aarch64" => ("arm64", "aarch64-unknown-linux-musl"),
            _ => return None,
        };
        let alias = format!("@openai/codex-linux-{arch}");
        let platform_version = format!("{version}-linux-{arch}");
        if root["optionalDependencies"][&alias].as_str()?
            != format!("npm:@openai/codex@{platform_version}")
        {
            return None;
        }
        let dep = fs::canonicalize(pkg.join("node_modules").join(&alias)).ok()?;
        let meta = manifest(&dep.join("package.json"))?;
        if meta["name"].as_str()? != "@openai/codex"
            || meta["version"].as_str()? != platform_version
            || !meta["os"]
                .as_array()?
                .iter()
                .any(|v| v.as_str() == Some("linux"))
            || !meta["cpu"]
                .as_array()?
                .iter()
                .any(|v| v.as_str() == Some(arch))
        {
            return None;
        }
        let binary = fs::canonicalize(dep.join("vendor").join(triple).join("bin/codex")).ok()?;
        if !binary.starts_with(&dep) {
            return None;
        }
        elf(&binary)
    }

    pub(super) fn expected(program: &str, search_path: Option<&OsStr>) -> Option<CodexExecutable> {
        let path = Path::new(program);
        let path = if path.is_absolute() {
            path.to_owned()
        } else if program == "codex" {
            let mut selected = None;
            for entry in std::env::split_paths(search_path?) {
                // A relative or empty entry before a match has an unknown
                // launch-cwd meaning here. Never skip it and bless a later ELF.
                if !entry.is_absolute() {
                    return None;
                }
                let candidate = entry.join("codex");
                if executable(&candidate) {
                    selected = Some(candidate);
                    break;
                }
            }
            selected?
        } else {
            return None;
        };
        if !executable(&path) || path.file_name()?.to_str()? != "codex" {
            return None;
        }
        elf(&path).or_else(|| npm_vendor(&path))
    }

    pub(super) fn current(pid: u32, expected: CodexExecutable) -> Option<ImageOwner> {
        if pid == 0 {
            return None;
        }
        let process = PathBuf::from(format!("/proc/{pid}"));
        if fs::metadata(&process).ok()?.uid() != uid() {
            return None;
        }
        let (start, tty) = stat_identity(pid)?;
        let exe = fs::metadata(process.join("exe")).ok()?;
        if (exe.dev(), exe.ino()) != (expected.dev, expected.ino) {
            return None;
        }
        // A start tick and tty/foreground check reject a changed/reused PID.
        if stat_identity(pid)? != (start, tty) || fs::metadata(&process).ok()?.uid() != uid() {
            return None;
        }
        Some(ImageOwner {
            pid,
            start,
            tty,
            dev: exe.dev(),
            ino: exe.ino(),
            uid: uid(),
        })
    }

    fn root() -> io::Result<PathBuf> {
        let root = fs::canonicalize(std::env::temp_dir())?;
        if !root.to_str().is_some_and(safe_path) {
            return Err(invalid());
        }
        Ok(root)
    }

    fn prefix(owner: ImageOwner) -> String {
        format!(
            "forge-image-{}-{}-{:x}-{:x}-{:x}-{}-",
            owner.pid, owner.start, owner.tty as u32, owner.dev, owner.ino, owner.uid
        )
    }

    fn owner_shape(owner: ImageOwner) -> bool {
        owner.pid != 0 && owner.start != 0 && owner.tty != 0 && owner.ino != 0 && owner.uid == uid()
    }

    fn cstr(s: &OsStr) -> io::Result<CString> {
        CString::new(s.as_bytes()).map_err(|_| invalid())
    }

    fn open_relative(dir: &File, name: &CString, directory: bool) -> io::Result<File> {
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | libc::O_NONBLOCK
            | if directory { libc::O_DIRECTORY } else { 0 };
        // SAFETY: name is NUL-terminated, dirfd is live. O_NOFOLLOW disallows
        // following the relative entry as a symlink.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: exclusive ownership of successful new fd.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    struct PrivateFile {
        root: File,
        dirname: CString,
        dir: File,
        name: CString,
        file: File,
    }

    fn open_private(owner: ImageOwner, path: &Path) -> io::Result<PrivateFile> {
        if !owner_shape(owner) || !path.to_str().is_some_and(safe_path) {
            return Err(invalid());
        }
        let rootpath = root()?;
        let dirpath = path.parent().ok_or_else(invalid)?;
        if dirpath.parent() != Some(rootpath.as_path()) {
            return Err(invalid());
        }
        let dirname = dirpath
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(invalid)?;
        if !dirname
            .strip_prefix(&prefix(owner))
            .is_some_and(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            return Err(invalid());
        }
        let basename = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(invalid)?;
        if !matches!(basename, "image.png" | "image.jpg") {
            return Err(invalid());
        }
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(rootpath)?;
        let dirname = cstr(OsStr::new(dirname))?;
        let dir = open_relative(&root, &dirname, true)?;
        let dm = dir.metadata()?;
        if !dm.is_dir() || dm.uid() != owner.uid || dm.mode() & 0o7777 != 0o700 {
            return Err(invalid());
        }
        let name = cstr(OsStr::new(basename))?;
        let file = open_relative(&dir, &name, false)?;
        let fm = file.metadata()?;
        if !fm.is_file() || fm.uid() != owner.uid || fm.mode() & 0o7777 != 0o600 || fm.nlink() != 1
        {
            return Err(invalid());
        }
        Ok(PrivateFile {
            root,
            dirname,
            dir,
            name,
            file,
        })
    }

    pub(super) fn stage(owner: ImageOwner, name: &str, bytes: &[u8]) -> io::Result<StagedImage> {
        if !owner_shape(owner) {
            return Err(invalid());
        }
        let rootpath = root()?;
        let dir = tempfile::Builder::new()
            .prefix(&prefix(owner))
            .permissions(fs::Permissions::from_mode(0o700))
            .rand_bytes(12)
            .tempdir_in(&rootpath)?;
        // Disarm TempDir's recursive destructor immediately. Cleanup only
        // removes the known file and empty parent directory, never recursively.
        let dirpath = dir.keep();
        let path = dirpath.join(name);
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            if !validate(owner, &path) {
                return Err(invalid());
            }
            Ok(StagedImage {
                owner,
                path: Some(path.clone()),
            })
        })();
        if result.is_err() {
            cleanup(owner, &path);
            // Only the known empty directory (cannot remove nonempty/symlink).
            let _ = fs::remove_dir(&dirpath);
        }
        result
    }

    pub(super) fn validate(owner: ImageOwner, path: &Path) -> bool {
        let Ok(mut entry) = open_private(owner, path) else {
            return false;
        };
        let Ok(m) = entry.file.metadata() else {
            return false;
        };
        if m.len() == 0
            || m.len() > MAX_IMAGE_BYTES as u64
            || m.modified()
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .is_none_or(|age| age > Duration::from_secs(MAX_AGE_SECS))
        {
            return false;
        }
        let mut data = Vec::new();
        if Read::by_ref(&mut entry.file)
            .take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .is_err()
            || data.len() as u64 != m.len()
        {
            return false;
        }
        let Ok(name) = entry.name.to_str() else {
            return false;
        };
        signature(name, &data)
    }

    fn still_same(dir: &File, name: &CString, file: &File, directory: bool) -> bool {
        let Ok(a) = open_relative(dir, name, directory).and_then(|f| f.metadata()) else {
            return false;
        };
        let Ok(b) = file.metadata() else {
            return false;
        };
        (a.dev(), a.ino(), a.uid(), a.mode()) == (b.dev(), b.ino(), b.uid(), b.mode())
    }

    pub(super) fn cleanup(owner: ImageOwner, path: &Path) {
        // Age/signature are not required for cleanup: stale/partially written
        // images in an identity-bound private directory still must be removable.
        let Ok(entry) = open_private(owner, path) else {
            return;
        };
        if !still_same(&entry.dir, &entry.name, &entry.file, false)
            || !still_same(&entry.root, &entry.dirname, &entry.dir, true)
        {
            return;
        }
        // SAFETY: descriptors bound to the verified parent; unlinkat on a
        // name never descends into a symlink. AT_REMOVEDIR removes only empty dir.
        unsafe {
            if libc::unlinkat(entry.dir.as_raw_fd(), entry.name.as_ptr(), 0) == 0
                && still_same(&entry.root, &entry.dirname, &entry.dir, true)
            {
                libc::unlinkat(
                    entry.root.as_raw_fd(),
                    entry.dirname.as_ptr(),
                    libc::AT_REMOVEDIR,
                );
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use super::*;
    pub(super) fn expected(_: &str, _: Option<&std::ffi::OsStr>) -> Option<CodexExecutable> {
        None
    }
    pub(super) fn current(_: u32, _: CodexExecutable) -> Option<ImageOwner> {
        None
    }
    pub(super) fn stage(_: ImageOwner, _: &str, _: &[u8]) -> io::Result<StagedImage> {
        Err(invalid())
    }
    pub(super) fn validate(_: ImageOwner, _: &Path) -> bool {
        false
    }
    pub(super) fn cleanup(_: ImageOwner, _: &Path) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn owner() -> ImageOwner {
        ImageOwner {
            pid: 90001,
            start: 42,
            tty: 7,
            dev: 1,
            ino: 2,
            uid: unsafe { libc::geteuid() },
        }
    }
    fn png() -> Vec<u8> {
        // Synthetic 1x1 RGBA PNG header; downstream image decoding is separate.
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\0\0\0\0".to_vec()
    }
    #[test]
    fn launch_identity_matches_only_direct_elf_or_declared_npm_vendor() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let exe = base.join("codex");
        fs::copy("/bin/true", &exe).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let direct = expected_codex(Some("agent:codex"), exe.to_str().unwrap(), None).unwrap();
        let m = fs::metadata(&exe).unwrap();
        assert_eq!((direct.dev, direct.ino), (m.dev(), m.ino()));
        assert!(expected_codex(Some("agent:codex"), "codex", None).is_none());
        for ambiguous in ["", "."] {
            let path = std::env::join_paths([Path::new(ambiguous), base]).unwrap();
            assert!(expected_codex(Some("agent:codex"), "codex", Some(&path)).is_none());
        }
        let path = std::env::join_paths([base, Path::new(".")]).unwrap();
        assert_eq!(
            expected_codex(Some("agent:codex"), "codex", Some(&path)),
            Some(direct)
        );
        assert_eq!(
            expected_codex(Some("agent:codex"), "codex", Some(base.as_os_str())),
            Some(direct)
        );
        assert!(expected_codex(Some("agent:other"), exe.to_str().unwrap(), None).is_none());

        // A wrapper is never sufficient even when executable and named codex.
        let wrapper = base.join("wrapper");
        fs::create_dir(&wrapper).unwrap();
        let w = wrapper.join("codex");
        fs::write(&w, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&w, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(expected_codex(Some("agent:codex"), w.to_str().unwrap(), None).is_none());

        let (arch, triple) = match std::env::consts::ARCH {
            "x86_64" => ("x64", "x86_64-unknown-linux-musl"),
            "aarch64" => ("arm64", "aarch64-unknown-linux-musl"),
            _ => return,
        };
        let pkg = base.join("node_modules/@openai/codex");
        let alias = format!("@openai/codex-linux-{arch}");
        let dep = pkg.join("node_modules").join(&alias);
        let vendor = dep.join("vendor").join(triple).join("bin/codex");
        fs::create_dir_all(vendor.parent().unwrap()).unwrap();
        fs::create_dir_all(pkg.join("bin")).unwrap();
        let launcher = pkg.join("bin/codex.js");
        fs::write(&launcher, "#!/usr/bin/env node\n").unwrap();
        fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
        let shim = base.join("npm-bin");
        fs::create_dir(&shim).unwrap();
        let command = shim.join("codex");
        symlink(&launcher, &command).unwrap();
        fs::copy(&exe, &vendor).unwrap();
        let root = serde_json::json!({"name":"@openai/codex","version":"0.180.0","bin":{"codex":"bin/codex.js"},"optionalDependencies":{alias:format!("npm:@openai/codex@0.180.0-linux-{arch}")}});
        let platform = serde_json::json!({"name":"@openai/codex","version":format!("0.180.0-linux-{arch}"),"os":["linux"],"cpu":[arch]});
        assert!(expected_codex(Some("agent:codex"), command.to_str().unwrap(), None).is_none());
        fs::write(pkg.join("package.json"), root.to_string()).unwrap();
        fs::write(dep.join("package.json"), platform.to_string()).unwrap();
        let expected =
            expected_codex(Some("agent:codex"), command.to_str().unwrap(), None).unwrap();
        let m = fs::metadata(&vendor).unwrap();
        assert_eq!((expected.dev, expected.ino), (m.dev(), m.ino()));
        assert_ne!(expected, direct);
        // Same basename and bytes in a different inode are not equivalent.
        fs::rename(&vendor, vendor.with_extension("old")).unwrap();
        fs::copy(&exe, &vendor).unwrap();
        assert_ne!(
            expected_codex(Some("agent:codex"), command.to_str().unwrap(), None),
            Some(expected)
        );
        fs::write(dep.join("package.json"), "{ }").unwrap();
        assert!(expected_codex(Some("agent:codex"), command.to_str().unwrap(), None).is_none());
        fs::write(dep.join("package.json"), platform.to_string()).unwrap();
        fs::remove_file(&vendor).unwrap();
        symlink(&exe, &vendor).unwrap();
        assert!(expected_codex(Some("agent:codex"), command.to_str().unwrap(), None).is_none());
    }
    #[test]
    fn exact_bracketed_paste_and_private_cleanup() {
        let image = stage(owner(), "image/png", &png()).unwrap();
        let path = image.path().to_owned();
        let expected = format!("\x1b[200~{}\x1b[201~", path.display()).into_bytes();
        assert_eq!(bracketed_path(owner(), &path).unwrap(), expected);
        assert!(validate_staged(owner(), &path));
        let mut other = owner();
        other.start += 1;
        assert!(!validate_staged(other, &path));
        cleanup(other, &path);
        assert!(path.exists());
        drop(image);
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }
    #[test]
    fn shared_path_grammar_matches_only_staged_files() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = shared::stage_in(tmp.path(), ".png", &png()).unwrap();
        let staged = staged.to_str().unwrap();
        assert!(is_shared_image_path(staged), "{staged}");
        for ok in [
            "/tmp/forge-group-images-1000/group-a_B-9.png",
            "/x/forge-group-images-0/group-Q.jpg",
        ] {
            assert!(is_shared_image_path(ok), "{ok}");
        }
        for no in [
            "",
            "group-a.png",
            "/tmp/group-a.png",
            "/tmp/forge-group-images-1000/image.png",
            "/tmp/forge-group-images-1000/group-.png",
            "/tmp/forge-group-images-1000/group-a.gif",
            "/tmp/forge-group-images-1000/group-a.png.txt",
            "/tmp/forge-group-images-/group-a.png",
            "/tmp/forge-group-images-1x/group-a.png",
            "/tmp/forge-group-images-1000/sub/group-a.png/",
            "/tmp/forge-group-images-1000/../group-a.png",
            "/tmp/forge-group-images-1000/group-a b.png",
            "~/forge-group-images-1000/group-a.png",
        ] {
            assert!(!is_shared_image_path(no), "{no}");
        }
    }

    #[test]
    fn shared_image_is_private_durable_and_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let stage = |bytes: &[u8]| shared::stage_in(tmp.path(), ".png", bytes);
        let path = stage(&png()).unwrap();
        assert!(path.to_str().is_some_and(safe_path));
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            0o600
        );
        assert_eq!(
            fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o700
        );
        assert_eq!(fs::read(&path).unwrap(), png());
        // Codex-owner cleanup never removes a shared image.
        cleanup(owner(), &path);
        assert!(path.exists());
        assert!(stage_shared("text/plain", &png()).is_err());
        assert!(stage_shared("image/png", b"not an image at all, but long enough......").is_err());
        assert!(stage_shared("image/jpeg", &[0; MAX_IMAGE_BYTES + 1]).is_err());

        // Stale files are swept on the next stage; fresh ones stay.
        let old =
            std::time::SystemTime::now() - std::time::Duration::from_secs(SHARED_MAX_AGE_SECS + 60);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let next = stage(&png()).unwrap();
        assert!(!path.exists() && next.exists());

        // The count cap evicts the oldest and never an unrelated file.
        let dir = next.parent().unwrap().to_owned();
        let other = dir.join("keep.txt");
        fs::write(&other, "x").unwrap();
        for _ in 0..SHARED_MAX_FILES + 8 {
            stage(&png()).unwrap();
        }
        let count = fs::read_dir(&dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_str()
                    .unwrap()
                    .starts_with("group-")
            })
            .count();
        assert_eq!(count, SHARED_MAX_FILES);
        assert!(other.exists());

        // A symlinked or wrongly permitted store is refused.
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(stage(&png()).is_err());
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let link = tempfile::tempdir().unwrap();
        let moved = link.path().join("real");
        fs::rename(&dir, &moved).unwrap();
        symlink(&moved, &dir).unwrap();
        assert!(stage(&png()).is_err());
    }
    #[test]
    fn invalid_inputs_unknown_profiles_and_control_characters() {
        assert!(current_codex(Some("agent:other"), Some(std::process::id())).is_none());
        assert!(current_codex(Some("agent:codex"), None).is_none());
        assert!(stage(owner(), "text/plain", &png()).is_err());
        assert!(stage(owner(), "image/png", b"\x89PNG\r\n\x1a\n").is_err());
        assert!(stage(owner(), "image/jpeg", &[0; MAX_IMAGE_BYTES + 1]).is_err());
        assert!(!safe_path("/tmp/unsafe\npath"));
        assert!(!safe_path("/tmp/unsafe\x1b[201~"));
        assert!(!validate_staged(
            owner(),
            Path::new("/tmp/../tmp/image.png")
        ));
    }
    #[test]
    fn symlinks_and_stale_age_are_not_pasteable() {
        let path = stage(owner(), "image/png", &png()).unwrap().keep();
        let dir = path.parent().unwrap();
        let unrelated = dir.join("unrelated");
        fs::rename(&path, &unrelated).unwrap();
        symlink(&unrelated, &path).unwrap();
        assert!(!validate_staged(owner(), &path));
        cleanup(owner(), &path);
        assert!(unrelated.is_file());
        fs::remove_file(&path).unwrap();
        fs::rename(&unrelated, &path).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(MAX_AGE_SECS + 60);
        file.set_modified(old).unwrap();
        assert!(!validate_staged(owner(), &path));
        assert!(bracketed_path(owner(), &path).is_err());
        cleanup(owner(), &path);
        assert!(!dir.exists());
    }
}
