use crate::windows;
use crate::{
    DetectionSource, EngineError, LocationIssue, MAX_BYTES, MAX_TOKENS, ModelStats, Observer,
    Progress, SensitiveKind, SensitiveSpan as Span,
};

use anyhow::{Context, Result, bail, ensure};
use ort::{ep, session::Session, value::Tensor};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tokenizers::Tokenizer;

#[derive(Deserialize)]
struct Runtime {
    library_sha256: String,
}

#[derive(Deserialize)]
struct Manifest {
    files: Vec<(String, u64, String)>,
    runtime: Runtime,
    labels: Vec<String>,
    window: usize,
    overlap: usize,
    min_score: f32,
}

pub(super) struct Detection {
    pub spans: Vec<Span>,
    pub stats: ModelStats,
    pub below: Vec<Span>,
}

/// ORT rc.15 permits one environment over a process lifetime, even after its
/// last session drops. The application moves this handle with its worker.
#[derive(Default)]
pub struct InferenceRuntime(Option<ort::environment::Environment>);

impl InferenceRuntime {
    pub fn environment(&mut self, lib: &Path) -> Result<ort::environment::Environment> {
        let manifest: Manifest =
            serde_json::from_str(include_str!("../../../models/astrlink-guard.json"))?;
        ensure!(lib.is_absolute(), "RUNTIME_UNAVAILABLE");
        verify(lib, None, &manifest.runtime.library_sha256).context("RUNTIME_UNAVAILABLE")?;
        if let Some(environment) = &self.0 {
            return Ok(environment.clone());
        }
        let environment = ort::init_from(lib)
            .map_err(|_| anyhow::anyhow!("RUNTIME_UNAVAILABLE"))?
            .with_telemetry(false)
            .build()
            .context("RUNTIME_UNAVAILABLE")?;
        self.0 = Some(environment.clone());
        Ok(environment)
    }
}

enum Backend {
    Onnx(Box<Session>),
    Apple(crate::apple::Native),
    Unloaded,
}
struct Automatic {
    weights: PathBuf,
    encoder: PathBuf,
    cpu: ort::environment::Environment,
    threads: usize,
}

pub struct Guard {
    tok: Tokenizer,
    session: Backend,
    conf: Manifest,
    automatic: Option<Automatic>,
}

pub(crate) fn verify(path: &Path, size: Option<u64>, expected: &str) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .context("FILE_MISSING")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && size.is_none_or(|n| meta.len() == n),
        "FILE_SIZE"
    );
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    ensure!(format!("{:x}", hash.finalize()) == expected, "FILE_DIGEST");
    Ok(())
}

impl Guard {
    fn validated(root: &Path) -> Result<(Manifest, Tokenizer)> {
        ensure!(root.is_absolute(), "ABSOLUTE_PATH_REQUIRED");
        let conf: Manifest =
            serde_json::from_str(include_str!("../../../models/astrlink-guard.json"))?;
        for (name, size, sha) in &conf.files {
            verify(&root.join(name), Some(*size), sha).context("MODEL_UNAVAILABLE")?;
        }
        let tok = Tokenizer::from_file(root.join("tokenizer.json"))
            .map_err(|_| anyhow::anyhow!("TOKENIZER_LOAD"))?;
        ensure!(
            tok.get_truncation().is_none()
                && tok.get_padding().is_none()
                && tok.get_vocab_size(true) == 40003
                && tok.token_to_id("<s>") == Some(0)
                && tok.token_to_id("</s>") == Some(2)
                && tok.token_to_id("<pad>") == Some(1),
            "TOKENIZER_MISMATCH"
        );
        ensure!(
            conf.window == 512 && conf.overlap < conf.window - 2 && conf.labels.len() == 21,
            "CONFIG_MISMATCH"
        );
        Ok((conf, tok))
    }
    pub(super) fn load_at(
        root: &Path,
        library: &Path,
        runtime: &mut InferenceRuntime,
        threads: usize,
    ) -> Result<Self> {
        ensure!((1..=16).contains(&threads), "THREAD_LIMIT");
        let (conf, tok) = Self::validated(root)?;
        let env = runtime.environment(library)?;
        let session = Self::ort_session(&env, root, threads)?;
        Ok(Self {
            tok,
            session,
            conf,
            automatic: None,
        })
    }

    pub(super) fn adaptive(
        root: &Path,
        lib: &Path,
        runtime: &mut InferenceRuntime,
        program: &Path,
        threads: usize,
    ) -> Result<Self> {
        let mut guard = Self::load_at(root, lib, runtime, threads)?;
        guard.automatic = Some(Automatic {
            weights: root.to_owned(),
            encoder: program.to_owned(),
            cpu: runtime.0.clone().context("RUNTIME_UNAVAILABLE")?,
            threads,
        });
        Ok(guard)
    }
    pub(super) fn native_active(&self) -> bool {
        matches!(self.session, Backend::Apple(_))
    }

