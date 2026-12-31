# LLM Fingerprint · Windows 原生客户端技术设计

状态：设计草案，未实现、未编译。基准日期：2026-12-31。目标平台：Windows 11 x64（MSVC）。

## 1. 要验证什么

用一个本地窗口完成两件事：导入已有的数字样本，离线复算模型排名；接入用户指定的模型 API，采集一轮样本并在本机评分。优先验证 **NSH 纯 Rust 界面 + Dubias Rust SDK `lmfpd`** 的可行性，再决定是否替代现有工具。

原型应回答三个问题：

1. 同一份指纹库和三条回答，Rust 能否复现 TypeScript SDK 的原始概率？
2. 加载指纹库、等待 SSE 和评分期间，窗口能否持续响应并显示进度？
3. 移除 Node.js、浏览器界面和本地 HTTP 服务后，实际分发体积、启动时间和内存占用如何？

首版只处理单端点、单模型、单轮检测。不做定时任务、账号管理、跨端同步、通用能力评测、自动读取其他客户端密钥或后台常驻。导入时不修改原始文件。

## 2. 技术选型与构建前提

| 层次 | 选择 | 约束 |
|---|---|---|
| 界面 | Native Shell `v0.12.0` 纯 Rust 模板 | Win32 + Direct2D + DirectWrite，使用 Rust 组件与 Signal；不引入 TSX 应用入口、QuickJS 或 WebView |
| 检测 | `lmfpd = "=0.4.0"` | 生成挑战、协议适配、流式解析、进度和评分都先交给 SDK |
| 报告导入 | `serde`、`serde_json` | 只解析需要的字段，按轮评分，不执行报告中提供的任何地址或配置 |
| 调度 | NSH 引擎任务 + 后台阻塞任务 | 初版不额外启动 Tokio 运行时，不单独部署服务 |
| 数据 | SDK 本机缓存 + 用户选择的 JSON 文件 | 无数据库；默认不保存密钥、原始回复或历史记录 |

### 本机准备情况

已查到 MSVC 2022 Build Tools（x86/x64 C++ 组件）和 Windows SDK `10.0.26100.0`。当前 `rustc` / `cargo` 是 `1.94.1`，另有 `1.95.0`；当前 PATH 未找到 `nsh`。NSH `v0.12.0` 工作区声明 `rust-version = "1.97"`，`nsh-core` 继承此要求。**现有工具链不能直接构建这个版本。**

进入实现阶段后，按以下顺序准备，保留其他项目的默认工具链：

1. 安装满足要求的 `x86_64-pc-windows-msvc` 工具链，优先验证 `1.97.0`。用项目级 `rust-toolchain.toml` 固定通过构建的版本。模板生成前可用会话级 `RUSTUP_TOOLCHAIN` 选择同一版本。
2. 使用官方 `v0.12.0` 的 `nsh-windows-x86_64.zip`，检查 `nsh --version`。CLI、模板生成的 `nsh-*` crates 同版本，提交应用的 `Cargo.lock`。
3. 在独立空目录执行 `nsh init fp-prototype --template rust`，审查生成内容，再将模板所需文件合入已有项目目录，保留本文。`nsh.json` 指定 Rust crate 和根组件 `App`。官方模板附带 `App.test.tsx`，本项目不依赖它；逻辑测试使用 `cargo test`，界面走 Windows 实机验收。
4. 在项目根运行 `cargo check`、`cargo test`、`cargo run`；再验证 `nsh run` 和 `nsh package --target windows`。先验收便携 ZIP，安装器和签名后置。记录实际运行所需的文件，不预设只有一个 EXE。

以上是后续操作，本阶段只建立文档。若框架或依赖要求更高的编译器，记录实际最低可构建版本，不在全局切换 Rust 默认版本。

## 3. 单窗口交互

窗口只有「导入复算」和「在线检测」两个入口，共用同一份结果视图。首次打开默认选中导入复算，不发送模型请求。指纹库状态显示来源和 `built_at()`，不把缓存的修改时间当作数据版本。

**导入复算。** 用户选择 JSON 样本文件。多轮报告先选轮次；每轮显示三条样本的有效数字数、目标数和评分状态。无需填写接口或密钥。导入文件中的历史排名仅供对照，当前排名始终重新计算。

**在线检测。** 输入协议、Base URL、请求模型、API Key；可选填预期模型。请求模型原样发送，预期模型只参与本地对照，不能影响 SDK 排名。提交前显示最终目标主机、路径和本轮 3 个采样任务。运行中禁用重复提交，逐条显示等待、接收、完成或失败以及首字节时间。密钥输入使用遮罩。

**结果。** 一行显示最相似的候选和库内概率，下方列出前三名、有效样本数、指纹库版本及异常原因。预期型号若为别名或库外型号，只展示排名，避免基于名称差异直接判为替换。错误或新任务开始时清除上轮结论，避免旧分数留在新任务下方。

## 4. 实现边界与线程模型

先用单个 Cargo 包，不拆 workspace。以下为拟建文件：

