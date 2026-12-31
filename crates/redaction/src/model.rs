use crate::{
    EngineError, MAX_BYTES, MAX_CANDIDATES, MAX_TOKENS, ModelStats, Observer, Progress, Result,
    SensitiveSpan,
};
use std::ops::Range;

const SINGLE_PASS_BYTES: usize = 1 << 20;
const SECTION_BYTES: usize = MAX_TOKENS / 2;
const CONTEXT_BYTES: usize = 1024;

#[derive(Default)]
pub(super) struct ModelDetection {
    pub spans: Vec<SensitiveSpan>,
    pub below: Vec<SensitiveSpan>,
    pub stats: ModelStats,
}

fn append(
    out: &mut Vec<SensitiveSpan>,
    spans: Vec<SensitiveSpan>,
    offset: usize,
    core: &Range<usize>,
) {
    out.extend(spans.into_iter().filter_map(|mut span| {
        span.start += offset;
        span.end += offset;
        // Keep whole observations that cross a section boundary. Discard
        // observations seen only in the neighboring section's context.
        (span.start < core.end && span.end > core.start).then_some(span)
    }));
}

fn deduplicate(spans: &mut Vec<SensitiveSpan>) {
    let key = |s: &SensitiveSpan| (s.start, s.end, s.kind);
    spans.sort_unstable_by(|a, b| {
        key(a).cmp(&key(b)).then_with(|| {
            b.confidence
                .unwrap_or_default()
                .total_cmp(&a.confidence.unwrap_or_default())
        })
    });
    spans.dedup_by_key(|span| key(span));
}

pub(super) fn detect(
    text: &str,
    observe: &mut Observer<'_>,
    mut run: impl FnMut(&str, bool, &mut Observer<'_>) -> Result<ModelDetection>,
) -> Result<ModelDetection> {
    if text.len() > MAX_BYTES {
        return Err(EngineError::TextLimit);
    }
    if text.len() <= SINGLE_PASS_BYTES {
        match run(text, false, observe) {
            Err(EngineError::TokenLimit) => {}
            result => return result,
        }
    }

    let mut found = ModelDetection::default();
    let mut start = 0;
    while start < text.len() {
        let mut end = text.floor_char_boundary((start + SECTION_BYTES).min(text.len()));
        if end < text.len() {
            let search = text.ceil_char_boundary(end - CONTEXT_BYTES);
            if let Some(line) = text[search..end].rfind('\n') {
                end = search + line + 1;
            }
        }
        let left = text.floor_char_boundary(start.saturating_sub(CONTEXT_BYTES));
        let part = loop {
            let right = text.ceil_char_boundary((end + CONTEXT_BYTES).min(text.len()));
            let mut report = |progress| match progress {
                Progress::Windows { completed, total } => {
                    let done = if total == 0 {
                        end - start
                    } else {
                        (end - start) * completed / total
                    };
                    observe(Progress::Windows {
                        completed: start + done,
                        total: text.len(),
                    })
                }
                progress => observe(progress),
            };
            match run(&text[left..right], true, &mut report) {
                Ok(part) => break part,
                Err(EngineError::TokenLimit) if end - start > CONTEXT_BYTES => {
                    end = text.floor_char_boundary(start + (end - start) / 2);
                }
                Err(EngineError::Unlocated(mut issues)) => {
                    for issue in &mut issues {
                        issue.index += found.stats.tokens;
                        issue.start += left;
                        issue.end += left;
                    }
                    return Err(EngineError::Unlocated(issues));
                }
                Err(error) => return Err(error),
            }
        };
        let core = start..end;
        append(&mut found.spans, part.spans, left, &core);
        append(&mut found.below, part.below, left, &core);
        if found.spans.len() + found.below.len() > MAX_CANDIDATES {
            deduplicate(&mut found.spans);
            deduplicate(&mut found.below);
            if found.spans.len() + found.below.len() > MAX_CANDIDATES {
                return Err(EngineError::CandidateLimit);
            }
        }
        found.stats.tokens += part.stats.tokens;
        found.stats.covered_tokens += part.stats.covered_tokens;
        found.stats.native_core_ml |= part.stats.native_core_ml;
        found.stats.windows += part.stats.windows;
        found.stats.evaluated += part.stats.evaluated;
        found.stats.paragraph_cuts += part.stats.paragraph_cuts;
        found.stats.sentence_cuts += part.stats.sentence_cuts;
        found.stats.hard_cuts += part.stats.hard_cuts;
        start = end;
    }
    deduplicate(&mut found.spans);
    deduplicate(&mut found.below);
    found.stats.below_threshold = found.below.len();
    Ok(found)
}
