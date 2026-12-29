//! Each review binds to one immutable input snapshot, borrowed or moved from a worker.
//! Neither the input, the namespace, the output nor the map implements Debug/Serialize here.
use crate::{
    Detection, Engine, EngineError, MAX_CANDIDATES, Observer, RedactionEngine, Result,
    SensitiveKind,
};
use std::{
    borrow::{Borrow, Cow},
    collections::HashMap,
    hash::{Hash, Hasher},
    io::Write,
    ops::Range,
    path::Path,
};
use unicode_segmentation::UnicodeSegmentation;
use zeroize::{Zeroize, Zeroizing};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Placeholders,
    Mask,
    /// Exposes the first and last grapheme on values with a nonempty interior.
    /// This is a readability choice and never an anonymity guarantee.
    PartialMask,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub range: Range<usize>,
    pub kind: SensitiveKind,
    /// Index in the original fused report, absent for manually added or revised ranges.
    pub detected: Option<usize>,
}

#[derive(PartialEq, Eq)]
pub struct Text(Zeroizing<String>);

impl Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}
impl Hash for Text {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state)
    }
}
impl Text {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

struct Output {
    body: Text,
    style: Style,
    // Offsets in the generated result, in the same order as the decisions.
    placeholders: Vec<Range<usize>>,
}

pub struct ReviewSession<'a> {
    original: Cow<'a, str>,
    report: Detection,
    decisions: Vec<Decision>,
    namespace: Zeroizing<String>,
    names: HashMap<Text, Zeroizing<String>>,
    current: Option<Output>,
}

impl Engine {
    pub fn review<'a>(&mut self, text: &'a str) -> Result<ReviewSession<'a>> {
        self.review_with(text, &mut |_| true)
    }

    pub fn review_with<'a>(
        &mut self,
        text: &'a str,
        progress: &mut Observer<'_>,
    ) -> Result<ReviewSession<'a>> {
        let report = self.detect_with(text, progress)?;
        ReviewSession::new(Cow::Borrowed(text), report)
    }
}

impl Drop for ReviewSession<'_> {
    fn drop(&mut self) {
        if let Cow::Owned(value) = &mut self.original {
            value.zeroize();
        }
    }
}

impl ReviewSession<'static> {
    /// Move a completed task back to the UI without self-referential borrows.
    /// Rebuild the union from checked candidates rather than trusting caller-supplied ranges.
    pub fn from_owned(text: String, mut report: Detection) -> Result<Self> {
        report.regions = crate::fuse(&text, &report.candidates)?;
        Self::new(Cow::Owned(text), report)
    }
}

impl<'a> ReviewSession<'a> {
    fn new(text: Cow<'a, str>, report: Detection) -> Result<Self> {
        let decisions = report
            .regions
            .iter()
            .enumerate()
            .map(|(index, r)| Decision {
                range: r.start..r.end,
                kind: r.kind,
                detected: Some(index),
            })
            .collect();
        // A foreign document cannot silently reuse our sequential placeholders.
        // Reserve a namespace absent from the entire input, including literal tags.
        let namespace = loop {
            let nonce = getrandom::u64().map_err(|_| EngineError::SessionUnavailable)?;
            let s = format!("{nonce:016x}");
            if !text.contains(&s) {
                break Zeroizing::new(s);
            }
        };
        Ok(ReviewSession {
            original: text,
            report,
            decisions,
            namespace,
            names: HashMap::new(),
            current: None,
        })
    }
}

