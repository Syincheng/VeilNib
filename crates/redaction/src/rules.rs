//! Compiled once per configuration. All matches use byte offsets in the original text.
use crate::{
    DetectionSource as Source, EngineError, MAX_BYTES, MAX_CANDIDATES, Result,
    SensitiveKind as Kind, SensitiveSpan as Span,
};
use aho_corasick::AhoCorasick;
use regex::{Regex, RegexBuilder};
use std::{collections::HashSet, net::IpAddr};

/// Technical resource budgets, not claims about the validity of business identifiers.
const MAX_PATTERNS: usize = 32;
const MAX_PATTERN_BYTES: usize = 1024;
const MAX_DICTIONARY_BYTES: usize = 1 << 20;
const MAX_TERMS: usize = 16384;

#[derive(Default, Clone)]
pub struct RuleConfig {
    pub dictionary: Vec<(String, Kind)>,
    pub patterns: Vec<(String, Kind)>,
}

pub struct Rules {
    phone: Regex,
    id: Regex,
    digit_run: Regex,
    email: Regex,
    ip: Regex,
    org: crate::organizations::Organizations,
    dictionary: Option<(AhoCorasick, Vec<Kind>)>,
    patterns: Vec<(Regex, Kind)>,
}

fn digit(c: char) -> Option<u8> {
    match c {
        '0'..='9' => Some(c as u8 - b'0'),
        '０'..='９' => Some((c as u32 - '０' as u32) as u8),
        _ => None,
    }
}

fn isolated_number(text: &str, a: usize, b: usize) -> bool {
    let numeric = |c| digit(c).is_some();
    !text[..a].ends_with(numeric) && !text[b..].starts_with(numeric)
}

fn valid_id(value: &str) -> bool {
    let mut chars = value.chars();
    let mut sum = 0;
    for weight in [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2] {
        let Some(d) = chars.next().and_then(digit) else {
            return false;
        };
        sum += usize::from(d) * weight;
    }
    let Some(check) = chars.next() else {
        return false;
    };
    let last = match check {
        'X' | 'x' | 'Ｘ' | 'ｘ' => Some(10),
        c => digit(c),
    };
    chars.next().is_none() && last == Some([1, 0, 10, 9, 8, 7, 6, 5, 4, 3, 2][sum % 11])
}

fn luhn(value: &str) -> bool {
    let mut sum = 0u32;
    let mut count = 0;
    for mut d in value.chars().rev().filter_map(digit) {
        if count % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        count += 1;
        sum += u32::from(d);
    }
    (13..=19).contains(&count) && sum > 0 && sum.is_multiple_of(10)
}

fn ip_body(mut s: &str) -> Option<&str> {
    if !s.contains(['.', ':']) {
        return None;
    }
    s = s.strip_suffix('.').unwrap_or(s);
    if s.starts_with(':') && !s.starts_with("::") {
        s = &s[1..];
    }
    if let Some((host, port)) = s.rsplit_once(':')
        && host.contains('.')
        && !host.contains(':')
        && port.parse::<u16>().is_ok()
    {
        s = host;
    }
    (s != "::" && s.parse::<IpAddr>().is_ok()).then_some(s)
}

fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && domain
            .split('.')
            .all(|part| !part.starts_with('-') && !part.ends_with('-'))
}

pub(crate) fn compile(expr: &str) -> Result<Regex> {
    Regex::new(expr).map_err(|_| EngineError::InvalidPattern)
}

fn custom(expr: &str) -> Result<Regex> {
    if expr.len() > MAX_PATTERN_BYTES {
        return Err(EngineError::RuleLimit);
    }
    // Checking is_match("") alone misses zero-width assertions such as \b.
    let hir = regex_syntax::parse(expr).map_err(|_| EngineError::InvalidPattern)?;
    if hir.properties().minimum_len().unwrap_or(0) == 0 {
        return Err(EngineError::InvalidPattern);
    }
    RegexBuilder::new(expr)
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .build()
        .map_err(|_| EngineError::InvalidPattern)
}

