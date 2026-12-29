//! The signed bundle is read-only. A downloaded revision is published only after
//! all files pass length and SHA-256 checks. No document can enter this interface.
use crate::settings::{Outcome, home, private_dir};
pub use privacy_redaction::weights::{Manifest, Package};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs,
    io::{Read, Write},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone)]
pub struct Locations {
    pub data: PathBuf,
    pub runtime: PathBuf,
    pub supplied: PathBuf,
    pub bundled: bool,
}
impl Locations {
    pub fn discover() -> Self {
        let data = home().join("Library/Application Support/Privacy Studio");
        let exe = std::env::current_exe().unwrap_or_default();
        if let Some(contents) = exe.parent().and_then(Path::parent)
            && contents.ends_with("Contents")
            && exe.parent().is_some_and(|p| p.ends_with("MacOS"))
        {
            return Self {
                data,
                runtime: contents.join("Frameworks/libonnxruntime.1.32.0.dylib"),
                supplied: contents.join("Resources/Models/astrlink-guard/int8"),
                bundled: true,
            };
        }
        Self {
            data,
            runtime: std::env::var_os("PS_ORT_LIB")
                .map(PathBuf::from)
                .unwrap_or_default(),
            supplied: std::env::var_os("PS_MODEL_DIR")
                .map(PathBuf::from)
                .unwrap_or_default(),
            bundled: false,
        }
    }
    pub fn encoder(&self) -> Option<PathBuf> {
        if !privacy_redaction::apple::supported_build() {
            return None;
        }
        if self.bundled {
            return Some(self.supplied.parent()?.parent()?.join("Guard.mlmodelc"));
        }
        std::env::var_os("PS_COREML_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }
    pub fn cleanup(&self) -> Outcome<()> {
        const ERROR: &str = "上次未完成的临时文件未能全部清理，请检查本机目录权限";
        privacy_redaction::storage::clear_abandoned_exports().map_err(|_| ERROR)?;
        self.clean_data().map_err(|_| ERROR)
    }
    fn clean_data(&self) -> std::io::Result<()> {
        use privacy_redaction::storage::abandoned;
        use std::os::unix::fs::MetadataExt;
        let owner = unsafe { libc::geteuid() };
        let private = |m: &fs::Metadata| m.uid() == owner && m.mode() & 0o077 == 0;
        let regular = |m: &fs::Metadata| m.is_file() && private(m) && m.nlink() == 1;
        let meta = fs::symlink_metadata(&self.data)?;
        if !meta.is_dir() || !private(&meta) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        for entry in fs::read_dir(&self.data)? {
            let entry = entry?;
            if entry
                .file_name()
                .to_str()
                .is_some_and(|s| abandoned(s, ".settings-v1-"))
                && regular(&fs::symlink_metadata(entry.path())?)
            {
                fs::remove_file(entry.path())?
            }
        }
        let parent = self.data.join("Models");
        match fs::symlink_metadata(&parent) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(m) if m.is_dir() && private(&m) => (),
            _ => return Err(std::io::ErrorKind::PermissionDenied.into()),
        }
        let known = [Package::Paddle, Package::Filter, Package::Guard].map(|p| p.manifest());
        for entry in fs::read_dir(parent)? {
            let entry = entry?;
            if !entry
                .file_name()
                .to_str()
                .is_some_and(|s| abandoned(s, ".install-v1-"))
            {
                continue;
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if !meta.is_dir() || !private(&meta) {
                continue;
            }
            let files = fs::read_dir(entry.path())?.collect::<std::io::Result<Vec<_>>>()?;
            if files
                .iter()
                .any(|f| !fs::symlink_metadata(f.path()).is_ok_and(|m| regular(&m)))
                || !known.iter().any(|m| {
                    files
                        .iter()
                        .all(|f| m.files.iter().any(|p| f.file_name() == p.name.as_str()))
                })
            {
                continue;
            }
            for f in files {
                fs::remove_file(f.path())?
            }
            fs::remove_dir(entry.path())?;
        }
        Ok(())
    }

    pub fn managed(&self) -> PathBuf {
        self.directory(Package::Guard)
    }
    pub fn directory(&self, pkg: Package) -> PathBuf {
        self.data.join("Models").join(pkg.manifest().directory)
    }
    pub fn active(&self) -> PathBuf {
        let managed = self.managed();
        if managed.symlink_metadata().is_ok() {
            managed
        } else {
            self.supplied.clone()
        }
    }
    pub fn installed(&self) -> bool {
        Manifest::current().available(&self.active())
    }
    pub fn remove(&self) -> Outcome<()> {
        self.remove_package(Package::Guard)
    }
    pub fn remove_package(&self, pkg: Package) -> Outcome<()> {
        let target = self.directory(pkg);
        let parent = target.parent().ok_or("模型路径无效")?;
        private_dir(&self.data)?;
        private_dir(parent)?;
        let manifest = pkg.manifest();
        if !target.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err("未找到本应用安装的副本");
        }
        for item in fs::read_dir(&target).map_err(|_| "无法检查模型目录")? {
            let entry = item.map_err(|_| "无法检查模型目录")?;
            if !entry.file_type().is_ok_and(|t| t.is_file())
                || !manifest
                    .files
                    .iter()
                    .any(|file| entry.file_name() == file.name.as_str())
            {
                return Err("模型目录含其他文件，已取消移除");
            }
        }
        for file in manifest.files {
            match fs::remove_file(target.join(file.name)) {
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(_) => return Err("无法移除本地模型文件"),
            }
        }
        fs::remove_dir(target).map_err(|_| "模型目录未能清空")
    }

    pub fn install(&self, download: bool, progress: impl FnMut(u64, u64) -> bool) -> Outcome<()> {
        self.install_package(
            Package::Guard,
            (!download).then_some(self.supplied.as_path()),
            progress,
        )
    }
    pub fn install_package(
        &self,
        pkg: Package,
        local: Option<&Path>,
        mut progress: impl FnMut(u64, u64) -> bool,
    ) -> Outcome<()> {
        let manifest = pkg.manifest();
        private_dir(&self.data)?;
        let parent = self.data.join("Models");
        private_dir(&parent)?;
        let target = self.directory(pkg);
        if target.symlink_metadata().is_ok() {
            return Err("此版本已有本地副本，请先移除副本");
        }
        use std::os::unix::fs::PermissionsExt;
        let prefix = format!(".install-v1-{}-", std::process::id());
        let staging = tempfile::Builder::new()
            .prefix(&prefix)
            .rand_bytes(16)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&parent)
            .map_err(|_| "无法创建安装目录")?;
        let client = if local.is_none() {
            let policy = reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                if attempt.previous().len() >= 6 || !allowed_url(url) {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            });
            Some(
                reqwest::blocking::Client::builder()
                    .https_only(true)
                    .no_proxy()
                    .redirect(policy)
                    .connect_timeout(Duration::from_secs(12))
                    .timeout(Duration::from_secs(90))
                    .build()
                    .map_err(|_| "无法建立模型下载连接")?,
            )
        } else {
            None
        };
        let mut completed = 0;
        let total = manifest.bytes();
        for file in &manifest.files {
            let (name, size, expected) = (&file.name, &file.size, &file.sha256);
            if !progress(completed, total) {
                return Err("安装已取消");
            }
            let mut writer = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(staging.path().join(name))
                .map_err(|_| "无法写入模型")?;
            let mut hash = Sha256::new();
            let mut bytes = 0u64;
            let mut buf = [0u8; 65536];
            while bytes < *size {
                if !progress(completed + bytes, total) {
                    return Err("安装已取消");
                }
                let (mut source, end): (Box<dyn Read>, u64) = if let Some(client) = &client {
                    let (stream, end) = fetch_part(client, file, bytes)?;
                    (Box::new(stream), end)
                } else {
                    let source = local.ok_or("缺少文件目录")?;
                    if !source.is_absolute()
                        || !source
                            .join(name)
                            .symlink_metadata()
                            .is_ok_and(|m| m.is_file() && m.len() == *size)
                    {
                        return Err("所选目录缺少对应版本的文件");
                    }
                    let input = fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
                        .open(source.join(name))
                        .map_err(|_| "无法读取本机模型")?;
                    if !input
                        .metadata()
                        .is_ok_and(|m| m.is_file() && m.len() == *size)
                    {
                        return Err("本机文件发生变化，请重新导入");
                    }
                    (Box::new(input), *size)
                };
                loop {
                    let n = source.read(&mut buf).map_err(|_| "模型传输中断")?;
                    if n == 0 {
                        break;
                    }
                    bytes += n as u64;
                    if bytes > end {
                        return Err("模型大小异常，已拒绝安装");
                    }
                    hash.update(&buf[..n]);
                    writer
                        .write_all(&buf[..n])
                        .map_err(|_| "无法保存模型，检查磁盘空间")?;
                    if !progress(completed + bytes, total) {
                        return Err("安装已取消");
                    }
                }
                if bytes != end {
                    return Err("模型传输中断，请重试");
                }
            }
            if bytes != *size || format!("{:x}", hash.finalize()) != *expected {
                return Err("模型校验失败，原模型未变更");
            }
            writer.sync_all().map_err(|_| "无法完成模型写入")?;
            completed += bytes;
        }
        if !progress(completed, total) {
            return Err("安装已取消");
        }
        publish_directory(staging.path(), &target)
    }
}