| 文件 | 职责 |
|---|---|
| `src/main.rs` | 保留 NSH 模板的 `run_app` 与 `AppSource::Rust` 启动入口 |
| `src/lib.rs` | `App` 根组件、表单、进度、结果和错误状态 |
| `src/detection.rs` | 加载 `Detector`、构造检测配置、处理回调和评分结果，不依赖 UI 类型 |
| `src/import.rs` | 校验报告格式，将选定轮转换为 `Vec<lmfpd::Output>` |

`lmfpd` 的调用是阻塞的。文件读取、`Detector::load`、`analyze` 和 `detect_with` 全部移到后台。先让每个任务在工作线程内部加载并持有 `Detector`，测量重复加载耗时后再决定是否复用，避免未经验证就要求跨线程共享 `Detector`。

- 引擎线程持有界面状态，流程为 `Idle → Loading → Sampling / Scoring → Finished / Failed`。离线模式跳过 `Sampling`。
- 在线使用 `detect_with`。回调在 SDK 工作线程上串行执行，同一状态可能多次上报。按样本索引覆盖最新的状态、计数和耗时。只传递小型进度快照，不在回调内更新 Signal、格式化整份报告或等待界面消费。
- 引擎线程通过 NSH 任务机制读取合并后的进度。结束时用 `DetectResult.samples` 覆盖临时快照，并检查 `analysis` 和 `error`。`Ok(DetectResult)` 不保证已生成排名。
- `timeout` 限制等待首个 SSE 正文字节或完整 JSON 响应的时间，无法保证整轮按时结束。SDK 0.4.0 不支持硬取消。首版不提供虚假取消按钮；流停滞时显示最后更新时间，关闭窗口不等待网络线程。若必须保证整轮截止时间，单独评估可取消的传输层。

## 5. 离线复算与参考库

### 5.1 数据来源

本机已有 `%LOCALAPPDATA%\lmfpd\data.bin`，约 12.84 MiB，计划与现有 TypeScript SDK 共用。若 `XDG_CACHE_HOME` 非空，SDK 会优先使用该目录下面的 `lmfpd`。不能把 `data.bin` 的父目录直接当作本地 `sources` 目录。

| 模式 | 加载策略 | 失败行为 |
|---|---|---|
| 离线复算 | `LoadOptions` 沿用缓存路径，`sources` 设为空列表，`ttl` 设为 `f64::INFINITY` | 缓存缺失或损坏时提示选择本地数据目录或显式联网获取；不得自动下载 |
| 指定本地数据目录 | `sources` 只包含一个本地目录，提供 `unified_bank.json` 和 `shared_detector.bin` | 缺文件或解码失败即报告，禁止回退到 URL |
| 允许联网加载 | 用户明确允许后使用 `LoadOptions::default()` | 无缓存时前台任务等待下载；有缓存时先返回旧数据，过期后后台检查，下次加载才可能使用新版 |

空来源列表的只读行为来自 `lmfpd 0.4.0` 的 `data.rs::load` / `refresh` 实现，属于版本相关行为。升级时用禁止出网的测试分别覆盖有效、过期、缺失和损坏缓存。若实现变化，保留官方支持的纯本地目录路径。默认 `ttl = 86400` 秒，`ttl = 0` 表示每次检查更新，不能用来关闭联网。

### 5.2 文件映射与评分语义

