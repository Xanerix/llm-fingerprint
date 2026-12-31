use crate::{detection, import};
use detection::{Form, Job, Progress, Source, probability};
use lmfpd::Api;
use nsh_base::button;
use nsh_core::{
    element::{ImageSrc, desktop::window as app_window, input},
    prelude::*,
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

#[native_module("llm-fingerprint/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

const PAPER: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x1d222b);
const BG: AdaptiveColor = AdaptiveColor::rgb(0xf3f5f8, 0x14181f);
const INK: AdaptiveColor = AdaptiveColor::rgb(0x192538, 0xf3f6fa);
const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x516076, 0xb0bdce);
const LINE: AdaptiveColor = AdaptiveColor::rgb(0xd9dfe8, 0x333e4c);
const EDGE: AdaptiveColor = AdaptiveColor::rgb(0x8491a3, 0x748398);
const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x006958, 0x73dfc8);
const TINT: AdaptiveColor = AdaptiveColor::rgb(0xe1f4ee, 0x153c38);
const ERROR: AdaptiveColor = AdaptiveColor::rgb(0xad321f, 0xffab9a);

#[derive(Clone, Copy)]
struct Ui {
    owner: Owner,
    online: Signal<bool>,
    busy: Signal<bool>,
    source: Signal<Source>,
    form: Signal<Form>,
    file: Signal<String>,
    rounds: Signal<Vec<Arc<import::Round>>>,
    index: Signal<usize>,
    progress: Signal<Progress>,
    age: Signal<u64>,
}

impl Ui {
    fn clear(self) {
        self.progress.set(Progress::default());
    }

    fn submit(self) {
        if self.busy.get() {
            return;
        }
        let job = if self.online.get() {
            match self.form.with(Form::config) {
                Ok(cfg) => Job::Online(cfg),
                Err(e) => {
                    self.progress.set(Progress::failed(e));
                    return;
                }
            }
        } else {
            let Some(round) = self
                .rounds
                .with(|rounds| rounds.get(self.index.get()).cloned())
            else {
                return;
            };
            Job::Offline(round)
        };
        let source = self.source.get();
        self.busy.set(true);
        self.age.set(0);
        self.progress.set(Progress {
            phase: "正在加载指纹库",
            ..Progress::default()
        });
        self.owner.run(|| {
            spawn(async move {
                let latest = Arc::new(Mutex::new(None));
                let snapshots = latest.clone();
                // A stalled SSE stream must not hold up shutdown of the engine runtime.
                let worker = std::thread::spawn(move || {
                    detection::run(source, job, |p| {
                        if let Ok(mut slot) = snapshots.try_lock() {
                            *slot = Some(p.clone());
                        }
                    })
                });
                while !worker.is_finished() {
                    timer(Duration::from_millis(80)).await;
                    let update = latest.lock().unwrap().take();
                    if let Some(p) = update {
                        self.progress.set(p);
                    }
                    if let Some(t) = self.progress.with(|p| p.last) {
                        self.age.set(t.elapsed().as_secs());
                    }
                }
                let result = worker
                    .join()
                    .unwrap_or_else(|_| Progress::failed("检测任务异常结束"));
                self.progress.set(result);
                self.busy.set(false);
            })
        });
    }

    fn pick(self, folder: bool) {
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        self.owner.run(|| {
            spawn(async move {
                let selection = if folder {
                    file_dialog().title("选择指纹库目录").open_folder().await
                } else {
                    file_dialog()
                        .title("选择 JSON 样本文件")
                        .filter(FileFilter::new("JSON", ["json"]))
                        .open_file()
                        .await
                };
                let mut auto_score = false;
                match selection {
                    Ok(None) => (),
                    Err(_) => self.progress.set(Progress::failed("无法打开文件选择器")),
                    Ok(Some(path)) if folder => {
                        self.clear();
                        self.source.set(Source::Local(path));
                    }
                    Ok(Some(path)) => {
                        self.rounds.set(Vec::new());
                        self.index.set(0);
                        self.file.set(path.to_string_lossy().into_owned());
                        self.progress.set(Progress {
                            phase: "正在读取报告",
                            ..Progress::default()
                        });
                        match blocking(move || import::read(&path)).await {
                            Ok(Ok(rounds)) => {
                                auto_score =
                                    rounds.len() == 1 && self.source.get() != Source::Refresh;
                                self.rounds.set(rounds.into_iter().map(Arc::new).collect());
                                self.clear();
                            }
                            Ok(Err(msg)) => self.progress.set(Progress::failed(msg)),
                            Err(_) => self.progress.set(Progress::failed("读取报告时发生异常")),
                        }
                    }
                }
                self.busy.set(false);
                if auto_score {
                    self.submit();
                }
            })
        });
    }
}

