"""Compile the fixed Guard encoder locally from the verified INT8 ONNX files."""

import hashlib
import json
import struct
import subprocess
import tempfile
import uuid
from pathlib import Path

import numpy as np


def check(ok):
    if not ok:
        raise ValueError("Incorrect Core ML input or derived weights")


def sha(body):
    return hashlib.sha256(body).hexdigest()


def program_digest(folder):
    required = [
        "analytics/coremldata.bin",
        "coremldata.bin",
        "metadata.json",
        "model.mil",
        "weights/weight.bin",
    ]
    check(
        sorted(
            f.relative_to(folder).as_posix() for f in folder.rglob("*") if f.is_file()
        )
        == required
    )
    value = hashlib.sha256()
    for name in required:
        value.update(name.encode() + b"\0")
        value.update(hashlib.sha256((folder / name).read_bytes()).digest())
    return value.hexdigest()


def compile_encoder(assets, guard, folder):
    folder.mkdir(exist_ok=False)
    model = json.loads((Path.cwd() / "models/astrlink-guard.json").read_bytes())
    for name, size, digest in model["files"]:
        item = guard / name
        check(item.stat().st_size == size and sha(item.read_bytes()) == digest)
    blob = {
        "data": (guard / "model_int8.onnx_data").read_bytes(),
        "graph": (guard / "model_int8.onnx").read_bytes(),
    }
    program = (assets / "coreml.mlmodel").read_bytes()
    spec = (assets / "coreml.json").read_bytes()
    check(
        sha(program)
        == "6999c49cf8da41d809d5005cd41e4edf06208af97a4abfc8685e6b1664b5006f"
    )
    check(
        sha(spec) == "942717bc35bd7ac433a1054a367e79c178fe98abbee6a96ba5c9129b2c3cf47e"
    )
    layout = json.loads(spec)
    tensors = json.loads((assets / "tensor-layout.json").read_bytes())

    def tensor(name):
        segment, offset, n, kind, shape = tensors[name]
        value = np.frombuffer(
            memoryview(blob[segment])[offset : offset + n],
            dtype={1: "<f4", 2: "u1", 3: "i1", 7: "<i8"}[kind],
        )
        return value.reshape(shape)

    def linear(prefix):
        matrix = tensor(prefix + "_quantized").astype(np.float32)
        bias = tensor(prefix + "_zero_point")
        matrix -= bias
        matrix *= tensor(prefix + "_scale")
        return matrix.T

    slices = {}
    for layer in range(12):
        prefix = f"inner.bert.encoder.layer.{layer}."
        mm = 1299 + 16 * layer
        for key, weight in [("ao", mm), ("up", mm + 1), ("dn", mm + 2)]:
            slices[f"l{layer}_{key}_weight"] = linear(f"onnx::MatMul_{weight}")
        slices[f"l{layer}_qkv_weight"] = linear(f"Attention_{layer}_qkv_weight")
        slices[f"l{layer}_qkv_bias"] = tensor(f"Attention_{layer}_qkv_bias")
        slices[f"l{layer}_smooth_y"] = tensor(f"r15_smooth_inv_s_{layer}")
        for key, base in [
            ("ao_bias", "attention.output.dense.bias"),
            ("up_bias", "intermediate.dense.bias"),
            ("dn_bias", "output.dense.bias"),
            ("ln1_gamma", "attention.output.LayerNorm.weight"),
            ("ln1_beta", "attention.output.LayerNorm.bias"),
            ("ln2_gamma", "output.LayerNorm.weight"),
            ("ln2_beta", "output.LayerNorm.bias"),
        ]:
            slices[f"l{layer}_{key}"] = tensor(prefix + base)
    slices["logits_weight"] = linear("onnx::MatMul_" + str(1478))
    slices["logits_bias"] = tensor("inner.classifier.bias")
    data = bytearray(layout["size"])
    struct.pack_into("<II", data, 0, len(layout["blobs"]), 2)
    for key, start in layout["blobs"]:
        array = slices.pop(key).astype("<f2").tobytes()
        struct.pack_into("<IIQQ", data, start, 0xDEADBEEF, 1, len(array), start + 64)
        data[start + 64 : start + 64 + len(array)] = array
    check(not slices and sha(data) == layout["sha256"])
    print("validated", len(layout["blobs"]), len(data), sha(data))
    with tempfile.TemporaryDirectory(dir=folder, prefix="program-") as temp:
        pkg = Path(temp) / "Guard.mlpackage"
        base = pkg / "Data/com.apple.CoreML"
        (base / "weights").mkdir(parents=True)
        (base / "weights/weight.bin").write_bytes(data)
        (base / "model.mlmodel").write_bytes(program)
        spec_id = str(uuid.uuid4()).upper()
        weight_id = str(uuid.uuid4()).upper()
        manifest = {
            "fileFormatVersion": "1.0.0",
            "rootModelIdentifier": spec_id,
            "itemInfoEntries": {
                spec_id: {
                    "author": "com.apple.CoreML",
                    "description": "CoreML Model Specification",
                    "name": "model.mlmodel",
                    "path": "com.apple.CoreML/model.mlmodel",
                },
                weight_id: {
                    "author": "com.apple.CoreML",
                    "description": "CoreML Model Weights",
                    "name": "weights",
                    "path": "com.apple.CoreML/weights",
                },
            },
        }
        (pkg / "Manifest.json").write_text(json.dumps(manifest, indent=2))
        subprocess.run(["xcrun", "coremlcompiler", "compile", pkg, folder], check=True)
    enc = folder / "Guard.mlmodelc"
    check((enc / "model.mil").is_file())
    return enc


if __name__ == "__main__":
    import os
    import sys

    compile_encoder(
        Path(sys.argv[1]), Path(os.environ["PS_MODEL_DIR"]), Path(sys.argv[2])
    )
