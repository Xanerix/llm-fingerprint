# 开发指南

[返回使用说明](README.md) · [原始技术设计与基准来源](TECHNICAL.md)

## 从源码运行

目标平台为 Windows 11 x64。安装 [rustup](https://rustup.rs/) 和 Visual Studio 2022 Build Tools，勾选「使用 C++ 的桌面开发」及 Windows SDK。仓库中的 `rust-toolchain.toml` 指定 Rust 1.97.0 MSVC，无需修改全局默认版本。

在项目根目录使用 PowerShell：

```powershell
# 启动桌面版
cargo run --locked --release

# 只构建命令行版，跳过 NSH
cargo build --locked --release --no-default-features --features cli --bin llmfp
.\target\release\llmfp.exe --help
```

首次构建需要下载依赖。运行应用所需的指纹库单独获取，详见[指纹库](#指纹库)。

## 样本格式

桌面版和 CLI 都能读取 UTF-8 JSON 文件，文件名不限。下面的 `report.json` 示例只展示字段结构，省略了大部分数字，直接使用会提示样本不足。

```json
{
  "rounds": [
    {
      "samples": [
        { "answer": "12, 47, 83", "expected_count": 300 },
        { "answer": "96, 18, 52", "expected_count": 310 },
        { "answer": "31, 85, 24", "expected_count": 295 }
      ]
    }
  ]
}
```

`rounds` 至少包含一轮。每轮的 `samples` 可包含 1 至 3 条独立回答，正式排名需要 3 条有效回答。`answer` 填完整回答文本，`expected_count` 填该次请求指定的数字个数（正整数），即使实际返回的数量不同也保持原值。无需填写来源、接口、密钥或历史排名。

## 命令行接口

以下命令假设 `llmfp.exe` 在当前目录。`score` 读取本地 JSON 样本文件，文件最大 5 MiB。多轮报告必须用 `--round` 指定轮次，从 1 开始。每次只分析一轮。

```powershell
.\llmfp.exe score .\report.json --round 1 --json
.\llmfp.exe score .\report.json --bank-dir D:\lmfpd\data
```

在线检测用 `LLMFP_API_KEY` 传入密钥。以下示例需要 PowerShell 7.1+。把地址和 `my-model` 替换为服务商提供的值，每次执行 `detect` 会发送 3 次请求。

```powershell
$env:LLMFP_API_KEY = Read-Host 'API Key' -MaskInput
try {
    .\llmfp.exe detect --api chat-completions --base-url https://api.example.com/v1 --model my-model --json
} finally {
    Remove-Item Env:LLMFP_API_KEY
}
```

也可以复制 [config.example.toml](config.example.toml) 为 `config.toml`，修改目标后在上面的 `try` 中改用 `.\llmfp.exe detect --config .\config.toml --json`。支持 `api`、`base_url`、`model`、`expected`、`bank_dir`。命令行参数优先；配置里的相对目录以配置文件所在目录为准。`expected` 只用于本地展示。密钥不写入配置文件。

| `--api` | 默认路径 | 鉴权 |
|---|---|---|
| `responses`（默认） | `/v1/responses` | `Authorization: Bearer` |
| `chat-completions` | `/v1/chat/completions` | `Authorization: Bearer` |
| `messages` | `/v1/messages` | `x-api-key` |

裸主机默认补 `/v1`。指定路径前缀时，SDK 直接追加协议后缀；完整路径和协议冲突会停止。非回环地址要求 HTTPS。配置了代理时，将本机回环目标加入 `NO_PROXY`。

### 输出与退出码

交互式终端的进度写到 stderr。`--json` 关闭进度，stdout 输出一个 JSON 对象。`--help` 和 `--version` 始终输出文本。

- 先检查 `ok` 和 `exit_code`。失败时读取 `error`，不要假定存在 `ranking`。
- `score` 和 `detect` 的分析结果包含 `built_at`、`decision`、`used_outputs`、`samples`、`ranking`。`samples[].first_ms` 是首字节毫秒数，未收到或离线复算时为 `null`。
- `ranking` 按 SDK 原始顺序保留前三名。`probability` 是 0 到 1 的库内概率，未校准时为 `null`。`score` 是排序分值。

| 退出码 | 含义 |
|---:|---|
| 0 | 命令成功 |
| 1 | 文件、配置、指纹库或请求失败 |
| 2 | 命令行语法错误 |
| 3 | 完成分析，但无法给出正式排名 |

## 指纹库

```powershell
.\llmfp.exe bank info --json
.\llmfp.exe bank update
```

`bank info` 离线校验并显示路径和构建时间。`bank update` 从 SDK 默认源重新下载整份库，在同盘临时目录回读验证后替换共享缓存。复现基准时先核对文件哈希，再决定是否更新。

- 桌面版和命令行版共用 `%LOCALAPPDATA%\lmfpd\data.bin`。非空 `XDG_CACHE_HOME` 优先，路径为 `$env:XDG_CACHE_HOME\lmfpd\data.bin`。需要隔离更新时，先将该变量指向独立目录。
- `score`、`detect` 和 `bank info` 只从本地加载指纹库。`--bank-dir` 指向包含 `unified_bank.json` 和 `shared_detector.bin` 的目录，不能直接指定 `data.bin` 所在目录。
- 桌面版默认只读缓存。选择「允许联网」后，下一次任务调用 SDK 默认加载策略：无缓存时等待下载，有缓存时先用现有数据，过期后在后台检查更新。新库在后续加载时生效。

## 代码结构

桌面版与 CLI 共用 `lmfpd 0.4.0`。`src/lib.rs` 导出共享模块，`gui` 和 `cli` 两个 Cargo feature 默认启用。

| 文件 | 职责 |
|---|---|
| `src/main.rs`、`src/gui.rs` | NSH 启动入口、窗口、表单和后台任务进度 |
| `src/bin/llmfp.rs` | 命令行参数、配置、输出和指纹库更新 |
| `src/import.rs` | 校验报告，逐轮读取 `answer` 与 `expected_count` |
| `src/detection.rs` | 加载指纹库、校验地址、采样、评分和错误分类 |

在线检测使用 `detect_with`，并发 2，开启流式传输和严格评分，不自动重试。120 秒超时仅限制等待首个 SSE 正文字节或完整 JSON 响应的时间。流开始后仍可能停滞，关闭桌面窗口不会等待采样线程。只有三条有效样本且结果为 `Scored` 才展示排名。

## 测试

```powershell
cargo fmt --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo test --locked --no-default-features --features cli
```

常规测试使用 `127.0.0.1` 随机端口和假密钥，无需真实模型接口。`tests/cli.rs` 运行实际命令行程序，检查配置覆盖、轮次选择、JSON 输出和错误处理。

### 复现离线基准

外部报告和缓存不随仓库分发。按照 [TECHNICAL.md 第 7 节](TECHNICAL.md#7-可复现的首轮验收) 准备两份文件，确保 Cargo 已缓存依赖，再执行：

```powershell
$env:LLMFP_BASELINE_REPORT = 'D:/samples/report.json'
cargo test --release --locked --offline --lib baseline -- --ignored --nocapture
```

测试只校验首轮评分输入和指纹库的 SHA-256，忽略文件名、排版和报告元数据。`--offline` 只约束 Cargo；SDK 通过空 `sources` 和无限 `ttl` 禁止自动下载。

原始基准库构建于 `2026-12-30T05:56:00.421Z`，共 90 个候选。首轮样本为 296、313、298 个数字，Rust 复算首名 `gpt-6.3-astra`，概率 `0.99279113161826194`，与 TypeScript 基准绝对误差 `2.22e-16`，目标为 `≤ 1e-9`。

## 打包

桌面便携包使用 [NSH v0.12.0 Windows x86_64](https://github.com/longbridge/nsh/releases/tag/v0.12.0)。将解压后的 `nsh/bin` 加入 `PATH`，保留相邻 `runtime` 目录。直接用 Cargo 运行时不需要 NSH CLI。

```powershell
nsh --version
nsh run --release
nsh package --target windows --out dist
```

解压 `dist/llm-fingerprint.zip` 后，保留 `llm-fingerprint.exe` 旁的 `nsh/app.json` 和 `nsh/icon.ico`。命令行版可单独分发：

```powershell
cargo build --locked --release --no-default-features --features cli --bin llmfp
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item .\target\release\llmfp.exe .\dist\llmfp.exe
Compress-Archive -Path .\dist\llmfp.exe, .\config.example.toml, .\README.md, .\DEVELOPMENT.md -DestinationPath .\dist\llmfp-windows-x64.zip -Force
```

## 首版测量记录

Windows 11 x64，同机 Cargo Release，以下为 5 次测量的中位数。首帧按启动进程到 `PrintWindow` 首次捕获非纯色客户区估计，未清空系统文件缓存。工作集通过 `Win32_PerfRawData_PerfProc_Process` 采集，导入后读数包含文件选择器开销。

| 状态 | EXE | 首帧估计 | 私有工作集 | 总工作集 |
|---|---:|---:|---:|---:|
| NSH 计数器模板 | 24.19 MiB | 287 ms | 13.05 MiB | 49.18 MiB |
| 桌面版启动后 | 25.44 MiB | 262 ms | 14.65 MiB | 54.79 MiB |
| 导入并评分后 | 同上 | — | 22.43 MiB | 95.90 MiB |

同进程加载库中位数 15.18 ms，评分中位数 35.55 ms，首次评分 395.06 ms。外部指纹库 12.84 MiB。NSH runner 使用独立构建配置，首版便携 ZIP 为 9.70 MiB，解压后 22.14 MiB。