- 读取包含 `rounds[].samples[]` 的 JSON 文件，详见[样本格式](DEVELOPMENT.md#样本格式)。首版限制文件最大 5 MiB；空轮次、缺字段和类型错误都明确提示位置。
- 将 `rounds[i].samples[j].answer` 映射到 `Output.text`，同条 `expected_count` 映射到 `Output.expected_count`，须为正整数。禁止把不同轮次的样本拼在一起或用一条回答复制补齐。
- 每轮调用 `Detector::analyze(&outputs, true)`。正式结果要求三条有效样本且 `Decision::Scored`；`Partial`、`Unscorable`、`NotModel` 分别说明样本不足、无法评分或序列特征不符。`probability = None` 显示「未校准」，不能显示为 0%。
- 使用 `Analysis.results` 提供的顺序，显示 `display_name` 和 `probability`。`score` 用于排序，不可当成百分比。概率只表示该参考库中的条件排名；真实模型可能未收录。单轮结果不能证明上游身份，也不能排除混合路由。

## 6. 在线采样与本机兼容性

首版使用 `DetectConfig::new`，明确设 `count = 3`、`parallel = 2`、`stream = true`、`strict = true`、`timeout = 120.0` 秒。首版不自动重跑，不主动修改推理强度。默认提供 Responses、Chat Completions、Messages，Gemini 后置。

| `lmfpd::Api` | 常用路径 | 0.4.0 的鉴权方式 |
|---|---|---|
| `Responses` | `/v1/responses` | `Authorization: Bearer …` |
| `ChatCompletions` | `/v1/chat/completions` | `Authorization: Bearer …` |
| `Messages` | `/v1/messages` | `x-api-key` 和 `anthropic-version: 2023-06-01` |

最终请求路径交给 `lmfpd::build_request` 校验，界面只读取其中的 URL，不打印请求对象。裸主机默认补 `/v1`；如果用户填了路径前缀，SDK 在该路径下追加协议后缀。协议与完整路径冲突时停止，禁止自动换协议试发。

**协议兼容性：** `lmfpd 0.4.0` 的 Messages 固定发送 `x-api-key`。若目标只接受 Bearer，显示鉴权错误，不自动更换协议或重试。

### 凭据与网络边界

- 非回环主机要求 HTTPS。仅为本机回环地址允许 HTTP。拒绝 URL 内嵌凭据、查询参数和片段。更换目标主机时清空 Key。
- Key 只在本次会话内使用，不写文件、不放在命令行、不随诊断信息导出。`DetectConfig` 包含明文 `api_key`，禁止整对象调试输出。只展示经筛选的错误类别、状态码和样本编号。
- SDK 会读取系统进程的代理环境变量。实测回环端点前确认 `NO_PROXY` 覆盖对应地址。模型请求不跟随重定向；指纹库下载与采样分开处理，下载不携带用户 Key。

## 7. 可复现的首轮验收

以下是 **TypeScript SDK 已有实测值**，供 Rust 原型对照。本文未运行 Rust 检测。输入文件位于项目外，不复制进源码库。

| 项目 | 基准 |
|---|---|
| 基准样本文件 | 环境变量 `LLMFP_BASELINE_REPORT` 指定的 JSON 文件 |
| 首轮 `Vec<lmfpd::Output>` 经 `serde_json::to_vec` 序列化后的 SHA-256 | `323ebfe01a2e7cf0846a23b90812c63fdc0b34d1b8b4932176bfd98836bc4245` |
| `data.bin` SHA-256 | `e3c2ab652ebb462574aacd99c2c4f9c8b7b527dec2d471890b8f97858e0bacb9` |
| 指纹库构建时间 | `2026-12-30T05:56:00.421Z`，90 个候选 |
| 取样 | `rounds[0]`，296 / 313 / 298 个数字 |
| 预期输出 | `Scored`，`used_outputs = 3`，第一名 `gpt-6.3-astra` |
| 预期概率 | `0.9927911316182622`，显示 `99.28%` |

在允许联网更新前先校验两个文件并做基准测试。相同输入与库版本下，比较未舍入概率，绝对误差目标 `≤ 1e-9`。精确值来自 `lmfpd-sdk@0.4.0` 离线复算。缓存变化后标记「基准已变化」，重新固定相同版本再比较，不将版本差异误报为算法回归。

### 实施顺序与通过条件

| 步骤 | 验收条件 |
|---|---|
| 1. 空窗口 | 纯 Rust 模板能在 Windows 启动、关闭、切换 DPI；记录 Release 空窗口体积、首帧和空闲内存 |
| 2. 离线核心 | 阻断网络后复现上述排名和概率；缺缓存、损坏 JSON、单条样本及不足量数字都不能输出误导性结论 |
| 3. 界面联调 | 选择报告、加载数据、显示排名；加载和计算期间可以移动窗口，连续点击不会启动多个任务 |
| 4. 本机模拟接口 | 验证三种路径与请求头，覆盖分段 SSE、401、429、首字节超时、首字节后停滞、截断和连接断开；不暴露凭据，不把失败计作模型不匹配 |
| 5. 实际端点 | 用户确认后只跑一轮，记录协议兼容性、有效样本数、首字节与整轮耗时；离线回放同一批样本时排名一致 |
| 6. 便携包 | 在无 Node.js、Python 和本地服务的 Windows 环境运行。分别记录 ZIP、解压后文件、外部参考库大小和加载前后内存 |

测量使用同一机器、同一 Release 配置。记录冷启动到首帧、加载库、评分三个独立时段，至少重复 5 次并报告中位数；进程私有工作集与总工作集分列。比较空模板与集成版的增量，不把 npm 源码目录大小和 Windows 原生可执行文件大小直接对比。

## 8. 依据

- NSH：[v0.12.0](https://github.com/longbridge/nsh/releases/tag/v0.12.0) · [工作区编译要求](https://github.com/longbridge/nsh/blob/v0.12.0/Cargo.toml) · [纯 Rust 模板](https://github.com/longbridge/nsh/tree/v0.12.0/crates/nsh-cli/src/templates/rust) · [Rust 开发](https://nsh.dev/docs/rust/) · [Windows 打包](https://nsh.dev/docs/windows/)
- Dubias：[Rust SDK](https://github.com/Ikaleio/dubias/tree/e8ee7dacf6dece27b7a7b5add31a362b76c9b6d5/sdk/rust) · [`lmfpd 0.4.0` API](https://docs.rs/lmfpd/0.4.0/lmfpd/) · [缓存实现](https://docs.rs/crate/lmfpd/0.4.0/source/src/data.rs) · [请求构造](https://docs.rs/crate/lmfpd/0.4.0/source/src/request.rs)
