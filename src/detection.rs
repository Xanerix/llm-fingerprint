use crate::import::Round;
use lmfpd::{
    Analysis, AnalysisResult, Api, Decision, DetectConfig, Detector, LoadOptions, Sample,
    SampleState,
};
use std::{path::PathBuf, sync::Arc, time::Instant};
use url::{Host, Url};

#[derive(Clone, Default, PartialEq)]
pub enum Source {
    #[default]
    Cache,
    Local(PathBuf),
    Refresh,
}

impl Source {
    fn options(&self) -> Result<LoadOptions, String> {
        let mut options = LoadOptions::default();
        match self {
            Source::Cache => {
                options.sources.clear();
                options.ttl = f64::INFINITY;
            }
            Source::Local(path) => {
                if !path.is_absolute() {
                    return Err("请选择本地绝对路径".into());
                }
                options.sources = vec![path.to_str().ok_or("目录路径编码无效")?.into()];
            }
            Source::Refresh => (),
        }
        Ok(options)
    }

    pub fn load(&self) -> Result<Detector, String> {
        Detector::load(&self.options()?).map_err(|_| {
            match self {
                Source::Cache => "本机缓存缺失或损坏，请选择本地目录或允许联网加载",
                Source::Local(_) => "无法加载目录，请检查 unified_bank.json 与 shared_detector.bin",
                Source::Refresh => "指纹库加载失败，请检查网络或改用本地目录",
            }
            .into()
        })
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Form {
    pub api: Api,
    pub base: String,
    pub model: String,
    pub key: String,
    pub expected: String,
}

fn origin(base: &str) -> Option<url::Origin> {
    Url::parse(base.trim()).ok().map(|url| url.origin())
}

impl Form {
    pub fn change_base(&mut self, base: &str) {
        let next = origin(base);
        if next.is_none() || origin(&self.base) != next {
            self.key.clear();
        }
        self.base = base.into();
    }

    pub fn endpoint(&self) -> Result<String, &'static str> {
        let base = self.base.trim();
        let url = Url::parse(base).map_err(|_| "请填写完整的 Base URL")?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || base.contains(['\\', '@', '?', '#'])
            || base.chars().any(char::is_control)
        {
            return Err("仅支持 HTTP(S)，不允许凭据、查询参数或片段");
        }
        let local = match url.host() {
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            Some(Host::Domain(name)) => name == "localhost",
            None => false,
        };
        if !local && url.scheme() != "https" {
            return Err("非回环地址必须使用 HTTPS");
        }
        let mut preview = DetectConfig::new(base, "preview", "preview");
        preview.api = self.api;
        lmfpd::build_request(&preview, "")
            .map(|r| r.url)
            .map_err(|_| "路径与所选协议不兼容")
    }

    pub fn config(&self) -> Result<DetectConfig, &'static str> {
        let endpoint = self.endpoint()?;
        if endpoint.starts_with("http://")
            && let Some(proxy) = ureq::Proxy::try_from_env()
        {
            let uri = endpoint.parse().map_err(|_| "无法解析请求地址")?;
            if !proxy.is_no_proxy(&uri) {
                return Err("回环请求会经过代理，请将目标主机加入 NO_PROXY 后重启客户端");
            }
        }
        if self.model.trim().is_empty() || self.model.trim() != self.model {
            return Err("请填写请求模型并去掉首尾空格");
        }
        if self.key.trim().is_empty() || self.key.chars().any(char::is_control) {
            return Err("请检查 API Key");
        }
        let mut cfg = DetectConfig::new(&self.base, &self.key, &self.model);
        cfg.api = self.api;
        cfg.count = 3;
        cfg.parallel = 2;
        cfg.stream = true;
        cfg.strict = true;
        cfg.timeout = 120.0;
        lmfpd::build_request(&cfg, "").map_err(|_| "请检查请求配置")?;
        Ok(cfg)
    }
}

#[derive(Clone, PartialEq, serde::Serialize)]
pub struct Row {
    pub count: u64,
    pub target: u64,
    pub status: String,
    pub first_ms: Option<u64>,
}

fn failure(reason: &str) -> String {
    if let Some(code) = reason
        .strip_prefix("HTTP ")
        .and_then(|s| s.split_once(':'))
        .and_then(|(v, _)| v.parse::<u16>().ok())
        .filter(|v| (100..600).contains(v))
    {
        return match code {
            401 | 403 => format!("HTTP {code} 鉴权失败"),
            429 => "HTTP 429 限流".into(),
            _ => format!("HTTP {code}"),
        };
    }
    if reason.starts_with("Timed out") {
        "首字节超时"
    } else if reason.starts_with("Too few valid numbers") {
        "数字不足"
    } else if reason.starts_with("The response did not complete") {
        "响应截断"
    } else {
        "连接或响应异常"
    }
    .into()
}

