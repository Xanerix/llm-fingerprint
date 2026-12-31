use super::*;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

#[test]
fn validate_and_preview() {
    let mut form = Form {
        base: "http://127.0.0.1:1234".into(),
        model: "alias".into(),
        key: "secret".into(),
        ..Form::default()
    };
    assert_eq!(
        form.endpoint().unwrap(),
        "http://127.0.0.1:1234/v1/responses"
    );
    form.change_base("http://127.0.0.1:1234/proxy");
    form.expected = "other".into();
    assert_eq!(form.config().unwrap().model, "alias");
    assert!(form.endpoint().unwrap().ends_with("/proxy/responses"));
    form.change_base("http://127.0.0.1:4567");
    assert!(form.key.is_empty());
    for base in [
        "http://example.org",
        "https://x:pass@host",
        "https://host?",
        "https://host#",
        "https://host/v1/messages",
        "file:///report",
        "http://localhost.evil",
    ] {
        form.change_base(base);
        assert!(form.endpoint().is_err(), "{base}");
    }
    assert_eq!(probability(None), "未校准");
    assert_eq!(probability(Some(0.9927911316182622)), "99.28%");
}

#[test]
fn missing_and_corrupt_cache_stay_local() {
    let dir = tempfile::tempdir().unwrap();
    let mut options = Source::Cache.options().unwrap();
    assert!(options.sources.is_empty() && options.ttl.is_infinite());
    options.cache = dir.path().join("data.bin");
    assert!(Detector::load(&options).is_err());
    fs::write(&options.cache, b"bad").unwrap();
    assert!(Detector::load(&options).is_err());
    assert_eq!(fs::read(&options.cache).unwrap(), b"bad");
    assert!(Source::Local(dir.path().into()).load().is_err());
}

#[test]
#[ignore = "requires the two external fixtures from TECHNICAL.md"]
fn baseline() {
    let report = std::env::var_os("LLMFP_BASELINE_REPORT")
        .expect("请设置 LLMFP_BASELINE_REPORT 指向基准样本文件");
    let round = Arc::new(
        crate::import::read(std::path::Path::new(&report))
            .unwrap()
            .remove(0),
    );
    // Only pin the actual scoring inputs, independent of report metadata and formatting.
    let samples = serde_json::to_vec(&round.outputs).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(samples)),
        "323ebfe01a2e7cf0846a23b90812c63fdc0b34d1b8b4932176bfd98836bc4245",
        "首轮基准样本已变化"
    );
    let mut options = Source::Cache.options().unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(fs::read(&options.cache).unwrap())),
        "e3c2ab652ebb462574aacd99c2c4f9c8b7b527dec2d471890b8f97858e0bacb9",
        "基准指纹库已变化"
    );
    assert_eq!(round.counts, [296, 313, 298]);
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        let detector = Detector::load(&options).unwrap();
        let load = start.elapsed();
        assert_eq!(detector.built_at(), "2026-12-30T05:56:00.421Z");
        let start = Instant::now();
        let analysis = detector.analyze(&round.outputs, true).unwrap();
        times.push((load.as_micros(), start.elapsed().as_micros()));
        assert_eq!(analysis.decision, Decision::Scored);
        assert_eq!(analysis.used_outputs, 3);
        assert_eq!(analysis.results.len(), 90);
        let first = &analysis.results[0];
        assert_eq!(first.model, "gpt-6.3-astra");
        let p = first.probability.unwrap();
        println!(
            "{} {p:.17} diff={:e}",
            first.model,
            (p - 0.9927911316182622).abs()
        );
        assert!((p - 0.9927911316182622).abs() <= 1e-9);
    }
    println!("load/score µs: {times:?}");
    let p = run(Source::Cache, Job::Offline(round.clone()), |_| {});
    assert_eq!(p.ranking.len(), 3);
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("data.bin");
    fs::copy(&options.cache, &copy).unwrap();
    fs::File::options()
        .write(true)
        .open(&copy)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(100000))
        .unwrap();
    options.cache = copy;
    let detector = Detector::load(&options).unwrap();
    let mut partial = round.outputs.clone();
    partial[1].text = "1 2".into();
    for outputs in [&partial[..], &round.outputs[..1]] {
        let mut p = Progress::default();
        p.finish(detector.analyze(outputs, true).unwrap());
        assert!(p.ranking.is_empty() && p.error.is_some());
    }
}