impl Rules {
    pub fn new(config: RuleConfig) -> Result<Self> {
        if config.patterns.len() > MAX_PATTERNS
            || config.dictionary.len() > MAX_TERMS
            || config
                .dictionary
                .iter()
                .map(|(w, _)| w.len())
                .sum::<usize>()
                > MAX_DICTIONARY_BYTES
        {
            return Err(EngineError::RuleLimit);
        }
        let mut seen = HashSet::new();
        for (term, _) in &config.dictionary {
            if term.trim().is_empty() || !seen.insert(term) {
                return Err(EngineError::InvalidDictionary);
            }
        }
        let dictionary = if config.dictionary.is_empty() {
            None
        } else {
            let engine = AhoCorasick::new(config.dictionary.iter().map(|(term, _)| term))
                .map_err(|_| EngineError::InvalidDictionary)?;
            Some((
                engine,
                config.dictionary.iter().map(|(_, kind)| *kind).collect(),
            ))
        };
        let patterns = config
            .patterns
            .into_iter()
            .map(|(expr, kind)| Ok((custom(&expr)?, kind)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            phone: compile(
                r"(?:[+＋]?[8８][6６][ 　-]?)?[1１][3-9３-９][0-9０-９][ 　-]?[0-9０-９]{4}[ 　-]?[0-9０-９]{4}",
            )?,
            id: compile(r"[0-9０-９]{17}[0-9０-９XxＸｘ]")?,
            digit_run: compile(r"[0-9０-９]+")?,
            email: compile(r"(?i-u)[a-z0-9_%+-][a-z0-9._%+-]*@[a-z0-9-]+(?:\.[a-z0-9-]+)+")?,
            ip: compile(r"(?i-u)[0-9a-f:.]+")?,
            org: crate::organizations::Organizations::new()?,
            dictionary,
            patterns,
        })
    }

    // Retain only complete digit groups. A greedy 19-digit regex can consume the
    // first digits of the next card when two valid numbers are separated by space.
    fn cards(&self, text: &str, mut emit: impl FnMut(usize, usize) -> Result<()>) -> Result<()> {
        let mut groups = std::collections::VecDeque::<(usize, usize)>::new();
        let mut length = 0;
        let mut end = 0;
        for run in self.digit_run.find_iter(text) {
            if !matches!(&text[end..run.start()], " " | "　" | "-") {
                groups.clear();
                length = 0;
            }
            end = run.end();
            let n = run.as_str().chars().count();
            groups.push_back((run.start(), n));
            length += n;
            while length > 19 {
                length -= groups.pop_front().expect("nonempty digit groups").1;
            }
            let mut digits = length;
            for &(start, n) in &groups {
                if digits < 13 {
                    break;
                }
                let value = &text[start..end];
                if !valid_id(value) && luhn(value) {
                    emit(start, end)?;
                    break;
                }
                digits -= n;
            }
        }
        Ok(())
    }

    pub fn detect(&self, text: &str) -> Result<Vec<Span>> {
        if text.len() > MAX_BYTES {
            return Err(EngineError::TextLimit);
        }
        let mut out = Vec::new();
        let mut emit = |start: usize, end: usize, kind: Kind, source: Source| -> Result<()> {
            if out.len() >= MAX_CANDIDATES {
                return Err(EngineError::CandidateLimit);
            }
            out.push(Span {
                start,
                end,
                kind,
                source,
                confidence: None,
            });
            Ok(())
        };
        for (re, kind) in [(&self.phone, Kind::Phone), (&self.id, Kind::IdCard)] {
            for m in re.find_iter(text) {
                if !isolated_number(text, m.start(), m.end()) {
                    continue;
                }
                if kind == Kind::IdCard && !valid_id(m.as_str()) {
                    continue;
                }
                emit(m.start(), m.end(), kind, Source::Rule)?;
            }
        }
        self.cards(text, |a, b| emit(a, b, Kind::Card, Source::Rule))?;
        for m in self.email.find_iter(text) {
            if valid_email(m.as_str())
                && !text[..m.start()].ends_with(['@', '.'])
                && !text[m.end()..].starts_with(['@', '_'])
            {
                emit(m.start(), m.end(), Kind::Email, Source::Rule)?;
            }
        }
        for m in self.ip.find_iter(text) {
            if let Some(body) = ip_body(m.as_str()) {
                let a = m.start() + usize::from(!m.as_str().starts_with(body));
                let b = a + body.len();
                let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
                if !text[..a].ends_with(word) && !text[b..].starts_with(word) {
                    emit(a, b, Kind::Ip, Source::Rule)?;
                }
            }
        }
        self.org
            .scan(text, |a, b| emit(a, b, Kind::Org, Source::Rule))?;
        if let Some((automaton, kinds)) = &self.dictionary {
            for hit in automaton.find_overlapping_iter(text) {
                emit(
                    hit.start(),
                    hit.end(),
                    kinds[hit.pattern().as_usize()],
                    Source::Dictionary,
                )?;
            }
        }
        for (re, kind) in &self.patterns {
            let source = if *kind == Kind::BusinessId {
                Source::Business
            } else {
                Source::Regex
            };
            for m in re.find_iter(text) {
                emit(m.start(), m.end(), *kind, source)?;
            }
        }
        Ok(out)
    }
}
