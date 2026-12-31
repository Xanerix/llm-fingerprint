use lmfpd::Output;
use serde::Deserialize;
use std::{fs::File, io::Read, path::Path};

const LIMIT: u64 = 5 * 1024 * 1024;

#[derive(Deserialize)]
struct Report {
    kind: Option<String>,
    rounds: Vec<RawRound>,
}

#[derive(Deserialize)]
struct RawRound {
    samples: Vec<Answer>,
    #[serde(default)]
    top: Option<Historical>,
}

#[derive(Deserialize)]
struct Historical {
    model: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    answer: String,
    expected_count: u64,
}

#[derive(PartialEq)]
pub struct Round {
    pub outputs: Vec<Output>,
    pub counts: Vec<usize>,
    pub historical: Option<String>,
}

pub fn read(path: &Path) -> Result<Vec<Round>, String> {
    let file = File::open(path).map_err(|_| "无法打开报告，请检查文件和访问权限")?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "报告读取失败")?;
    if bytes.len() as u64 > LIMIT {
        return Err("报告超过 5 MiB 上限".into());
    }
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<Vec<Round>, String> {
    let mut json = serde_json::Deserializer::from_slice(bytes);
    let report: Report = serde_path_to_error::deserialize(&mut json).map_err(|e| {
        let err = e.inner();
        // Never display a rejected value (it can include arbitrary report content).
        let description = err.to_string();
        let reason = if description.starts_with("missing field `") {
            description.as_str()
        } else if err.is_data() {
            "字段类型错误或重复"
        } else {
            "JSON 格式错误"
        };
        format!(
            "{}：{reason}（第 {} 行，第 {} 列）",
            e.path(),
            err.line(),
            err.column()
        )
    })?;
    json.end().map_err(|e| {
        format!(
            "JSON 末尾有多余内容（第 {} 行，第 {} 列）",
            e.line(),
            e.column()
        )
    })?;
    if let Some(kind) = report.kind
        && kind != "identify"
    {
        return Err("不支持此报告类型".into());
    }
    if report.rounds.is_empty() {
        return Err("rounds 不能为空".into());
    }
    let mut rounds = Vec::new();
    for (i, round) in report.rounds.into_iter().enumerate() {
        if !(1..=3).contains(&round.samples.len()) {
            return Err(format!("rounds[{i}].samples 必须有 1 至 3 条样本"));
        }
        let mut outputs = Vec::new();
        let mut counts = Vec::new();
        for (j, sample) in round.samples.into_iter().enumerate() {
            if !(1..=9_007_199_254_740_991).contains(&sample.expected_count) {
                return Err(format!(
                    "rounds[{i}].samples[{j}].expected_count 必须为 SDK 支持的正整数"
                ));
            }
            counts.push(lmfpd::parse_numbers(&sample.answer).len());
            outputs.push(Output {
                text: sample.answer,
                expected_count: sample.expected_count,
            });
        }
        rounds.push(Round {
            outputs,
            counts,
            historical: round.top.and_then(|t| t.model),
        });
    }
    Ok(rounds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn isolated_rounds_ignore_config_and_claimed_counts() {
        let sample = json!({"answer":"1, 3, 5", "expected_count":310,"count":310});
        let data = json!({"kind":"identify","api":"ignore", "rounds":[{"samples":[sample]}, {"samples":[sample,sample]}]});
        let rounds = parse(data.to_string().as_bytes()).unwrap();
        assert_eq!(rounds[0].counts, [3]);
        assert_eq!(rounds[1].outputs.len(), 2);
        assert_eq!(rounds[1].outputs[0].expected_count, 310);
    }

    #[test]
    fn malformed_inputs_have_locations() {
        for (sample, field) in [
            (json!({"answer":""}), "expected_count"),
            (json!({"answer":1,"expected_count":3}), "answer"),
            (json!({"answer":"1", "expected_count":0}), "expected_count"),
            (
                json!({"answer":"1", "expected_count":2.5}),
                "expected_count",
            ),
        ] {
            let data = json!({"kind":"identify","rounds":[{"samples":[sample]}]});
            let error = parse(data.to_string().as_bytes()).err().unwrap();
            assert!(
                error.contains("rounds[0].samples[0]") && error.contains(field),
                "{error}"
            );
        }
        for input in [
            "{",
            r#"{"kind":"identify","rounds":[]}"#,
            r#"{"kind":"identify","rounds":[{"samples":[]}]}"#,
            r#"{"kind":"other","rounds":[]}"#,
        ] {
            assert!(parse(input.as_bytes()).is_err());
        }
    }

    #[test]
    fn oversized_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(LIMIT + 1).unwrap();
        assert!(read(file.path()).err().unwrap().contains("5 MiB"));
    }
}