// Use loopback only. The fake server never receives a user key or a real report.
fn mock(api: Api, case: &'static str) -> Sample {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let mut cfg = Form {
        api,
        base: format!("http://{}", server.local_addr().unwrap()),
        model: "alias".into(),
        key: "mock-key".into(),
        expected: String::new(),
    }
    .config()
    .unwrap();
    cfg.timeout = if matches!(case, "timeout" | "stall") {
        0.3
    } else {
        3.0
    };
    let worker = thread::spawn(move || {
        let start = Instant::now();
        let mut stream = loop {
            if let Ok((s, _)) = server.accept() {
                break s;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "no loopback connection; check NO_PROXY"
            );
            thread::sleep(Duration::from_millis(2));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
        }
        let headers = headers.to_ascii_lowercase();
        let path = match api {
            Api::Responses => "responses",
            Api::Messages => "messages",
            _ => "chat/completions",
        };
        assert!(headers.starts_with(&format!("post /v1/{path} ")));
        if api == Api::Messages {
            assert!(
                headers.contains("x-api-key: mock-key")
                    && headers.contains("anthropic-version: 2023-06-01")
                    && !headers.contains("authorization:")
            );
        } else {
            assert!(headers.contains("authorization: bearer mock-key"));
        }
        let len = headers
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .unwrap()
            .parse::<usize>()
            .unwrap();
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["model"], "alias");
        assert_eq!(body["stream"], true);
        match case {
            "401" | "429" | "302" => {
                write!(stream,"HTTP/1.1 {case} Error\r\nConnection: close\r\nLocation: /redirect\r\n\r\nmock-key private-detail").unwrap();
                return;
            }
            "disconnect" => return,
            "timeout" => {
                thread::sleep(Duration::from_millis(550));
                return;
            }
            _ => (),
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: ").unwrap();
        if case == "stall" {
            thread::sleep(Duration::from_millis(550));
        }
        let numbers = (1..=100)
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let (event, end) = match api {
            Api::Responses => (
                format!(r#"{{"type":"response.output_text.delta","delta":"{numbers}"}}"#),
                r#"{"type":"response.completed"}"#,
            ),
            Api::Messages => (
                format!(
                    r#"{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{numbers}"}}}}"#
                ),
                "{\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\ndata: {\"type\":\"message_stop\"}",
            ),
            _ => (
                format!(
                    r#"{{"choices":[{{"delta":{{"content":"{numbers}"}},"finish_reason":"stop"}}]}}"#
                ),
                "[DONE]",
            ),
        };
        write!(stream, "{event}\n\n").unwrap();
        if case != "truncated" {
            write!(stream, "data: {end}\n\n").unwrap();
        }
    });
    let sample = lmfpd::request_sample(
        &cfg,
        &lmfpd::Challenge {
            id: "test".into(),
            expected_count: 100,
            prompt: "test".into(),
        },
    );
    worker.join().unwrap();
    sample
}

#[test]
fn loopback_protocols() {
    for api in [Api::Responses, Api::Messages, Api::ChatCompletions] {
        let s = mock(api, "ok");
        assert_eq!(s.state, SampleState::Complete, "{:?}", s.error);
        assert_eq!(s.count, 100);
        assert!(s.first_byte_ms.is_some());
    }
}

#[test]
fn loopback_failures_and_stall() {
    for case in ["401", "429", "302", "timeout", "disconnect", "truncated"] {
        let s = mock(Api::Responses, case);
        assert_eq!(s.state, SampleState::Failed);
        let status = Row::from(&s).status;
        assert!(!status.contains("mock-key") && !status.contains("private-detail"));
        if case.parse::<u16>().is_ok() {
            assert!(status.contains(case), "{status}");
        }
        if case == "timeout" {
            assert!(
                s.first_byte_ms.is_none() && status.contains("超时"),
                "{status}"
            );
        }
    }
    let s = mock(Api::Responses, "stall");
    assert_eq!(s.state, SampleState::Complete);
    assert!(s.first_byte_ms.unwrap() < 300);
}