impl From<&Sample> for Row {
    fn from(sample: &Sample) -> Self {
        let status = match sample.state {
            SampleState::Queued => "排队".into(),
            SampleState::Waiting => "等待首字节".into(),
            SampleState::Streaming => "接收中".into(),
            SampleState::Complete => "完成".into(),
            SampleState::Truncated => "响应截断".into(),
            SampleState::Failed => failure(sample.error.as_deref().unwrap_or_default()),
        };
        Self {
            status,
            count: sample.count,
            target: sample.expected_count,
            first_ms: sample.first_byte_ms,
        }
    }
}

pub enum Job {
    Offline(Arc<Round>),
    Online(DetectConfig),
}

#[derive(Clone, Default, PartialEq)]
pub struct Progress {
    pub phase: &'static str,
    pub version: String,
    pub samples: Vec<Row>,
    pub last: Option<Instant>,
    pub decision: Option<Decision>,
    pub ranking: Vec<AnalysisResult>,
    pub used: usize,
    pub error: Option<String>,
}

impl Progress {
    pub fn failed(reason: impl Into<String>) -> Self {
        Self {
            error: Some(reason.into()),
            ..Self::default()
        }
    }

    fn finish(&mut self, analysis: Analysis) {
        self.decision = Some(analysis.decision);
        self.used = analysis.used_outputs;
        self.error = match analysis.decision {
            Decision::Scored if self.used == 3 && !analysis.results.is_empty() => {
                self.ranking = analysis.results.into_iter().take(3).collect();
                None
            }
            Decision::NotModel => Some("序列特征与库中模型回复不符，无法排名".into()),
            Decision::Partial => Some("有效样本不足，已隐藏部分排名".into()),
            _ if self.used < 3 => Some(format!("无法评分：仅有 {} / 3 条有效样本", self.used)),
            _ => Some("本轮无法评分".into()),
        };
    }
}

pub fn run(source: Source, job: Job, mut publish: impl FnMut(&Progress) + Send) -> Progress {
    let detector = match source.load() {
        Ok(d) => d,
        Err(message) => return Progress::failed(message),
    };
    let mut p = Progress {
        version: detector.built_at().into(),
        ..Progress::default()
    };
    match job {
        Job::Offline(round) => {
            p.phase = "正在复算";
            p.samples = round
                .outputs
                .iter()
                .zip(&round.counts)
                .map(|(sample, count)| Row {
                    count: *count as u64,
                    target: sample.expected_count,
                    status: "待评分".into(),
                    first_ms: None,
                })
                .collect();
            publish(&p);
            match detector.analyze(&round.outputs, true) {
                Ok(analysis) => {
                    for (row, diag) in p.samples.iter_mut().zip(&analysis.diagnostics) {
                        row.status = if diag.accepted {
                            "有效"
                        } else {
                            "数字不足"
                        }
                        .into();
                    }
                    p.finish(analysis);
                }
                Err(_) => p.error = Some("样本无法评分，请检查报告".into()),
            }
        }
        Job::Online(cfg) => {
            p.phase = "正在采样";
            let mut complete = [false; 3];
            let result = detector.detect_with(&cfg, |index, sample| {
                let row = Row::from(sample);
                // Queued events always arrive in challenge order before workers start.
                if index == p.samples.len() {
                    p.samples.push(row);
                } else {
                    p.samples[index] = row;
                }
                p.last = Some(Instant::now());
                complete[index] = sample.state == SampleState::Complete;
                if complete.iter().all(|&done| done) {
                    p.phase = "正在评分";
                }
                publish(&p);
            });
            match result {
                Err(_) => p.error = Some("采样配置无效".into()),
                Ok(result) => {
                    p.samples = result.samples.iter().map(Row::from).collect();
                    p.used = result
                        .samples
                        .iter()
                        .filter(|s| s.state == SampleState::Complete)
                        .count();
                    if p.used != 3 {
                        p.error = Some(
                            if cfg.api == Api::Messages
                                && result.samples.iter().any(|s| {
                                    s.error
                                        .as_deref()
                                        .is_some_and(|e| e.starts_with("HTTP 401:"))
                                })
                            {
                                "鉴权失败：Messages 使用 x-api-key，请确认接口支持此方式"
                            } else {
                                "未完成全部 3 条采样，无法评分"
                            }
                            .into(),
                        );
                    } else if let Some(analysis) = result.analysis {
                        if result.error.is_some() && analysis.decision == Decision::Scored {
                            p.error = Some("评分异常，已隐藏排名".into());
                        } else {
                            p.finish(analysis);
                        }
                    } else {
                        p.error = Some("本轮没有评分结果".into());
                    }
                }
            }
        }
    }
    p.phase = "";
    p
}

pub fn probability(p: Option<f64>) -> String {
    p.map_or_else(|| "未校准".into(), |v| format!("{:.2}%", v * 100.0))
}

#[cfg(test)]
mod tests;