    // Only one execution session owns weights. Re-select after tokenization,
    // not by bytes, and keep the same backend throughout a document.
    fn select(&mut self, tokens: usize) -> Result<()> {
        let native = tokens > self.content_width();
        let Some(settings) = &self.automatic else {
            return Ok(());
        };
        if (native && self.native_active()) || (!native && matches!(self.session, Backend::Onnx(_)))
        {
            return Ok(());
        }
        self.session = Backend::Unloaded;
        crate::weights::Package::Guard
            .verify(&settings.weights)
            .map_err(|_| EngineError::ModelUnavailable)?;
        self.session = if native {
            Backend::Apple(
                crate::apple::Native::new(&settings.weights, &settings.encoder)
                    .map_err(|_| EngineError::CoreMlUnavailable)?,
            )
        } else {
            Self::ort_session(&settings.cpu, &settings.weights, settings.threads)
                .map_err(|_| EngineError::RuntimeUnavailable)?
        };
        Ok(())
    }

    fn ort_session(
        env: &ort::environment::Environment,
        root: &Path,
        threads: usize,
    ) -> Result<Backend> {
        let mut builder = Session::builder(env)?
            .with_intra_threads(threads)
            .map_err(ort::Error::<()>::from)?
            .with_auto_device(ort::session::builder::AutoDevicePolicy::PreferCPU)
            .map_err(ort::Error::<()>::from)?
            .with_execution_providers([ep::CPU::default()
                .with_arena_allocator(true)
                .build()
                .error_on_failure()])
            .map_err(ort::Error::<()>::from)
            .context("CPU_REGISTRATION")?;
        let session = builder
            .commit_from_file(root.join("model_int8.onnx"))
            .context("ORT_SESSION")?;
        let mut inputs = session
            .inputs()
            .iter()
            .map(|v| v.name())
            .collect::<Vec<_>>();
        inputs.sort_unstable();
        ensure!(
            inputs == ["attention_mask", "input_ids", "token_type_ids"]
                && session.outputs().len() == 1
                && session.outputs()[0].name() == "logits",
            "MODEL_IO"
        );
        Ok(Backend::Onnx(Box::new(session)))
    }

    fn content_width(&self) -> usize {
        self.conf.window - 2
    }

    pub(super) fn document(
        &mut self,
        text: &str,
        observe: &mut Observer<'_>,
    ) -> crate::Result<Detection> {
        self.run(text, observe).map_err(|e| {
            e.downcast::<EngineError>()
                .unwrap_or(EngineError::Inference)
        })
    }

    fn score(&mut self, ids: &[u32]) -> Result<Vec<(usize, f32)>> {
        let k = self.conf.labels.len();
        let session = match &mut self.session {
            Backend::Apple(worker) => {
                let scores = worker
                    .predict(ids)
                    .map_err(|_| EngineError::CoreMlUnavailable)?;
                return Ok(Self::classify(&scores, ids.len(), k));
            }
            Backend::Onnx(ort) => ort,
            Backend::Unloaded => bail!(EngineError::ModelUnavailable),
        };
        let len = ids.len() + 2;
        let input: Vec<i64> = std::iter::once(0)
            .chain(ids.iter().copied().map(i64::from))
            .chain(std::iter::once(2))
            .collect();
        let mask = vec![1i64; len];
        let result = session
            .run(ort::inputs! {
                "input_ids"=>Tensor::from_array(([1,len],input))?,
                "attention_mask"=>Tensor::from_array(([1,len],mask))?,
                "token_type_ids"=>Tensor::from_array(([1,len],vec![0i64;len]))?
            })
            .context("ORT_RUN")?;
        let (shape, data) = result
            .get("logits")
            .context("NO_LOGITS")?
            .try_extract_tensor::<f32>()?;
        ensure!(
            shape[..] == [1, len as i64, k as i64] && data.iter().all(|v| v.is_finite()),
            "BAD_LOGITS"
        );
        Ok(Self::classify(data, ids.len(), k))
    }
    fn classify(data: &[f32], count: usize, k: usize) -> Vec<(usize, f32)> {
        let mut scores = Vec::with_capacity(count);
        for row in data.chunks_exact(k).skip(1).take(count) {
            let mut tag = 0;
            for i in 1..k {
                if row[i] > row[tag] {
                    tag = i
                }
            }
            let p = 1.0
                / row
                    .iter()
                    .map(|v| f64::from(*v - row[tag]).exp())
                    .sum::<f64>();
            scores.push((tag, p as f32));
        }
        scores
    }