impl ReviewSession<'_> {
    pub fn original(&self) -> &str {
        self.original.as_ref()
    }

    /// Exact byte offsets in the current result, including masks of different byte lengths.
    pub fn output_ranges(&self) -> Result<&[Range<usize>]> {
        Ok(&self
            .current
            .as_ref()
            .ok_or(EngineError::NoOutput)?
            .placeholders)
    }

    pub fn report(&self) -> &Detection {
        &self.report
    }
    pub fn decisions(&self) -> &[Decision] {
        &self.decisions
    }

    fn check_edit(&self, range: &Range<usize>, skip: Option<usize>) -> Result<()> {
        if range.is_empty()
            || self.original.get(range.clone()).is_none()
            || self.decisions.iter().enumerate().any(|(i, d)| {
                Some(i) != skip && range.start < d.range.end && d.range.start < range.end
            })
        {
            return Err(EngineError::InvalidEdit);
        }
        Ok(())
    }

    fn insert(&mut self, range: Range<usize>, kind: SensitiveKind) {
        let index = self
            .decisions
            .partition_point(|v| v.range.start < range.start);
        self.decisions.insert(
            index,
            Decision {
                range,
                kind,
                detected: None,
            },
        );
        self.current = None;
    }

    pub fn add(&mut self, range: Range<usize>, kind: SensitiveKind) -> Result<()> {
        if self.decisions.len() >= MAX_CANDIDATES {
            return Err(EngineError::CandidateLimit);
        }
        self.check_edit(&range, None)?;
        self.insert(range, kind);
        Ok(())
    }

    pub fn exclude(&mut self, index: usize) -> Result<()> {
        if index >= self.decisions.len() {
            return Err(EngineError::InvalidEdit);
        }
        self.decisions.remove(index);
        self.current = None;
        Ok(())
    }

    pub fn revise(&mut self, index: usize, range: Range<usize>, kind: SensitiveKind) -> Result<()> {
        if index >= self.decisions.len() {
            return Err(EngineError::InvalidEdit);
        }
        self.check_edit(&range, Some(index))?;
        self.decisions.remove(index);
        self.insert(range, kind);
        Ok(())
    }

    pub fn render(&mut self, style: Style) -> Result<&str> {
        self.current = None;
        let mut body = Zeroizing::new(String::with_capacity(self.original.len()));
        let mut placeholders = Vec::new();
        let mut cursor = 0;
        for decision in &self.decisions {
            let range = &decision.range;
            body.push_str(&self.original[cursor..range.start]);
            let value = &self.original[range.clone()];
            let start = body.len();
            if style == Style::Placeholders {
                let serial = self.names.len() + 1;
                let entry = self.names.entry(Text(Zeroizing::new(value.to_owned())));
                let name = match entry {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => {
                        if serial > MAX_CANDIDATES {
                            return Err(EngineError::CandidateLimit);
                        }
                        let name = format!(
                            "{{{{{}_{serial:04}_{}}}}}",
                            decision.kind.label(),
                            self.namespace.as_str()
                        );
                        e.insert(Zeroizing::new(name))
                    }
                };
                body.push_str(name);
            } else {
                let count = value.graphemes(true).count();
                for (i, g) in value.graphemes(true).enumerate() {
                    if style == Style::PartialMask && count >= 3 && (i == 0 || i == count - 1) {
                        body.push_str(g);
                    } else {
                        body.push('•');
                    }
                }
            }
            placeholders.push(start..body.len());
            cursor = range.end;
        }
        body.push_str(&self.original[cursor..]);
        self.current = Some(Output {
            body: Text(body),
            style,
            placeholders,
        });
        self.output()
    }

    /// Borrow a result only for the lifetime of this review revision. The GUI
    /// controls explicit clipboard access. The engine never reads the clipboard.
    pub fn output(&self) -> Result<&str> {
        Ok(self
            .current
            .as_ref()
            .ok_or(EngineError::NoOutput)?
            .body
            .as_str())
    }

    /// Accept only an exact, current placeholder result. Original tag-like
    /// literals and untouched text are copied verbatim, never searched recursively.
    pub fn restore(&self, supplied: &str) -> Result<Text> {
        let output = self.current.as_ref().ok_or(EngineError::NoOutput)?;
        if output.style != Style::Placeholders
            || supplied != output.body.as_str()
            || output.placeholders.len() != self.decisions.len()
        {
            return Err(EngineError::RestoreConflict);
        }
        let mut restored = Zeroizing::new(String::with_capacity(self.original.len()));
        let mut cursor = 0;
        for (d, r) in self.decisions.iter().zip(&output.placeholders) {
            let value = &self.original[d.range.clone()];
            let name = self.names.get(value).ok_or(EngineError::RestoreConflict)?;
            if supplied.get(r.clone()) != Some(name.as_str()) {
                return Err(EngineError::RestoreConflict);
            }
            restored.push_str(&supplied[cursor..r.start]);
            restored.push_str(value);
            cursor = r.end;
        }
        restored.push_str(&supplied[cursor..]);
        if restored.as_str() != self.original {
            return Err(EngineError::RestoreConflict);
        }
        Ok(Text(restored))
    }

    /// Write privately on the destination volume, then publish without replacing any file.
    pub fn export_new(&self, destination: &Path) -> Result<()> {
        let body = self.output()?;
        let dir = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut file =
            crate::storage::new_export(dir, false).map_err(|_| EngineError::ExportFailed)?;
        file.write_all(body.as_bytes())
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| EngineError::ExportFailed)?;
        file.persist_noclobber(destination).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                EngineError::ExportExists
            } else {
                EngineError::ExportFailed
            }
        })?;
        Ok(())
    }

    /// Consuming the session drops the map and clears owned output and token strings.
    /// The caller still owns its input and any explicitly copied data.
    pub fn close(self) {
        drop(self)
    }
}
