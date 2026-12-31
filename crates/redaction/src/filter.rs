//! OpenAI Privacy Filter uses a byte-level tokenizer and 33 BIOES labels.
//! Keep the typed path separate from Guard's WordPiece + BIO decoder.
use crate::{
    model::ModelDetection,
    weights::{self, Package},
    windows, *,
};
use anyhow::{Context, ensure};
use ort::{session::Session, value::Tensor};
use std::{collections::HashMap, fs, path::Path};
use tokenizers::Tokenizer;

const CLASSES: usize = 33;
const TYPES: [(&str, SensitiveKind); 8] = [
    ("account_number", SensitiveKind::Account),
    ("private_address", SensitiveKind::Address),
    ("private_date", SensitiveKind::Date),
    ("private_email", SensitiveKind::Email),
    ("private_person", SensitiveKind::Person),
    ("private_phone", SensitiveKind::Phone),
    ("private_url", SensitiveKind::Url),
    ("secret", SensitiveKind::Secret),
];
type Row = [f32; CLASSES];

pub struct PrivacyFilter {
    session: Session,
    tokenizer: Tokenizer,
    rules: Rules,
    disabled: Vec<SensitiveKind>,
}
impl PrivacyFilter {
    pub fn load(
        root: &Path,
        runtime: &Path,
        environment: &mut InferenceRuntime,
        config: RuleConfig,
        disabled: &[SensitiveKind],
    ) -> anyhow::Result<Self> {
        Package::Filter.verify(root)?;
        let data = |name: &str| -> anyhow::Result<serde_json::Value> {
            Ok(serde_json::from_slice(&fs::read(root.join(name))?)?)
        };
        let conf = data("config.json")?;
        let labels = conf["id2label"].as_object().context("FILTER_LABELS")?;
        ensure!(
            labels.len() == CLASSES
                && labels["0"] == "O"
                && conf["sliding_window"] == 128
                && conf["model_type"] == "openai_privacy_filter",
            "FILTER_CONFIG"
        );
        for (i, (name, _)) in TYPES.iter().enumerate() {
            for (j, tag) in ["B", "I", "E", "S"].iter().enumerate() {
                ensure!(
                    labels[&(4 * i + j + 1).to_string()] == format!("{tag}-{name}"),
                    "FILTER_LABELS"
                );
            }
        }
        let calibration = data("viterbi_calibration.json")?;
        let biases = calibration["operating_points"]["default"]["biases"]
            .as_object()
            .context("FILTER_CALIBRATION")?;
        ensure!(
            biases.len() == 6 && biases.values().all(|v| v.as_f64() == Some(0.0)),
            "FILTER_CALIBRATION"
        );
        let tokenizer = Tokenizer::from_file(root.join("tokenizer.json"))
            .map_err(|_| anyhow::anyhow!("FILTER_TOKENIZER"))?;
        ensure!(
            tokenizer.get_truncation().is_none() && tokenizer.get_padding().is_none(),
            "FILTER_TRUNCATION"
        );
        let env = environment.environment(runtime)?;
        let session = weights::cpu(&env, &root.join("model_quantized.onnx"))?;
        let mut names = session
            .inputs()
            .iter()
            .map(|v| v.name())
            .collect::<Vec<_>>();
        names.sort_unstable();
        ensure!(
            names == ["attention_mask", "input_ids"]
                && session.outputs().len() == 1
                && session.outputs()[0].name() == "logits",
            "FILTER_IO"
        );
        Ok(Self {
            session,
            tokenizer,
            rules: Rules::new(config)?,
            disabled: disabled.to_vec(),
        })
    }

    fn forward(&mut self, ids: &[u32]) -> anyhow::Result<Vec<Row>> {
        let n = ids.len();
        let tokens = ids.iter().map(|id| i64::from(*id)).collect::<Vec<_>>();
        let scores = self.session.run(ort::inputs! {
            "input_ids"=>Tensor::from_array(([1,n],tokens))?,
            "attention_mask"=>Tensor::from_array(([1,n],vec![1i64;n]))?
        })?;
        let (shape, logits) = scores["logits"].try_extract_tensor::<f32>()?;
        ensure!(
            shape[..] == [1, n as i64, CLASSES as i64] && logits.iter().all(|v| v.is_finite()),
            "FILTER_LOGITS"
        );
        let (rows, tail) = logits.as_chunks::<CLASSES>();
        ensure!(tail.is_empty() && rows.len() == n, "FILTER_LOGITS");
        Ok(rows.to_vec())
    }
}

// Default transition biases are zero (asserted at load). At each step only
// an outside, end, or single state may start the next entity. An inside or
// end state requires an open span of the same type. Ties retain label order.
fn best_closed(scores: &[f64; CLASSES]) -> usize {
    let mut best = 0;
    for k in 1..CLASSES {
        if (k - 1) % 4 >= 2 && scores[k] > scores[best] {
            best = k
        }
    }
    best
}

fn viterbi(rows: &[Row]) -> Vec<u8> {
    let mut scores = [f64::NEG_INFINITY; CLASSES];
    scores[0] = 0.;
    let mut back = Vec::with_capacity(rows.len());
    for row in rows {
        let closed = best_closed(&scores);
        let mut origin = [closed as u8; CLASSES];
        for b in (1..CLASSES).step_by(4) {
            let prev = if scores[b] >= scores[b + 1] { b } else { b + 1 };
            origin[b + 1] = prev as u8;
            origin[b + 2] = prev as u8;
        }
        scores = std::array::from_fn(|i| scores[origin[i] as usize] + f64::from(row[i]));
        back.push(origin)
    }
    let mut tag = best_closed(&scores);
    let mut output = vec![0; rows.len()];
    for (i, step) in back.iter().enumerate().rev() {
        output[i] = tag as u8;
        tag = step[tag] as usize
    }
    output
}