fn row() -> View {
    view().flex_row().items_center().gap_2()
}
fn panel() -> View {
    view()
        .bg(PAPER)
        .border_1()
        .border_color(LINE)
        .rounded(px(12.))
        .p_5()
        .gap_3()
}
fn title(s: &'static str) -> impl IntoElement {
    text(s)
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(INK)
}
fn note(s: impl IntoReactive<SharedString>) -> impl IntoElement {
    text(s).text_size(px(13.)).text_color(MUTED)
}

fn choice(
    ui: Ui,
    label: &'static str,
    selected: impl Fn() -> bool + Copy + 'static,
    action: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .disabled(ui.busy)
        .selected(selected)
        .on_press(action)
        .px_3()
        .h(px(34.))
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .border_1()
        .bg(move || if selected() { TINT } else { PAPER })
        .border_color(move || if selected() { ACCENT } else { LINE })
        .hover(|s| s.border_color(ACCENT))
        .focus_visible(|s| s.border_color(ACCENT).border_2())
        .active(|s| s.opacity(0.7))
        .disabled_style(|s| s.opacity(0.65))
        .child(
            text(label)
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || if selected() { ACCENT } else { INK }),
        )
}

fn primary(ui: Ui, label: &'static str, action: impl Fn() + 'static) -> impl IntoElement {
    button()
        .disabled(ui.busy)
        .on_press(action)
        .h(px(42.))
        .rounded(px(8.))
        .items_center()
        .justify_center()
        .bg(ACCENT)
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.78))
        .focus_visible(|s| s.border_2().border_color(INK))
        .disabled_style(|s| s.opacity(0.55))
        .child(
            text(label)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.))
                .text_color(PAPER),
        )
}

fn source_panel(ui: Ui) -> View {
    panel()
        .child(title("指纹库"))
        .child(
            row()
                .flex_wrap()
                .child(choice(
                    ui,
                    "本机缓存",
                    move || ui.source.get() == Source::Cache,
                    move || {
                        ui.clear();
                        ui.source.set(Source::Cache);
                    },
                ))
                .child(choice(
                    ui,
                    "选择目录…",
                    move || matches!(ui.source.get(), Source::Local(_)),
                    move || ui.pick(true),
                ))
                .child(choice(
                    ui,
                    "允许联网",
                    move || ui.source.get() == Source::Refresh,
                    move || {
                        ui.clear();
                        ui.source.set(Source::Refresh);
                    },
                )),
        )
        .child(note(move || match ui.source.get() {
            Source::Cache => "仅读取本机 data.bin，不联网更新。".into(),
            Source::Local(path) => path.to_string_lossy().into_owned(),
            Source::Refresh => "检测时允许 SDK 下载或检查更新。缓存更新后，下次加载生效。".into(),
        }))
        .child(when(
            move || ui.progress.with(|p| !p.version.is_empty()),
            move || note(move || ui.progress.with(|p| format!("构建时间  {}", p.version))),
        ))
}

fn import_panel(ui: Ui) -> View {
    panel()
        .child(title("导入复算"))
        .child(note(
            "选择包含模型回答的 JSON 文件，按轮重新计算排名。文件上限 5 MiB。",
        ))
        .child(when(
            move || !ui.file.get().is_empty(),
            move || note(move || ui.file.get()),
        ))
        .child(
            when(
                move || ui.rounds.with(Vec::is_empty),
                move || primary(ui, "选择报告…", move || ui.pick(false)),
            )
            .otherwise(move || {
                view()
                    .gap_3()
                    .child(
                        row()
                            .flex_wrap()
                            .child(choice(ui, "更换报告…", || false, move || ui.pick(false)))
                            .child(when(
                                move || ui.rounds.with(|r| r.len() > 1),
                                move || {
                                    row()
                                        .child(choice(
                                            ui,
                                            "上一轮",
                                            || false,
                                            move || {
                                                ui.clear();
                                                ui.index.update(|n| *n = n.saturating_sub(1));
                                            },
                                        ))
                                        .child(note(move || {
                                            format!(
                                                "{} / {}",
                                                ui.index.get() + 1,
                                                ui.rounds.with(Vec::len)
                                            )
                                        }))
                                        .child(choice(
                                            ui,
                                            "下一轮",
                                            || false,
                                            move || {
                                                ui.clear();
                                                ui.index.update(|n| {
                                                    *n = (*n + 1).min(ui.rounds.with(Vec::len) - 1)
                                                });
                                            },
                                        ))
                                },
                            )),
                    )
                    .child(dynamic(move || {
                        let historical = ui.rounds.with(|rounds| {
                            rounds
                                .get(ui.index.get())
                                .and_then(|r| r.historical.clone())
                        });
                        historical.map(|s| {
                            note(format!(
                                "历史首名（仅供对照）  {}",
                                s.chars().take(96).collect::<String>()
                            ))
                        })
                    }))
                    .child(primary(ui, "复算本轮", move || ui.submit()))
            }),
        )
}

