//! Optional native Core ML encoder for the pinned AstrLink Guard revision.
//! The weightless ML program and its layout originate in Magpie's MIT-licensed
//! Guard implementation. See models/NOTICE.md. No Go code or service is used.
//! One worker owns all Objective-C state for its entire lifetime.
use anyhow::{Context, Result, ensure};
use block2::StackBlock;
use objc2::{
    AnyThread,
    rc::{Retained, autoreleasepool},
    runtime::{AnyObject, ProtocolObject},
};
use objc2_core_ml::{
    MLDictionaryFeatureProvider, MLFeatureProvider, MLFeatureValue, MLModel, MLMultiArray,
    MLMultiArrayDataType,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL, ns_string};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    fs, io,
    path::Path,
    ptr::NonNull,
    sync::mpsc::{Receiver, Sender, channel},
};
use zeroize::Zeroizing;

const WIDTH: usize = 384;
const WINDOW: usize = 512;
const CLASSES: usize = 21;
const VOCAB: usize = 40003;
const PROGRAM_DIGEST: Option<&str> = option_env!("PS_COREML_SHA256");

pub fn supported_build() -> bool {
    PROGRAM_DIGEST.is_some()
}

fn verify_program(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "COREML_LOCATION");
    let expected = PROGRAM_DIGEST.context("COREML_NOT_BUILT")?;
    let mut hash = Sha256::new();
    for name in ["", "weights", "analytics"] {
        ensure!(
            path.join(name).symlink_metadata()?.is_dir(),
            "COREML_LAYOUT"
        );
    }
    for name in [
        "analytics/coremldata.bin",
        "coremldata.bin",
        "metadata.json",
        "model.mil",
        "weights/weight.bin",
    ] {
        let item = path.join(name);
        ensure!(item.symlink_metadata()?.is_file(), "COREML_FILE");
        let mut digest = Sha256::new();
        io::copy(&mut fs::File::open(item)?, &mut digest)?;
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(digest.finalize());
    }
    ensure!(
        format!("{:x}", hash.finalize()) == expected,
        "COREML_INTEGRITY"
    );
    Ok(())
}

type Row = [f32; WIDTH];

/// Byte offsets are only consumed after verify() has authenticated the exact
/// graph and tensor data. They correspond to models/coreml/tensor-layout.json.
struct Embeddings {
    word: Vec<u8>,
    word_scale: Row,
    word_zero: [u8; WIDTH],
    positions: Vec<Row>,
    segment: Row,
    rows: [usize; WINDOW],
    gamma: Row,
    beta: Row,
}
impl Embeddings {
    fn read(root: &Path) -> Result<Self> {
        let graph = fs::read(root.join("model_int8.onnx"))?;
        let data = fs::read(root.join("model_int8.onnx_data"))?;
        ensure!(
            graph.len() == 330781 && data.len() == 37124608,
            "COREML_SOURCE"
        );
        let floats = |start: usize| -> Row {
            std::array::from_fn(|i| {
                let pos = start + 4 * i;
                f32::from_le_bytes(data[pos..pos + 4].try_into().expect("checked tensor"))
            })
        };
        let segment_scale = floats(518656);
        let segment = std::array::from_fn(|i| {
            (f32::from(graph[110984 + i]) - f32::from(graph[110525 + i])) * segment_scale[i]
        });
        let position_scale = floats(320512);
        let positions = (0..WINDOW)
            .map(|row| {
                std::array::from_fn(|i| {
                    (f32::from(data[322048 + row * WIDTH + i]) - f32::from(graph[109788 + i]))
                        * position_scale[i]
                })
            })
            .collect();
        let rows: [usize; WINDOW] = std::array::from_fn(|i| {
            let pos = 187392 + 8 * i;
            u64::from_le_bytes(data[pos..pos + 8].try_into().expect("checked position")) as usize
        });
        ensure!(rows.iter().all(|&r| r < WINDOW), "COREML_POSITION_IDS");
        Ok(Self {
            word: data[521728..521728 + VOCAB * WIDTH].to_owned(),
            word_scale: floats(520192),
            word_zero: graph[111949..111949 + WIDTH].try_into()?,
            positions,
            segment,
            rows,
            gamma: floats(0),
            beta: floats(1536),
        })
    }
    fn input(&self, ids: &[u32]) -> Result<Zeroizing<Vec<f32>>> {
        ensure!(
            ids.len() <= WINDOW && ids.iter().all(|&id| (id as usize) < VOCAB),
            "COREML_INPUT"
        );
        let mut hidden = Zeroizing::new(vec![0f32; WINDOW * WIDTH]);
        for (t, &id) in ids.iter().enumerate() {
            let row = &mut hidden[t * WIDTH..(t + 1) * WIDTH];
            let base = id as usize * WIDTH;
            let position = &self.positions[self.rows[t]];
            for (j, x) in row.iter_mut().enumerate() {
                let token = f32::from(self.word[base + j]) - f32::from(self.word_zero[j]);
                *x = token * self.word_scale[j] + self.segment[j] + position[j];
            }
            let mean = row.iter().sum::<f32>() / WIDTH as f32;
            let var = row.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / WIDTH as f32;
            let inv = (f64::from(var) + 1e-12).sqrt().recip() as f32;
            for (j, x) in row.iter_mut().enumerate() {
                *x = (*x - mean) * inv * self.gamma[j] + self.beta[j];
            }
        }
        Ok(hidden)
    }
}