fn decode(text: &str, offsets: &[(usize, usize)], votes: &[Row]) -> Result<Vec<SensitiveSpan>> {
    if votes.len() != offsets.len() {
        return Err(EngineError::WindowGap);
    }
    let path = viterbi(votes);
    let mut spans = vec![];
    let mut start = 0;
    for (i, &tag) in path.iter().enumerate() {
        if tag == 0 {
            continue;
        }
        let k = (tag - 1) as usize;
        let role = k % 4;
        if role == 0 || role == 3 {
            start = i
        }
        if role < 2 {
            continue;
        }
        let (a, b) = (offsets[start].0, offsets[i].1);
        let original = text.get(a..b).ok_or(EngineError::WindowGap)?;
        let body = original.trim();
        if body.is_empty() {
            continue;
        }
        let left = a + original.len() - original.trim_start().len();
        let mut weakest = 1.0f64;
        for index in start..=i {
            let logits = votes[index];
            let selected = logits[path[index] as usize];
            let p = 1.
                / logits
                    .iter()
                    .map(|v| f64::from(*v - selected).exp())
                    .sum::<f64>();
            weakest = weakest.min(p)
        }
        spans.push(SensitiveSpan {
            start: left,
            end: left + body.len(),
            kind: TYPES[k / 4].1,
            source: DetectionSource::PrivacyFilter,
            confidence: Some(weakest as f32),
        });
    }
    Ok(spans)
}

impl PrivacyFilter {
    fn segment(&mut self, text: &str, observe: &mut Observer<'_>) -> Result<ModelDetection> {
        if !observe(Progress::Tokenizing) {
            return Err(EngineError::Cancelled);
        }
        let encoded = self
            .tokenizer
            .encode(text, false)
            .map_err(|_| EngineError::Inference)?;
        let ids = encoded.get_ids();
        let offsets = encoded.get_offsets();
        if ids.len() > MAX_TOKENS {
            return Err(EngineError::TokenLimit);
        }
        if ids.len() != offsets.len() || !encoded.get_overflowing().is_empty() {
            return Err(EngineError::WindowGap);
        }
        // Byte-level tokens may share the same Unicode scalar. Require monotone
        // original coordinates and no skipped bytes, including whitespace.
        let (mut left, mut right) = (0, 0);
        for (index, &(a, b)) in offsets.iter().enumerate() {
            if a < left || a > right || b < right || a >= b || text.get(a..b).is_none() {
                return Err(EngineError::Unlocated(vec![LocationIssue {
                    source: DetectionSource::PrivacyFilter,
                    index,
                    start: a,
                    end: b,
                }]));
            }
            (left, right) = (a, b)
        }
        if right != text.len() {
            return Err(EngineError::WindowGap);
        }
        let mut stats = ModelStats {
            tokens: ids.len(),
            ..Default::default()
        };
        // Resource cap for CPU inference. The 128-token overlap follows the
        // model attention window. Decoding is global, not one label chain per chunk.
        let plans = windows::plan(text, offsets, 512, 128, &mut stats)?;
        let mut votes = vec![[0.; CLASSES]; ids.len()];
        let mut weight = vec![0; ids.len()];
        let mut memo = HashMap::<&[u32], Vec<Row>>::new();
        for (i, part) in plans.iter().enumerate() {
            if !observe(Progress::Windows {
                completed: i,
                total: plans.len(),
            }) {
                return Err(EngineError::Cancelled);
            }
            let input = &ids[part.clone()];
            let window = match memo.entry(input) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    stats.evaluated += 1;
                    e.insert(self.forward(input).map_err(|_| EngineError::Inference)?)
                }
            };
            for (offset, row) in window.iter().enumerate() {
                let pos = part.start + offset;
                let margin = (offset + 1).min(part.end - pos);
                if margin > weight[pos] {
                    weight[pos] = margin;
                    votes[pos] = *row
                }
            }
        }
        drop(memo);
        if !observe(Progress::Windows {
            completed: plans.len(),
            total: plans.len(),
        }) {
            return Err(EngineError::Cancelled);
        }
        if weight.contains(&0) {
            return Err(EngineError::WindowGap);
        }
        stats.covered_tokens = ids.len();
        Ok(ModelDetection {
            spans: decode(text, offsets, &votes)?,
            stats,
            below: vec![],
        })
    }
}

impl RedactionEngine for PrivacyFilter {
    fn detect_with(&mut self, text: &str, observe: &mut Observer<'_>) -> Result<Detection> {
        if !observe(Progress::Rules) {
            return Err(EngineError::Cancelled);
        }
        let mut candidates = self.rules.detect(text)?;
        let found = model::detect(text, observe, |part, _, observe| {
            self.segment(part, observe)
        })?;
        if !observe(Progress::Fusion) {
            return Err(EngineError::Cancelled);
        }
        candidates.extend(found.spans);
        candidates.retain(|s| !self.disabled.contains(&s.kind));
        let regions = fuse(text, &candidates)?;
        if !observe(Progress::Complete) {
            return Err(EngineError::Cancelled);
        }
        Ok(Detection {
            mode: DetectionMode::PrivacyFilter,
            candidates,
            regions,
            model: Some(found.stats),
            below_threshold: vec![],
        })
    }
}
