# 模型、运行库与参考实现

源码包包含模型清单与许可资料，不含大型权重或动态库。arm64 应用内置经校验的 AstrLink Guard INT8 及 ONNX Runtime。可选模型由用户另行导入或明确确认后从固定来源下载。应用不包含系统字体、Magpie 可执行文件或可选权重。

## AstrLink Guard

[QuantumNous/astrlink-guard 模型卡](https://huggingface.co/QuantumNous/astrlink-guard) 与 [固定版本目录](https://huggingface.co/QuantumNous/astrlink-guard/tree/7216b6a3b897ef903d4b1ba367ae6fb95b0fa5e4) 对应 0.1.3。使用 INT8 变体，权重未修改。输入、标签和三个文件摘要分别参照该版本 `int8/astrlink-model.json`、`int8/config.json` 和 [SHA256SUMS](https://huggingface.co/QuantumNous/astrlink-guard/blob/7216b6a3b897ef903d4b1ba367ae6fb95b0fa5e4/SHA256SUMS)。VeilNib 依据 [本地清单](astrlink-guard.json) 校验文件。

- 发布许可为 [Apache License 2.0](licenses/AstrLink-Guard-Apache-2.0.txt)。Microsoft MiniLM 底座使用 [MIT](licenses/MiniLM-MIT.txt)。
- 发布方说明，训练数据包含经修改的 [NVIDIA Nemotron-PII](https://huggingface.co/datasets/nvidia/Nemotron-PII) 衍生数据，采用 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)。
- 发布方说明，训练数据包含经修改的 [Google Engineering Practices](https://github.com/google/eng-practices) 衍生数据，采用 [CC BY 3.0](licenses/Google-eng-practices.txt)。
- 发布方说明，训练数据包含来自 [Django](https://github.com/django/django) 的衍生数据，采用 [BSD-3-Clause](licenses/Django-BSD.txt)。Django 项目及其贡献者未为此模型背书。
- 其他来源包括 [Hutool](https://github.com/dromara/hutool) 的 [MulanPSL-2.0](licenses/Hutool-MulanPSL-2.0.txt)。完整数据来源和许可清单以 [发布方 licenses 目录](https://huggingface.co/QuantumNous/astrlink-guard/tree/7216b6a3b897ef903d4b1ba367ae6fb95b0fa5e4/licenses) 为准。

## 长文本的原生 Core ML 后端

- `models/coreml/coreml.mlmodel` 与 `coreml.json` 取自 [Magpie 固定版本 Guard 目录](https://github.com/yetone/magpie/tree/62b8f3b165ec91905b95a2223a93fff4968d81ee/internal/pii/guard)。两项是未包含权重的计算图和布局描述，按原样复用，版权及 [MIT 许可](licenses/Magpie-MIT.txt) 随源码和应用提供。无需运行 Magpie 或 Go。另附的 `tensor-layout.json` 是从固定 ONNX 文件提取的张量名、形状、偏移与存储类型。
- 本项目的 `packaging/encoder.py` 在构建时从上述 AstrLink Guard INT8 文件派生一份 FP16 编码器权重，变更包括反量化、转置和按图布局写入 158 个数据块。预编译权重文件 42,650,346 字节，SHA-256 为 `267f9b34318dc952731157200451833e60fa66a7dbe1f5b5dfa4ae9b3aba3314`。应用携带 Xcode 编译的 `Guard.mlmodelc` 和未经修改的原始 INT8 文件，分别校验，派生权重同样保留 AstrLink Guard 的来源及许可说明。
- Rust 独立执行词嵌入、调度、分词、解码与融合。自动模式在内容超过单个 510 词元窗口时启用原生 Core ML。系统决定其计算设备。设置可指定只使用 ONNX Runtime CPU。不同数值精度可能改变临界置信度及最终命中。

## 运行库与参考实现

- [ONNX Runtime 1.32.0](https://github.com/microsoft/onnxruntime/releases/tag/v1.32.0) 使用 [Microsoft MIT](licenses/ONNX-Runtime-MIT.txt)。运行库压缩包和 arm64 动态库摘要均在清单中。应用随附发行目录原版许可和 `ThirdPartyNotices.txt`，存放于 `Contents/Resources/Notices`。运行库保留上游链接器签名。
- [Magpie v0.1.7141](https://github.com/yetone/magpie/tree/62b8f3b165ec91905b95a2223a93fff4968d81ee) 由 yetone 于 2026 年发布，采用 [MIT](licenses/Magpie-MIT.txt)。VeilNib 独立实现 Rust 推理和区间融合，用户可以选择连接本机的 Magpie 服务。
- GPUI 0.2.2、GPUI Component 0.5.1 与 tokenizers 0.22.2 的 Cargo 元数据标为 Apache-2.0，ort 2.0.0-rc.15 与 image 0.25.10 提供 MIT 或 Apache-2.0。构建脚本按 arm64 普通依赖树收集声明与原文，含过程宏，详见应用资源 `Notices/Rust-Inventory.json`、`Rust-Notices.txt` 和源码包 `Cargo.lock`。MPL-2.0 的 option-ext 未修改源码位于 `Notices/Source`。少数 crate 没有随归档提供许可原文，以清单标注其声明、作者和标准文本。再分发前仍需按用途复核。
- AppKit、CoreGraphics、PDFKit 和 Vision 由 macOS 提供。

## 可选权重

- [PaddlePaddle/PP-OCRv6_small_det_onnx](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/tree/28fe5895c24fd108c19eb3e8479f4ab385fbfc62) 和 [PaddlePaddle/PP-OCRv6_small_rec_onnx](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/tree/b8f84f0b80c529de40b4fbb3544b84fa7233a513) 的固定版本组成 PP-OCRv6 small。两个发布条目的模型卡均标为 Apache-2.0。共 31,191,354 字节，四个文件只在本机改短文件名，未改内容，见 [PaddleOCR 清单](paddle-ocr.json)。
- [openai/privacy-filter](https://huggingface.co/openai/privacy-filter/tree/7ffa9a043d54d1be65afb281eddf0ffbe629385b) 的固定版本标为 Apache-2.0。选用 ONNX INT8、外部张量数据、原版分词器、模型配置和默认校准，共 1,646,076,122 字节，见 [Privacy Filter 清单](privacy-filter.json) 和 [上游项目](https://github.com/openai/privacy-filter)。
- [Apache-2.0 条款](licenses/AstrLink-Guard-Apache-2.0.txt)适用于上述以该许可发布的版本。清单记录固定来源、文件名、长度和 SHA-256。程序不接受任意下载地址，无需云端 API 凭证。