fn numeric(values: &[usize]) -> Retained<NSArray<NSNumber>> {
    NSArray::from_retained_slice(
        &values
            .iter()
            .map(|&n| NSNumber::new_usize(n))
            .collect::<Vec<_>>(),
    )
}
fn same(values: &NSArray<NSNumber>, expected: &[usize]) -> bool {
    values.len() == expected.len() && values.iter().zip(expected).all(|(a, &b)| a.as_usize() == b)
}

fn input_tensor(
    shape: &[usize],
    strides: &[usize],
    data: &[f32],
) -> Result<Retained<MLFeatureValue>> {
    ensure!(
        shape.iter().product::<usize>() == data.len(),
        "COREML_SHAPE"
    );
    // SAFETY: all dimensions are positive and fixed by the verified model.
    let array = unsafe {
        MLMultiArray::initWithShape_dataType_error(
            MLMultiArray::alloc(),
            &numeric(shape),
            MLMultiArrayDataType::Float32,
        )
    }
    .map_err(|_| anyhow::anyhow!("COREML_ALLOC"))?;
    let written = Cell::new(false);
    let write = StackBlock::new(
        |ptr: NonNull<c_void>, size: isize, layout: NonNull<NSArray<NSNumber>>| {
            // SAFETY: Core ML lends this exact buffer and its live strides only to
            // this synchronous callback. Check shape/capacity before copying.
            if size >= std::mem::size_of_val(data) as isize
                && same(unsafe { layout.as_ref() }, strides)
            {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        data.as_ptr().cast::<u8>(),
                        ptr.as_ptr().cast::<u8>(),
                        std::mem::size_of_val(data),
                    )
                };
                written.set(true)
            }
        },
    );
    // SAFETY: the stack block is alive during the non-escaping call.
    unsafe { array.getMutableBytesWithHandler(&write) };
    ensure!(written.get(), "COREML_WRITE");
    // SAFETY: all entries have been initialized above. The feature retains the array.
    Ok(unsafe { MLFeatureValue::featureValueWithMultiArray(&array) })
}

fn output_tensor(array: &MLMultiArray) -> Result<Vec<f32>> {
    // SAFETY: retained prediction output, read synchronously on the model's sole thread.
    let (shape, ty, layout) = unsafe { (array.shape(), array.dataType(), array.strides()) };
    ensure!(
        same(&shape, &[1, WINDOW, CLASSES])
            && ty == MLMultiArrayDataType::Float32
            && layout.len() == 3,
        "COREML_OUTPUT"
    );
    let stride = layout.objectAtIndex(1).as_usize();
    let step = layout.objectAtIndex(2).as_usize();
    ensure!(stride > 0 && step > 0, "COREML_STRIDES");
    let count = (WINDOW - 1)
        .checked_mul(stride)
        .and_then(|n| n.checked_add((CLASSES - 1).checked_mul(step)?))
        .and_then(|n| n.checked_add(1))
        .context("COREML_STRIDES")?;
    let result = RefCell::new(Vec::<f32>::with_capacity(CLASSES * WINDOW));
    let read = StackBlock::new(|ptr: NonNull<c_void>, bytes: isize| {
        if bytes < 0 || (bytes as usize) / 4 < count {
            return;
        }
        let p = ptr.as_ptr().cast::<f32>();
        let mut target = result.borrow_mut();
        for row in 0..WINDOW {
            for col in 0..CLASSES {
                // SAFETY: strides count Float32 elements, last index was
                // checked against the actual byte length. No pointer escapes.
                target.push(unsafe { p.add(row * stride + col * step).read_unaligned() });
            }
        }
    });
    // SAFETY: the stack block cannot outlive this synchronous read.
    unsafe { array.getBytesWithHandler(&read) };
    let values = result.into_inner();
    ensure!(
        values.len() == CLASSES * WINDOW && values.iter().all(|v| v.is_finite()),
        "COREML_DATA"
    );
    Ok(values)
}

