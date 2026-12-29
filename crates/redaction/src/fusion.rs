use crate::{DetectionSource, SensitiveKind};
use crate::{EngineError, LocationIssue, MAX_BYTES, MAX_CANDIDATES, Region, Result, SensitiveSpan};
use std::{cmp::Reverse, net::Ipv6Addr};

// A BIO token can include the closing bracket of an IPv6 host. Only discard
// paired delimiters after independently parsing the complete address. Keep
// the unmodified model observation in the report for review.
fn located_body(text: &str, mut s: SensitiveSpan) -> SensitiveSpan {
    if s.source == DetectionSource::Model && s.kind == SensitiveKind::Ip {
        let bytes = text.as_bytes();
        let a = s.start + usize::from(bytes[s.start] == b'[');
        let b = s.end - usize::from(bytes[s.end - 1] == b']');
        if a > 0
            && bytes[a - 1] == b'['
            && bytes.get(b) == Some(&b']')
            && text
                .get(a..b)
                .is_some_and(|v| v.parse::<Ipv6Addr>().is_ok())
        {
            s.start = a;
            s.end = b;
        }
    }
    s
}

/// Strict overlap forms a connected component. Adjacent hits remain distinct.
/// The longest contributor labels the region. Ties prefer manual, dictionary,
/// business, custom regex, structured rule, then model and stable kind order.
pub fn fuse(text: &str, candidates: &[SensitiveSpan]) -> Result<Vec<Region>> {
    if text.len() > MAX_BYTES {
        return Err(EngineError::TextLimit);
    }
    if candidates.len() > MAX_CANDIDATES {
        return Err(EngineError::CandidateLimit);
    }
    let issues: Vec<_> = candidates
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.located(text))
        .map(|(index, s)| LocationIssue {
            source: s.source,
            index,
            start: s.start,
            end: s.end,
        })
        .collect();
    if !issues.is_empty() {
        return Err(EngineError::Unlocated(issues));
    }
    if candidates.iter().any(|s| !s.valid_score()) {
        return Err(EngineError::InvalidConfidence);
    }
    let candidates: Vec<_> = candidates.iter().map(|s| located_body(text, *s)).collect();
    let priority = |i: usize| {
        let s = candidates[i];
        (Reverse(s.end - s.start), s.source, s.kind)
    };
    let mut order: Vec<_> = (0..candidates.len()).collect();
    order.sort_unstable_by_key(|&i| (candidates[i].start, priority(i), i));
    let mut regions: Vec<Region> = Vec::new();
    let mut primary = 0;
    for index in order {
        let s = candidates[index];
        if let Some(last) = regions.last_mut()
            && s.start < last.end
        {
            last.contributors.push(index);
            last.end = last.end.max(s.end);
            if priority(index) < priority(primary) {
                primary = index;
                last.kind = s.kind;
            }
        } else {
            primary = index;
            regions.push(Region {
                start: s.start,
                end: s.end,
                kind: s.kind,
                contributors: vec![index],
            });
        }
    }
    Ok(regions)
}
