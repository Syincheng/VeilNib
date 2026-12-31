//! Byte ranges always refer to the original UTF-8 input. Reports never carry its contents.
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub mod storage;

pub const MAX_BYTES: usize = 1_000_000_000;
pub const MAX_TOKENS: usize = 1 << 17;
pub const MAX_CANDIDATES: usize = 1 << 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum SensitiveKind {
    Person,
    Address,
    Org,
    Email,
    Phone,
    IdCard,
    Ip,
    Card,
    Account,
    Secret,
    Url,
    Date,
    BusinessId,
    Custom,
}

impl SensitiveKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Person => "PERSON",
            Self::Address => "ADDRESS",
            Self::Org => "ORG",
            Self::Email => "EMAIL",
            Self::Phone => "PHONE",
            Self::IdCard => "ID_CARD",
            Self::Ip => "IP",
            Self::Card => "CARD",
            Self::Account => "ACCOUNT",
            Self::Secret => "SECRET",
            Self::Url => "URL",
            Self::Date => "DATE",
            Self::BusinessId => "BUSINESS_ID",
            Self::Custom => "CUSTOM",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionSource {
    Manual,
    Dictionary,
    Business,
    Regex,
    Rule,
    Model,
    Magpie,
    PrivacyFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SensitiveSpan {
    pub start: usize,
    pub end: usize,
    pub kind: SensitiveKind,
    pub source: DetectionSource,
    pub confidence: Option<f32>,
}

impl SensitiveSpan {
    pub fn located(&self, text: &str) -> bool {
        self.start < self.end && text.get(self.start..self.end).is_some()
    }

    pub fn valid_score(&self) -> bool {
        match self.confidence {
            None => true,
            Some(p) => {
                matches!(
                    self.source,
                    DetectionSource::Model | DetectionSource::PrivacyFilter
                ) && (0.0..=1.0).contains(&p)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LocationIssue {
    pub source: DetectionSource,
    pub index: usize,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EngineError {
    #[error("MODEL_UNAVAILABLE")]
    ModelUnavailable,
    #[error("RUNTIME_UNAVAILABLE")]
    RuntimeUnavailable,
    #[error("COREML_UNAVAILABLE")]
    CoreMlUnavailable,
    #[error("ADAPTER_UNAVAILABLE")]
    AdapterOffline,
    #[error("ADAPTER_AUTH")]
    AdapterAuth,
    #[error("ADAPTER_RESPONSE")]
    AdapterResponse,
    #[error("ADAPTER_OFF")]
    AdapterOff,
    #[error("INFERENCE_FAILED")]
    Inference,
    #[error("TEXT_LIMIT")]
    TextLimit,
    #[error("TOKEN_LIMIT")]
    TokenLimit,
    #[error("CANDIDATE_LIMIT")]
    CandidateLimit,
    #[error("RULE_LIMIT")]
    RuleLimit,
    #[error("INVALID_DICTIONARY_ENTRY")]
    InvalidDictionary,
    #[error("INVALID_PATTERN")]
    InvalidPattern,
    #[error("UNLOCATABLE_SPANS")]
    Unlocated(Vec<LocationIssue>),
    #[error("INVALID_CONFIDENCE")]
    InvalidConfidence,
    #[error("WINDOW_GAP")]
    WindowGap,
    #[error("CANCELLED")]
    Cancelled,
    #[error("INVALID_EDIT")]
    InvalidEdit,
    #[error("NO_CURRENT_OUTPUT")]
    NoOutput,
    #[error("RESTORE_CONFLICT")]
    RestoreConflict,
    #[error("SESSION_UNAVAILABLE")]
    SessionUnavailable,
    #[error("EXPORT_EXISTS")]
    ExportExists,
    #[error("EXPORT_FAILED")]
    ExportFailed,
}

pub type Result<T> = std::result::Result<T, EngineError>;

#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionMode {
    Local,
    RulesOnly,
    Magpie,
    PrivacyFilter,
}

/// A region retains all contributors, including duplicates. The kind is a display
/// choice. It must never be used to narrow the union of overlapping ranges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Region {
    pub start: usize,
    pub end: usize,
    pub kind: SensitiveKind,
    pub contributors: Vec<usize>,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ModelStats {
    pub tokens: usize,
    pub covered_tokens: usize,
    pub native_core_ml: bool,
    pub windows: usize,
    pub evaluated: usize,
    pub paragraph_cuts: usize,
    pub sentence_cuts: usize,
    pub hard_cuts: usize,
    pub below_threshold: usize,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Detection {
    pub mode: DetectionMode,
    pub candidates: Vec<SensitiveSpan>,
    pub regions: Vec<Region>,
    pub model: Option<ModelStats>,
    /// Model proposals below the manifest threshold. Never masked automatically.
    pub below_threshold: Vec<SensitiveSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Rules,
    Tokenizing,
    Windows { completed: usize, total: usize },
    Fusion,
    Complete,
}

/// Return false to cancel the entire document. A caller owns the inference
/// session exclusively and can move it onto a background worker.
pub type Observer<'a> = dyn FnMut(Progress) -> bool + 'a;

pub trait RedactionEngine: Send {
    fn uses_native_core_ml(&self) -> bool {
        false
    }
    fn detect_with(&mut self, text: &str, progress: &mut Observer<'_>) -> Result<Detection>;

    fn detect(&mut self, text: &str) -> Result<Detection> {
        self.detect_with(text, &mut |_| true)
    }
}