fn field(
    ui: Ui,
    label: &'static str,
    hint: &'static str,
    masked: bool,
    read: fn(&Form) -> &String,
    write: fn(&mut Form, &str),
) -> View {
    view().gap_1().child(note(label)).child(
        input()
            .label(label)
            .value(move || ui.form.with(|f| read(f).clone()))
            .on_change(move |v: &str| {
                if !ui.busy.get() {
                    ui.clear();
                    ui.form.update(|f| write(f, v));
                }
            })
            .readonly(ui.busy)
            .masked(masked)
            .spell_check(false)
            .placeholder(hint)
            .h(px(36.))
            .px_3()
            .rounded(px(6.))
            .text_size(px(14.))
            .text_color(INK)
            .border_1()
            .border_color(EDGE)
            .focus(|s| s.border_color(ACCENT).border_2()),
    )
}

fn online_panel(ui: Ui) -> View {
    let mut protocols = row().flex_wrap();
    for (api, label) in [
        (Api::Responses, "Responses"),
        (Api::ChatCompletions, "Chat Completions"),
        (Api::Messages, "Messages"),
    ] {
        protocols = protocols.child(choice(
            ui,
            label,
            move || ui.form.with(|f| f.api == api),
            move || {
                ui.clear();
                ui.form.update(|f| f.api = api);
            },
        ));
    }
    panel()
        .child(title("在线检测"))
        .child(protocols)
        .child(field(
            ui,
            "Base URL",
            "https://api.example.com/v1",
            false,
            |f| &f.base,
            Form::change_base,
        ))
        .child(field(
            ui,
            "请求模型",
            "填写接口使用的模型名",
            false,
            |f| &f.model,
            |f, s| f.model = s.into(),
        ))
        .child(field(
            ui,
            "API Key",
            "仅在本次会话使用",
            true,
            |f| &f.key,
            |f, s| f.key = s.into(),
        ))
        .child(field(
            ui,
            "预期模型（可选）",
            "仅在本地对照",
            false,
            |f| &f.expected,
            |f, s| f.expected = s.into(),
        ))
        .child(note(move || {
            ui.form.with(|f| match f.endpoint() {
                Ok(url) => format!(
                    "{}  ·  {url}",
                    if f.api == Api::Messages {
                        "x-api-key"
                    } else {
                        "Bearer"
                    }
                ),
                Err(e) => e.to_owned(),
            })
        }))
        .child(primary(ui, "开始检测 · 3 次请求", move || {
            ui.submit()
        }))
}

fn samples(ui: Ui) -> View {
    let mut list = panel().child(title("样本进度"));
    let p = ui.progress.get();
    let online = ui.online.get();
    let round = ui.rounds.with(|r| r.get(ui.index.get()).cloned());
    let line = |name: String, count: String, first: String, state: String| {
        row()
            .flex_wrap()
            .child(view().w(px(38.)).child(note(name)))
            .child(
                text(count)
                    .flex_1()
                    .min_w(px(72.))
                    .text_size(px(14.))
                    .text_color(INK),
            )
            .child(when(online, move || {
                view().w(px(78.)).child(note(first.clone()))
            }))
            .child(
                view()
                    .w(px(if online { 120. } else { 72. }))
                    .items_end()
                    .child(note(state)),
            )
    };
    list = list.child(line(
        "序号".into(),
        "数字 / 目标".into(),
        "首字节".into(),
        "状态".into(),
    ));
    for i in 0..3 {
        let (count, first, status) = if let Some(r) = p.samples.get(i) {
            (
                format!("{} / {}", r.count, r.target),
                r.first_ms.map_or("—".into(), |t| format!("{t} ms")),
                r.status.clone(),
            )
        } else if !online && let Some(r) = &round {
            match r.outputs.get(i) {
                Some(o) => (
                    format!("{} / {}", r.counts[i], o.expected_count),
                    String::new(),
                    "待评分".into(),
                ),
                None => ("—".into(), String::new(), "缺少样本".into()),
            }
        } else {
            (
                "—".into(),
                "—".into(),
                if online { "待采样" } else { "待导入" }.into(),
            )
        };
        list = list.child(view().border_t_1().border_color(LINE).pt_3().child(line(
            format!("0{}  ", i + 1),
            count,
            first,
            status,
        )));
    }
    if online && p.last.is_some() && !p.phase.is_empty() {
        list = list.child(note(move || format!("上次进度更新：{} 秒前", ui.age.get())));
    }
    list
}

