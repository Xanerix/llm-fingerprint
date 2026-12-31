#![windows_subsystem = "windows"]

use nsh_platform_windows as platform;

fn main() -> impl std::process::Termination {
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<nsh_app_llm_fingerprint::App>()),
        platform::AppOptions {
            title: "LLM Fingerprint".into(),
            app_id: "dev.xanerix.llmfingerprint".into(),
            size: (940, 760),
            ..Default::default()
        },
    )
}
