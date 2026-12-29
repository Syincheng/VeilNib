//! Pinned publisher manifests. Callers can select a package, never an arbitrary endpoint.
use anyhow::{Result, ensure};
use ort::{ep, session::Session};
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Package {
    Guard,
    Paddle,
    Filter,
}
#[derive(Deserialize)]
pub struct File {
    pub name: String,
    pub repo: String,
    pub revision: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Deserialize)]
pub struct Manifest {
    pub directory: String,
    pub version: String,
    pub title: String,
    pub files: Vec<File>,
}
impl Package {
    pub fn manifest(self) -> Manifest {
        let source = match self {
            Self::Paddle => include_str!("../../../models/paddle-ocr.json"),
            Self::Filter => include_str!("../../../models/privacy-filter.json"),
            Self::Guard => return Manifest::current(),
        };
        serde_json::from_str(source).expect("PACKAGE_MANIFEST")
    }
    pub fn verify(self, root: &Path) -> Result<()> {
        let manifest = self.manifest();
        ensure!(manifest.available(root), "WEIGHTS_MISSING");
        for file in &manifest.files {
            crate::guard::verify(&root.join(&file.name), Some(file.size), &file.sha256)?;
        }
        Ok(())
    }
}
impl Manifest {
    pub fn current() -> Self {
        #[derive(Deserialize)]
        struct GuardConfig {
            repo: String,
            revision: String,
            version: String,
            files: Vec<(String, u64, String)>,
        }
        let config: GuardConfig =
            serde_json::from_str(include_str!("../../../models/astrlink-guard.json"))
                .expect("GUARD_MANIFEST");
        let files = config
            .files
            .into_iter()
            .map(|(name, size, sha256)| File {
                revision: config.revision.clone(),
                repo: config.repo.clone(),
                path: format!("int8/{name}"),
                name,
                size,
                sha256,
            })
            .collect();
        Self {
            directory: config.revision,
            title: "AstrLink Guard".into(),
            version: config.version,
            files,
        }
    }
    pub fn available(&self, root: &Path) -> bool {
        root.is_absolute()
            && root.symlink_metadata().is_ok_and(|m| m.is_dir())
            && self.files.iter().all(|f| {
                root.join(&f.name)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == f.size)
            })
    }
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|v| v.size).sum()
    }
}

/// Use the application's existing ORT environment and verified dylib for all optional sessions.
pub fn cpu(environment: &ort::environment::Environment, model: &Path) -> Result<Session> {
    let mut builder = Session::builder(environment)?
        .with_intra_threads(std::thread::available_parallelism().map_or(1, |s| s.get().min(8)))
        .map_err(ort::Error::<()>::from)?
        .with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU)
        .map_err(ort::Error::<()>::from)?
        .with_execution_providers([ep::CPU::default().build().error_on_failure()])
        .map_err(ort::Error::<()>::from)?;
    Ok(builder.commit_from_file(model)?)
}
