<p align="center">
  <img src="docs/assets/icon.png" width="108" height="108" alt="VeilNib 应用图标">
</p>

<h1 align="center">VeilNib</h1>

<p align="center">
  在 Mac 上识别、复核并遮盖文本、图片和 PDF 中的敏感信息。<br>
  <em>On-device redaction for text, images, and PDFs on Apple silicon.</em>
</p>

<p align="center">
  <a href="docs/构建与验证.md">从源码构建</a> ·
  <a href="docs/使用指南.md">使用指南</a> ·
  <a href="docs/安全设计.md">隐私与安全</a> ·
  <a href="docs/接口.md">工作原理</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/workspaceDark.png">
  <img src="docs/assets/workspace.png" alt="VeilNib 文本工作台。左侧定位机构、邮箱和网址，右侧显示掩码，底部列出命中来源和原文位置。">
</picture>

把一封邮件转给外部同事、分享一张截图，或交付一份扫描合同之前，VeilNib 帮你逐项检查哪些内容需要遮盖。默认识别在本机完成，无需账号、云端 API 或常驻服务。原文件保持不变，导出时生成新副本。

## 能处理哪些内容

| 输入 | 如何复核 | 如何导出 |
| --- | --- | --- |
| 文本 | 左右对照原文与结果。点击命中定位，排除误报、补标漏项或调整范围 | 选择全掩码、占位符或部分掩码，复制结果或另存为 UTF-8 文本 |
| PNG、JPEG | 用 Apple Vision 识别文字，放大检查边缘，手动补框、移动或缩放区域 | 把实色写入像素后重新编码为 PNG 或 JPEG |
| PDF | 逐页检查文字页、扫描页和混合页，逐页确认遮盖范围 | 将处理后的页面重建为图像型 PDF，舍弃原文字层、批注对象、附件和元数据 |

**分享前请复核最终副本。** 自动识别可能漏掉项目简称、印章、头像、签名和二维码。图片与 PDF 只移除已覆盖区域的原像素。重建后的 PDF 不保留原有搜索能力和数字签名。

## 在自己的 Mac 上运行

适用于 Apple Silicon Mac。构建需要完整 Xcode、Rust 和 Python 3.12。仓库提供源码，模型权重和 ONNX Runtime 由你在本机准备。

```sh
git clone https://github.com/Syincheng/VeilNib.git
cd VeilNib
```

先按[构建指南](docs/构建与验证.md)准备依赖和本地资源。指南提供固定版本的下载命令、SHA-256 校验和已有资源的复用方法。准备好后，在仓库根目录执行以下命令。

```sh
export PS_PYTHON="$PWD/.venv/bin/python"
./release.sh out/local
open out/local/volume/VeilNib.app
```

打包过程离线运行，输出 APP、ZIP 和 DMG。脚本使用本机 ad hoc 签名，未做 Developer ID 签名或 Apple 公证。每次构建请使用新的输出目录。

## 第一次使用

1. 选择「载入示例」，或输入、粘贴、导入自己的文本，应用会自动识别。按 **⌘↩** 可以重新识别。
2. 点击下方「命中明细」核对位置。蓝色表示已标记，黄色表示需要复核。需要补标时，进入「编辑原文」选中文字。
3. 检查右侧结果，按 **⇧⌘C** 复制或 **⇧⌘S** 导出。图片和 PDF 需先确认复核。
4. 经常出现的机构简称和内部编号，可以加入「脱敏规则」中的词典或正则。自定义规则仅在当前会话生效。

占位符能让相同内容在一段文本中保持一致。只有当前会话内最后生成、未经修改的完整占位符结果可以还原。部分掩码仍会透露首尾字符，请按分享场景选择。

## 本机处理的边界

- **默认路径**　Rust 引擎将 AstrLink Guard、格式规则与词典的命中映射回原文，合并重叠区间。短文使用 ONNX Runtime CPU，长文可用原生 Core ML。窗口由 GPUI 与 GPUI Component 构建。
- **可选模型**　可以从本机导入 PaddleOCR 或 OpenAI Privacy Filter。只有确认下载模型后，应用才会为此访问固定的模型来源。
- **可选服务**　无需安装 Magpie。只有手动连接后，待识别文字才会发给本机的 Magpie 服务。请先了解该服务的数据处理方式。
- **会话与文件**　原文和还原映射保留在当前会话。「脱敏历史」在本机记录材料类型、识别时间和数量。导出文件由用户管理。详见[安全设计与处理上限](docs/安全设计.md)。

## 许可与致谢

VeilNib 的名字由 *veil*（遮蔽）和 *nib*（笔尖）组成。项目原创代码采用 [MIT 许可](LICENSE)。

感谢 [AstrLink Guard](https://huggingface.co/QuantumNous/astrlink-guard)、[ONNX Runtime](https://github.com/microsoft/onnxruntime)、[GPUI](https://gpui.rs/)、[GPUI Component](https://github.com/longbridge/gpui-component) 和 [Magpie](https://github.com/yetone/magpie)。长文本后端复用了 Magpie 的无权重 Core ML 计算图和布局。第三方代码、模型和资源分别遵循各自的[许可与来源说明](models/NOTICE.md)。
