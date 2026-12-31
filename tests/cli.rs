#![cfg(feature = "cli")]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn invoke(dir: &Path, args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_llmfp"))
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir)
        .env("LLMFP_API_KEY", "test-only-secret")
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("test-only-secret"));
    let json: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(output.status.code(), Some(code), "{json}");
    assert_eq!(json["exit_code"], code);
    assert_eq!(json["ok"], code == 0);
    json
}

#[test]
fn offline_and_invalid_arguments() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let round = json!({"samples":[{"answer":"1,2,3","expected_count":300}]});
    let report = json!({"rounds":[round, round]});
    fs::write(dir.join("report.json"), report.to_string()).unwrap();
    let output = invoke(dir, &["score", "report.json"], 1);
    assert!(output["error"].as_str().unwrap().contains("--round"));
    invoke(dir, &["score", "report.json", "--round", "0"], 2);
    let invalid = invoke(dir, &["score", "report.json", "--round", "3"], 1);
    assert!(invalid["error"].as_str().unwrap().contains("轮次"));
    let missing = invoke(dir, &["score", "report.json", "--round", "2"], 1);
    assert_eq!(missing["round"], 2);
    assert_eq!(missing["ranking"], json!([]));
    invoke(dir, &["bank", "info"], 1);
    assert!(!dir.join("lmfpd").exists());
}

#[test]
fn config_precedence_and_secret_handling() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let path = dir.join("config.toml");
    let args = ["detect", "--config", "config.toml"];
    fs::write(&path, "api_key = 'test-only-secret'").unwrap();
    let bad = invoke(dir, &args, 1);
    assert!(bad["error"].as_str().unwrap().contains("TOML"));
    fs::write(path, "api='messages'\nbase_url='https://example.invalid/v1/responses'\nmodel='alias'\nexpected='local-only'\nbank_dir='missing'").unwrap();
    let conflict = invoke(dir, &args, 1);
    assert!(conflict["error"].as_str().unwrap().contains("协议"));
    let mut overridden = args.to_vec();
    overridden.extend(["--api", "responses"]);
    let output = invoke(dir, &overridden, 1);
    assert_eq!(output["expected"], "local-only");
    assert!(
        output["error"]
            .as_str()
            .unwrap()
            .contains("unified_bank.json")
    );
    invoke(dir, &["detect", "--api-key", "test-only-secret"], 2);
}