fn results(ui: Ui) -> View {
    let p = ui.progress.get();
    let mut card = panel().child(title("检测结果"));
    if let Some(e) = p.error {
        card = card.child(text(e).text_color(ERROR).text_size(px(15.)));
    } else if !p.phase.is_empty() {
        card = card.child(text(p.phase).text_color(ACCENT));
    } else if p.ranking.is_empty() {
        card = card.child(note(if ui.online.get() {
            "确认目标地址后开始采样。"
        } else if ui.rounds.with(Vec::is_empty) {
            "导入报告后，在这里查看最相似的三个候选。"
        } else {
            "选定轮次后，点击「复算本轮」。"
        }));
    } else {
        for (i, candidate) in p.ranking.iter().enumerate() {
            let color = if i == 0 { ACCENT } else { INK };
            let font = px(if i == 0 { 20. } else { 15. });
            card = card.child(
                row()
                    .child(note(format!("0{}", i + 1)))
                    .child(
                        text(candidate.display_name.clone())
                            .flex_1()
                            .text_color(color)
                            .text_size(font)
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        text(probability(candidate.probability))
                            .text_size(font)
                            .text_color(color),
                    ),
            );
        }
        if ui.online.get() {
            let expected = ui.form.with(|f| f.expected.trim().to_string());
            if !expected.is_empty() {
                card = card.child(note(format!("预期（仅供对照）  {expected}")));
            }
        }
    }
    if !p.version.is_empty() && p.phase.is_empty() {
        card = card.child(note(format!("有效样本  {} / 3", p.used)));
    }
    card.child(view().border_t_1().border_color(LINE).pt_3().child(note(
        "概率仅反映库内候选的相似性。真实模型可能未收录，单轮结果无法证明上游身份或排除混合路由。",
    )))
}

#[component]
pub fn App() -> impl IntoElement {
    let ui = Ui {
        owner: Owner::current(),
        online: signal(false),
        busy: signal(false),
        source: signal(Source::Cache),
        form: signal(Form::default()),
        file: signal(String::new()),
        rounds: signal(Vec::new()),
        index: signal(0),
        progress: signal(Progress::default()),
        age: signal(0),
    };
    app_window()
        .id("main")
        .title("LLM Fingerprint")
        .default_size(size(px(940.), px(760.)))
        .content(move || {
            let logo = ImageSrc::svg_markup(include_str!("../icon.svg"));
            let column = || view().flex_grow(1.).w(px(395.)).max_w_full().gap_4();
            view().flex_1().bg(BG).text_color(INK).child(
                scroll().flex_1().child(
                    view()
                        .w_full()
                        .max_w(px(1100.))
                        .self_center()
                        .p_6()
                        .gap_5()
                        .child(
                            row()
                                .flex_wrap()
                                .justify_between()
                                .child(
                                    row().gap_3().child(svg(logo).w(px(36.)).h(px(36.))).child(
                                        text("LLM Fingerprint")
                                            .text_size(px(22.))
                                            .font_weight(FontWeight::SEMIBOLD),
                                    ),
                                )
                                .child(
                                    row()
                                        .child(choice(
                                            ui,
                                            "导入复算",
                                            move || !ui.online.get(),
                                            move || {
                                                if ui.online.get() {
                                                    ui.clear();
                                                    ui.online.set(false);
                                                }
                                            },
                                        ))
                                        .child(choice(
                                            ui,
                                            "在线检测",
                                            move || ui.online.get(),
                                            move || {
                                                if !ui.online.get() {
                                                    ui.clear();
                                                    ui.online.set(true);
                                                }
                                            },
                                        )),
                                ),
                        )
                        .child(
                            view()
                                .flex_row()
                                .flex_wrap()
                                .items_start()
                                .gap_4()
                                .child(
                                    column()
                                        .child(
                                            when(ui.online, move || online_panel(ui))
                                                .otherwise(move || import_panel(ui)),
                                        )
                                        .child(source_panel(ui)),
                                )
                                .child(
                                    column()
                                        .child(dynamic(move || results(ui)))
                                        .child(dynamic(move || samples(ui))),
                                ),
                        ),
                ),
            )
        })
}
