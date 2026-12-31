use clap::{Parser, Subcommand, ValueEnum, error::ErrorKind};
use lmfpd::{Api, Detector, LoadOptions};
use nsh_app_llm_fingerprint::{
    detection::{self, Form, Job, Progress, Source, probability},
    import,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    num::NonZeroUsize,
    path::PathBuf,
    process::ExitCode,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Parser)]
#[command(
    name = "llmfp",
    version,
    about = "LLM 指纹检测 · 本地复算、单轮采样和指纹库管理"
)]
struct Cli {
    /// 标准输出只写一个 JSON 对象
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 从 JSON 样本文件离线计算模型排名
    Score {
        report: PathBuf,
        /// 从 1 开始，多轮报告必须指定
        #[arg(long)]
        round: Option<NonZeroUsize>,
        /// 含 unified_bank.json 和 shared_detector.bin 的目录
        #[arg(long)]
        bank_dir: Option<PathBuf>,
    },
    /// 使用 LLMFP_API_KEY 发送一轮 3 次请求，指纹库只读
    Detect {
        /// TOML 配置，可用命令行覆盖字段
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        api: Option<Protocol>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        model: Option<String>,
        /// 只在本地对照，不影响采样和排名
        #[arg(long)]
        expected: Option<String>,
        #[arg(long)]
        bank_dir: Option<PathBuf>,
    },
    /// 查看或更新指纹库
    Bank {
        #[command(subcommand)]
        action: Bank,
    },
}

#[derive(Subcommand)]
enum Bank {
    /// 离线验证指纹库并显示构建时间
    Info {
        #[arg(long)]
        bank_dir: Option<PathBuf>,
    },
    /// 从 SDK 默认源下载并校验，成功后替换共享缓存
    Update,
}

