//! Plan in token space once. Never slice and re-tokenize the source string.
use crate::{EngineError, ModelStats, Result};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq)]
enum Cut {
    Paragraph,
    Sentence,
    Hard,
}

fn boundary(text: &str, offsets: &[(usize, usize)], i: usize) -> Cut {
    let end = offsets[i - 1].1;
    let start = offsets[i].0;
    if end > start {
        return Cut::Hard;
    }
    let gap = &text[end..start];
    let left = &text[offsets[i - 1].0..end];
    if gap.contains(['\n', '\r']) || left.ends_with(['\n', '\r']) {
        Cut::Paragraph
    } else if left.ends_with(['。', '！', '？', '!', '?', '；', ';'])
        || (left.ends_with('.') && gap.starts_with(char::is_whitespace))
    {
        Cut::Sentence
    } else {
        Cut::Hard
    }
}

fn choose(text: &str, offsets: &[(usize, usize)], search: Range<usize>) -> (usize, Cut) {
    let mut pick = (search.end - 1, Cut::Hard);
    for i in search.rev() {
        match boundary(text, offsets, i) {
            Cut::Paragraph => return (i, Cut::Paragraph),
            Cut::Sentence if pick.1 == Cut::Hard => pick = (i, Cut::Sentence),
            _ => {}
        }
    }
    pick
}

pub(crate) fn plan(
    text: &str,
    offsets: &[(usize, usize)],
    width: usize,
    overlap: usize,
    stats: &mut ModelStats,
) -> Result<Vec<Range<usize>>> {
    if width <= overlap || overlap == 0 {
        return Err(EngineError::WindowGap);
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start < offsets.len() {
        let limit = (start + width).min(offsets.len());
        if limit == offsets.len() {
            windows.push(start..limit);
            break;
        }
        // Spend at most a fraction of the usable stride on a natural break.
        // Even an entire document without punctuation has a bounded stride.
        let slack = (width - overlap) / 6;
        let (end, cut) = choose(text, offsets, limit - slack..limit + 1);
        match cut {
            Cut::Paragraph => stats.paragraph_cuts += 1,
            Cut::Sentence => stats.sentence_cuts += 1,
            Cut::Hard => stats.hard_cuts += 1,
        }
        windows.push(start..end);
        let next = end - overlap;
        start = choose(text, offsets, next - slack / 2..next + 1).0;
    }
    stats.windows = windows.len();
    Ok(windows)
}
