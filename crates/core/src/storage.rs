//! Temporary files contain only an export in progress, never source documents.
//! The per-user macOS temp directory stays on the data volume. Never keep a
//! journal of export paths or scan the user's folders on startup.
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

fn owner() -> u32 {
    // SAFETY: this just reads the process's effective user identifier.
    unsafe { libc::geteuid() }
}

fn root() -> PathBuf {
    std::env::temp_dir().join(format!("privacy-studio-{}-v1", owner()))
}

fn private_root(path: &Path, create: bool) -> io::Result<fs::Metadata> {
    if !path.is_absolute() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => (),
        }
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != owner() || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(meta)
}

pub fn new_export(parent: &Path, pdf: bool) -> io::Result<NamedTempFile> {
    let dir = root();
    let scratch = private_root(&dir, true)?;
    let same_volume = fs::metadata(parent)?.dev() == scratch.dev();
    let prefix = format!(".privacy-studio-v1-{}-", std::process::id());
    let mut builder = tempfile::Builder::new();
    builder
        .prefix(&prefix)
        .rand_bytes(16)
        .suffix(if pdf { ".pdf" } else { ".out" })
        .permissions(fs::Permissions::from_mode(0o600));
    // Cross-volume moves cannot be atomic. Stage on the selected volume
    // instead. Its path is never saved. Ordinary error/cancel drops the file.
    let file = builder.tempfile_in(if same_volume { dir.as_path() } else { parent })?;
    let meta = file.as_file().metadata()?;
    if meta.uid() != owner() || meta.mode() & 0o077 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

/// No signals are sent. A live or inaccessible PID is always left alone.
pub fn abandoned(name: &str, prefix: &str) -> bool {
    let Some((process, tail)) = name.strip_prefix(prefix).and_then(|s| s.split_once('-')) else {
        return false;
    };
    if tail.len() != 16 || !tail.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let Ok(pid) = process.parse::<libc::pid_t>() else {
        return false;
    };
    if pid <= 0 || pid.to_string() != process {
        return false;
    }
    // SAFETY: signal zero tests existence and permissions only.
    unsafe {
        libc::kill(pid, 0) == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
}

fn reap(dir: &Path) -> io::Result<usize> {
    private_root(dir, false)?;
    let mut removed = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(stem) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".out").or_else(|| s.strip_suffix(".pdf")))
        else {
            continue;
        };
        if !abandoned(stem, ".privacy-studio-v1-") {
            continue;
        }
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.is_file() && meta.uid() == owner() && meta.mode() & 0o077 == 0 && meta.nlink() == 1
        {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

pub fn clear_abandoned_exports() -> io::Result<usize> {
    match reap(&root()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        result => result,
    }
}