#[derive(Clone, Copy, ValueEnum, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
enum Protocol {
    #[default]
    Responses,
    #[serde(alias = "chat_completions")]
    #[value(alias = "chat_completions")]
    ChatCompletions,
    Messages,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {
    api: Protocol,
    base_url: String,
    model: String,
    expected: String,
    bank_dir: Option<PathBuf>,
}

fn config(path: Option<PathBuf>) -> Result<Config, String> {
    let Some(path) = path else {
        return Ok(Config::default());
    };
    let text = fs::read_to_string(&path).map_err(|_| "无法读取 UTF-8 配置文件")?;
    // TOML's diagnostic includes source lines, which may contain a misplaced key.
    let mut cfg: Config = toml::from_str(&text)
        .map_err(|_| "TOML 格式或字段无效；密钥仅支持 LLMFP_API_KEY 环境变量")?;
    if let Some(dir) = &mut cfg.bank_dir
        && let Some(parent) = path.parent()
    {
        *dir = parent.join(&*dir);
    }
    Ok(cfg)
}

fn source(dir: Option<PathBuf>) -> Result<Source, String> {
    match dir {
        Some(dir) => std::path::absolute(dir)
            .map(Source::Local)
            .map_err(|_| "本地指纹库路径无效".into()),
        None => Ok(Source::Cache),
    }
}

fn update(mut options: LoadOptions) -> Result<String, String> {
    // An existing cache makes the SDK refresh asynchronously. Use a fresh path
    // on the same volume, then validate the persisted bytes before publishing.
    let destination = options.cache;
    let parent = destination.parent().ok_or("无法定位缓存目录")?;
    fs::create_dir_all(parent).map_err(|_| "无法创建缓存目录")?;
    let stage = tempfile::tempdir_in(parent).map_err(|_| "无法创建临时目录")?;
    options.cache = stage.path().join("data.bin");
    let downloaded = Detector::load(&options).map_err(|_| "指纹库下载或解码失败，未替换缓存")?;
    options.sources.clear();
    options.ttl = f64::INFINITY;
    let verified = Detector::load(&options).map_err(|_| "下载的缓存未能写入或校验失败")?;
    if verified.built_at() != downloaded.built_at() {
        return Err("指纹库版本校验失败".into());
    }
    fs::rename(options.cache, destination).map_err(|_| "无法替换缓存，请检查目录写入权限")?;
    Ok(verified.built_at().to_owned())
}

fn run_job(source: Source, job: Job, show_progress: bool) -> Progress {
    if !show_progress {
        return detection::run(source, job, |_| {});
    }
    // Keep terminal I/O off the SDK callback thread and bound the queue.
    let (tx, rx) = mpsc::sync_channel::<Progress>(1);
    let printer = thread::spawn(move || {
        let mut last = Instant::now();
        let mut previous = Vec::new();
        for p in rx {
            if previous.len() == p.samples.len()
                && last.elapsed() < Duration::from_millis(200)
                && previous.iter().zip(&p.samples).all(|(s, r)| *s == r.status)
            {
                continue;
            }
            last = Instant::now();
            previous = p.samples.iter().map(|s| s.status.clone()).collect();
            let rows = p
                .samples
                .iter()
                .enumerate()
                .map(|(i, s)| format!("#{} {} {}/{}", i + 1, s.status, s.count, s.target))
                .collect::<Vec<_>>();
            eprintln!("{}  {}", p.phase, rows.join("  "));
        }
    });
    let result = detection::run(source, job, move |p| {
        let _ = tx.try_send(p.clone());
    });
    let _ = printer.join();
    result
}

fn execute(cli: Cli) -> Result<(u8, Value), String> {
    let progress = !cli.json && io::stderr().is_terminal();
    let mut expected = String::new();
    let mut selected = None;
    let (source, job) = match cli.command {
        Command::Bank { action } => {
            let (path, version) = match action {
                Bank::Info { bank_dir } => {
                    let src = source(bank_dir)?;
                    let detector = src.load()?;
                    let path = match src {
                        Source::Local(path) => path,
                        _ => LoadOptions::default().cache,
                    };
                    (path, detector.built_at().to_owned())
                }
                Bank::Update => {
                    if progress {
                        eprintln!("正在下载并校验指纹库…");
                    }
                    let options = LoadOptions::default();
                    (options.cache.clone(), update(options)?)
                }
            };
            if !cli.json {
                println!("指纹库：{}\n构建时间：{version}", path.display());
            }
            return Ok((
                0,
                json!({"path":path.to_string_lossy(), "built_at":version}),
            ));
        }
        Command::Score {
            report,
            round,
            bank_dir,
        } => {
            let rounds = import::read(&report)?;
            let count = rounds.len();
            if count > 1 && round.is_none() {
                return Err(format!("报告含 {count} 轮，请指定 --round 1 至 {count}"));
            }
            let n = round.map_or(1, NonZeroUsize::get);
            let sample = rounds
                .into_iter()
                .nth(n - 1)
                .ok_or_else(|| format!("轮次超出范围：1 至 {count}"))?;
            selected = Some(n);
            (source(bank_dir)?, Job::Offline(Arc::new(sample)))
        }
        Command::Detect {
            config: file,
            api,
            base_url,
            model,
            expected: supplied,
            bank_dir,
        } => {
            let cfg = config(file)?;
            expected = supplied.unwrap_or(cfg.expected);
            let form = Form {
                api: match api.unwrap_or(cfg.api) {
                    Protocol::Responses => Api::Responses,
                    Protocol::ChatCompletions => Api::ChatCompletions,
                    Protocol::Messages => Api::Messages,
                },
                base: base_url.unwrap_or(cfg.base_url),
                model: model.unwrap_or(cfg.model),
                key: env::var("LLMFP_API_KEY").map_err(|_| "请设置 LLMFP_API_KEY 环境变量")?,
                expected: String::new(),
            };
            let config = form.config()?;
            if progress {
                eprintln!("目标：{} · 3 次请求，并发 2", form.endpoint()?);
            }
            (source(bank_dir.or(cfg.bank_dir))?, Job::Online(config))
        }
    };
    let p = run_job(source, job, progress);
    let code = if p.error.is_none() {
        0
    } else if p.decision.is_some() {
        3
    } else {
        1
    };
    if !cli.json {
        if !p.version.is_empty() {
            println!("指纹库：{}  有效样本：{}/3", p.version, p.used);
        }
        for (i, r) in p.samples.iter().enumerate() {
            let timing = r
                .first_ms
                .map_or(String::new(), |ms| format!("  首字节 {ms} ms"));
            println!(
                "样本 {}  {}/{}  {}{timing}",
                i + 1,
                r.count,
                r.target,
                r.status
            );
        }
        if !expected.is_empty() {
            println!("预期模型（仅供对照）：{expected}");
        }
        if let Some(e) = &p.error {
            eprintln!("{e}");
        } else {
            println!("候选排名（库内概率）");
            for (i, r) in p.ranking.iter().enumerate() {
                println!(
                    "{}. {}  {}",
                    i + 1,
                    r.display_name,
                    probability(r.probability)
                );
            }
        }
    }
    Ok((
        code,
        json!({"round":selected,"built_at":p.version,"used_outputs":p.used,"decision":p.decision,"samples":p.samples,"ranking":p.ranking,"expected":(!expected.is_empty()).then_some(expected),"error":p.error}),
    ))
}

fn main() -> ExitCode {
    let json_mode = env::args_os()
        .skip(1)
        .take_while(|v| v != "--")
        .any(|v| v == "--json");
    let (code, mut value) = match Cli::try_parse() {
        Ok(cli) => match execute(cli) {
            Ok(result) => result,
            Err(e) => (1, json!({"error":e})),
        },
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            if !json_mode {
                let _ = e.print();
                return ExitCode::from(2);
            }
            (2, json!({"error":"命令或参数无效，请使用 --help 查看用法"}))
        }
    };
    if json_mode {
        value["ok"] = json!(code == 0);
        value["exit_code"] = json!(code);
        if writeln!(io::stdout().lock(), "{value}").is_err() {
            return ExitCode::FAILURE;
        }
    } else if code != 0 && value.get("samples").is_none() {
        eprintln!("{}", value["error"].as_str().unwrap_or_default());
    }
    ExitCode::from(code)
}