    fn run(&mut self, text: &str, observe: &mut Observer<'_>) -> Result<Detection> {
        ensure!(text.len() <= MAX_BYTES, EngineError::TextLimit);
        ensure!(observe(Progress::Tokenizing), EngineError::Cancelled);
        let enc = self
            .tok
            .encode(text, false)
            .map_err(|_| EngineError::Inference)?;
        ensure!(enc.get_overflowing().is_empty(), EngineError::WindowGap);
        let ids = enc.get_ids();
        let offsets = enc.get_offsets();
        ensure!(ids.len() <= MAX_TOKENS, EngineError::TokenLimit);
        ensure!(ids.len() == offsets.len(), EngineError::WindowGap);
        let issue = |index, start, end| LocationIssue {
            source: DetectionSource::Model,
            index,
            start,
            end,
        };
        let invalid: Vec<_> = offsets
            .iter()
            .enumerate()
            .filter(|&(_, &(a, b))| text.get(a..b).is_none())
            .map(|(i, &(a, b))| issue(i, a, b))
            .collect();
        ensure!(invalid.is_empty(), EngineError::Unlocated(invalid));
        self.select(ids.len())?;
        let mut stats = ModelStats {
            tokens: ids.len(),
            native_core_ml: self.native_active(),
            ..ModelStats::default()
        };
        // Short documents retain their entire context. On long CPU input the
        // shorter attention matrix reduces cost while preserving 1/4 overlap.
        let split = !self.native_active() && ids.len() > self.content_width();
        let (width, overlap) = if split {
            (self.conf.window / 2 - 2, self.conf.overlap / 2)
        } else {
            (self.content_width(), self.conf.overlap)
        };
        let windows = windows::plan(text, offsets, width, overlap, &mut stats)?;
        let mut best = vec![None; ids.len()];
        // Exact token-slice equality, including length. Never cache input text,
        // byte offsets or results across documents, even for the same caller.
        let mut cache = std::collections::HashMap::<&[u32], Vec<(usize, f32)>>::new();
        for (i, w) in windows.into_iter().enumerate() {
            ensure!(
                observe(Progress::Windows {
                    completed: i,
                    total: stats.windows
                }),
                EngineError::Cancelled
            );
            let input = &ids[w.clone()];
            let computed;
            let votes = if stats.windows > 1 {
                use std::collections::hash_map::Entry;
                match cache.entry(input) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        stats.evaluated += 1;
                        entry.insert(self.score(input)?)
                    }
                }
                .as_slice()
            } else {
                stats.evaluated += 1;
                computed = self.score(input)?;
                computed.as_slice()
            };
            ensure!(votes.len() == w.len(), EngineError::WindowGap);
            for (j, &(tag, p)) in votes.iter().enumerate() {
                let distance = j.min(votes.len() - 1 - j);
                let slot = &mut best[w.start + j];
                if !matches!(slot,Some((d,_,_)) if *d>=distance) {
                    *slot = Some((distance, tag, p));
                }
            }
        }
        ensure!(
            observe(Progress::Windows {
                completed: stats.windows,
                total: stats.windows
            }),
            EngineError::Cancelled
        );
        let mut spans: Vec<Span> = Vec::new();
        let mut active = false;
        for (index, (&(a, b), choice)) in offsets.iter().zip(best).enumerate() {
            let (_, tag, p) = choice.ok_or(EngineError::WindowGap)?;
            stats.covered_tokens += 1;
            if a == b {
                ensure!(tag == 0, EngineError::Unlocated(vec![issue(index, a, b)]));
                continue;
            }
            if tag == 0 {
                active = false;
                continue;
            }
            let (prefix, label) = self.conf.labels[tag]
                .split_once('-')
                .context("TAG_INVALID")?;
            let kind = match label {
                "private_person" => SensitiveKind::Person,
                "private_address" => SensitiveKind::Address,
                "email" => SensitiveKind::Email,
                "phone" => SensitiveKind::Phone,
                "ip_address" => SensitiveKind::Ip,
                "payment_card" => SensitiveKind::Card,
                "account" => SensitiveKind::Account,
                "common_secret" => SensitiveKind::Secret,
                "url" => SensitiveKind::Url,
                "private_date" => SensitiveKind::Date,
                _ => bail!("UNKNOWN_KIND"),
            };
            if prefix == "I"
                && active
                && let Some(span) = spans.last_mut()
                && span.kind == kind
            {
                span.end = span.end.max(b);
                span.confidence = span.confidence.map(|s| s.min(p));
            } else {
                spans.push(Span {
                    start: a,
                    end: b,
                    kind,
                    source: DetectionSource::Model,
                    confidence: Some(p),
                });
            }
            active = true;
        }
        let (spans, below): (Vec<_>, Vec<_>) = spans
            .into_iter()
            .partition(|s| s.confidence.is_some_and(|p| p >= self.conf.min_score));
        stats.below_threshold = below.len();
        Ok(Detection {
            spans,
            below,
            stats,
        })
    }
}
