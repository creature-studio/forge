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

pub fn current_codex(profile: Option<&str>, direct_child: Option<u32>) -> Option<ImageOwner> {
    if profile != Some("agent:codex") {
        return None;
    }
    imp::current(direct_child?)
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
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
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

    fn path_exe() -> Option<fs::Metadata> {
        let path = std::env::var_os("PATH")?;
        // Choose the first executable named codex exactly, as PATH resolution
        // would. Don't accept mere basename/comm or a shell wrapper.
        std::env::split_paths(&path)
            .filter_map(|p| {
                let exe = p.join("codex");
                let m = fs::metadata(exe).ok()?;
                (m.is_file() && m.mode() & 0o111 != 0).then_some(m)
            })
            .next()
    }

    pub(super) fn current(pid: u32) -> Option<ImageOwner> {
        if pid == 0 {
            return None;
        }
        let process = PathBuf::from(format!("/proc/{pid}"));
        if fs::metadata(&process).ok()?.uid() != uid() {
            return None;
        }
        let (start, tty) = stat_identity(pid)?;
        let expected = path_exe()?;
        let exe = fs::metadata(process.join("exe")).ok()?;
        if (exe.dev(), exe.ino()) != (expected.dev(), expected.ino()) {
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
    pub(super) fn current(_: u32) -> Option<ImageOwner> {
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
