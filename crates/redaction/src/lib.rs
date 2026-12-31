//! VeilNib local engine.
pub mod apple;
mod filter;
mod fusion;
pub use filter::PrivacyFilter;
mod guard;
mod model;
mod organizations;
mod rules;
mod session;
pub mod weights;
mod windows;

pub use fusion::fuse;
pub use guard::InferenceRuntime;
pub use privacy_core::*;
pub use rules::{RuleConfig, Rules};
pub use session::{Decision, ReviewSession, Style, Text};

pub struct Engine {
    guard: Option<guard::Guard>,
    rules: Rules,
    disabled: Vec<SensitiveKind>,
}

impl Engine {
    /// The app bundle always supplies explicit locations. No process-wide env mutations.
    pub fn local_at(
        config: RuleConfig,
        root: &std::path::Path,
        runtime: &std::path::Path,
        environment: &mut InferenceRuntime,
    ) -> Result<Self> {
        let rules = Rules::new(config)?;
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        Self::loaded(
            rules,
            guard::Guard::load_at(root, runtime, environment, threads),
        )
    }

    fn loaded(rules: Rules, result: anyhow::Result<guard::Guard>) -> Result<Self> {
        let guard = result.map_err(|e| {
            if e.to_string() == "RUNTIME_UNAVAILABLE" {
                EngineError::RuntimeUnavailable
            } else {
                EngineError::ModelUnavailable
            }
        })?;
        Ok(Self {
            guard: Some(guard),
            rules,
            disabled: Vec::new(),
        })
    }

    pub fn adaptive_at(
        config: RuleConfig,
        root: &std::path::Path,
        lib: &std::path::Path,
        runtime: &mut InferenceRuntime,
        program: &std::path::Path,
    ) -> Result<Self> {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
        Self::loaded(
            Rules::new(config)?,
            guard::Guard::adaptive(root, lib, runtime, program, threads),
        )
    }

    /// Explicit opt-in. This mode loses model-only names, addresses and other unstructured data.
    pub fn rules_only(config: RuleConfig) -> Result<Self> {
        Ok(Self {
            guard: None,
            rules: Rules::new(config)?,
            disabled: Vec::new(),
        })
    }

    pub fn set_disabled(&mut self, kinds: &[SensitiveKind]) {
        self.disabled = kinds.to_vec();
    }

    pub fn mode(&self) -> DetectionMode {
        if self.guard.is_some() {
            DetectionMode::Local
        } else {
            DetectionMode::RulesOnly
        }
    }
}

impl RedactionEngine for Engine {
    fn uses_native_core_ml(&self) -> bool {
        self.guard.as_ref().is_some_and(guard::Guard::native_active)
    }
    fn detect_with(&mut self, text: &str, progress: &mut Observer<'_>) -> Result<Detection> {
        if !progress(Progress::Rules) {
            return Err(EngineError::Cancelled);
        }
        let mut candidates = self.rules.detect(text)?;
        let (model, mut below_threshold) = if let Some(guard) = &mut self.guard {
            let found = model::detect(text, progress, |part, sectioned, observe| {
                guard.segment(part, sectioned, observe)
            })?;
            if found.spans.len() + found.below.len() + candidates.len() > MAX_CANDIDATES {
                return Err(EngineError::CandidateLimit);
            }
            candidates.extend(found.spans);
            (Some(found.stats), found.below)
        } else {
            (None, Vec::new())
        };
        if !progress(Progress::Fusion) {
            return Err(EngineError::Cancelled);
        }
        candidates.retain(|s| !self.disabled.contains(&s.kind));
        below_threshold.retain(|s| !self.disabled.contains(&s.kind));
        let regions = fuse(text, &candidates)?;
        if !progress(Progress::Complete) {
            return Err(EngineError::Cancelled);
        }
        Ok(Detection {
            mode: self.mode(),
            candidates,
            regions,
            model,
            below_threshold,
        })
    }
}