// Each HTTPS request has its own timeout. Check the exact interval before
// accepting bytes so a server ignoring Range can never corrupt a later part.
fn fetch_part(
    client: &reqwest::blocking::Client,
    file: &privacy_redaction::weights::File,
    start: u64,
) -> Outcome<(reqwest::blocking::Response, u64)> {
    const CHUNK: u64 = 8 << 20;
    let end = (start + CHUNK).min(file.size);
    let url = format!(
        "https://huggingface.co/{}/resolve/{}/{}",
        file.repo, file.revision, file.path
    );
    let mut req = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if file.size > CHUNK {
        req = req.header(reqwest::header::RANGE, format!("bytes={start}-{}", end - 1));
    }
    let r = req.send().map_err(|_| "下载失败，请检查本机网络后重试")?;
    if !allowed_url(r.url()) {
        return Err("模型源重定向未通过检查");
    }
    match r.status() {
        reqwest::StatusCode::PARTIAL_CONTENT => {
            let expected = format!("bytes {start}-{}/{}", end - 1, file.size);
            if r.headers()
                .get(reqwest::header::CONTENT_RANGE)
                .is_none_or(|v| v != expected.as_str())
            {
                return Err("下载分段不一致，已停止安装");
            }
            Ok((r, end))
        }
        reqwest::StatusCode::OK
            if start == 0 && (file.size <= CHUNK || r.content_length() == Some(file.size)) =>
        {
            Ok((r, file.size))
        }
        _ => Err("模型源未能返回指定版本或分段"),
    }
}

fn allowed_url(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port_or_known_default() == Some(443)
        && url.host_str().is_some_and(|h| {
            h == "huggingface.co" || h.ends_with(".huggingface.co") || h.ends_with(".hf.co")
        })
}
fn publish_directory(from: &Path, to: &Path) -> Outcome<()> {
    let path = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|_| "模型路径无效");
    let a = path(from)?;
    let b = path(to)?;
    // Both paths live in one application-owned directory. Never clobber an existing revision.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err("发布安装目录失败，未覆盖现有文件")
    }
}