fn predict(model: &MLModel, embed: &Embeddings, ids: &[u32]) -> Result<Vec<f32>> {
    let hidden = embed.input(ids)?;
    let mut mask = [-10000f32; WINDOW];
    mask[..ids.len()].fill(0.);
    let x = input_tensor(&[1, WINDOW, WIDTH], &[WINDOW * WIDTH, WIDTH, 1], &hidden)?;
    let m = input_tensor(&[1, 1, 1, WINDOW], &[WINDOW, WINDOW, WINDOW, 1], &mask)?;
    let entries = NSDictionary::<NSString, AnyObject>::from_slices(
        &[ns_string!("x"), ns_string!("mask")],
        &[&x, &m],
    );
    // SAFETY: both named values are MLFeatureValues of the declared shapes,
    // retained across synchronous prediction. The output is checked independently.
    let array = unsafe {
        let features = MLDictionaryFeatureProvider::initWithDictionary_error(
            MLDictionaryFeatureProvider::alloc(),
            &entries,
        )
        .map_err(|_| anyhow::anyhow!("COREML_FEATURES"))?;
        let output = model
            .predictionFromFeatures_error(ProtocolObject::from_ref(&*features))
            .map_err(|_| anyhow::anyhow!("COREML_PREDICT"))?;
        output
            .featureValueForName(ns_string!("logits"))
            .context("COREML_LOGITS")?
            .multiArrayValue()
            .context("COREML_OUTPUT")?
    };
    output_tensor(&array)
}

pub(super) struct Native {
    sender: Option<Sender<Zeroizing<Vec<u32>>>>,
    worker: Option<std::thread::JoinHandle<()>>,
    receiver: Receiver<Result<Vec<f32>>>,
}
impl Native {
    pub(super) fn new(weights: &Path, program: &Path) -> Result<Self> {
        verify_program(program)?;
        let embeddings = Embeddings::read(weights)?;
        let program = program.to_owned();
        let (sender, requests) = channel::<Zeroizing<Vec<u32>>>();
        let (replies, receiver) = channel();
        let (loaded, start) = channel();
        let worker = std::thread::Builder::new()
            .name("Guard Core ML".into())
            .spawn(move || {
                let model = autoreleasepool(|_| {
                    let url = NSURL::from_directory_path(&program)?;
                    // SAFETY: the URL refers to a verified local compiled model.
                    unsafe { MLModel::modelWithContentsOfURL_error(&url) }.ok()
                });
                let Some(model) = model else { return };
                if loaded.send(()).is_err() {
                    return;
                }
                for ids in requests {
                    let output = autoreleasepool(|_| predict(&model, &embeddings, &ids));
                    if replies.send(output).is_err() {
                        break;
                    }
                }
            })?;
        start.recv().context("COREML_OPEN")?;
        Ok(Self {
            sender: Some(sender),
            receiver,
            worker: Some(worker),
        })
    }

    pub(super) fn predict(&mut self, input: &[u32]) -> Result<Vec<f32>> {
        let mut ids = Zeroizing::new(Vec::with_capacity(input.len() + 2));
        ids.push(0);
        ids.extend_from_slice(input);
        ids.push(2);
        self.sender
            .as_ref()
            .context("COREML_CLOSED")?
            .send(ids)
            .map_err(|_| anyhow::anyhow!("COREML_CLOSED"))?;
        self.receiver.recv().context("COREML_CLOSED")?
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // The owner permits at most one synchronous request. Closing the
        // sender terminates the worker before switching back to CPU.
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
