use std::path::Path;
use std::time::Duration;

use decision_log::store::{Decision, Reversibility, Store, default_db_path, now_ms};
use decision_log::t3::T3Bridge;
use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, Hsla, SharedString, Task, TitlebarOptions,
    Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

const POLL_INTERVAL: Duration = Duration::from_millis(750);
const SHORT_ID_LEN: usize = 8;

mod palette {
    pub const BG: u32 = 0x16181d;
    pub const CARD: u32 = 0x1f232a;
    pub const BORDER: u32 = 0x2e333d;
    pub const TEXT: u32 = 0xe6e8ec;
    pub const MUTED: u32 = 0x8b93a1;
    pub const LABEL: u32 = 0x6f7785;
    pub const ACCENT: u32 = 0x7aa2f7;
    pub const DANGER: u32 = 0xf7768e;
    pub const EASY: u32 = 0x9ece6a;
    pub const MODERATE: u32 = 0xe0af68;
}

fn short_id(id: &str) -> String {
    id.chars().take(SHORT_ID_LEN).collect()
}

fn relative_time(created_at_ms: i64) -> String {
    let seconds = (now_ms() - created_at_ms).max(0) / 1000;
    match seconds {
        0..=59 => format!("{seconds}s ago"),
        60..=3599 => format!("{}m ago", seconds / 60),
        3600..=86_399 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86_400),
    }
}

fn reversibility_color(reversibility: Reversibility) -> u32 {
    match reversibility {
        Reversibility::Easy => palette::EASY,
        Reversibility::Moderate => palette::MODERATE,
        Reversibility::Hard => palette::DANGER,
    }
}

fn where_label(decision: &Decision) -> String {
    let repo = decision
        .origin
        .cwd
        .as_deref()
        .and_then(|cwd| Path::new(cwd).file_name())
        .map_or_else(
            || "unknown checkout".to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
    match &decision.origin.branch {
        Some(branch) => format!("{repo} · {branch}"),
        None => repo,
    }
}

#[derive(IntoElement)]
struct Section {
    label: &'static str,
    body: SharedString,
}

impl RenderOnce for Section {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette::LABEL))
                    .child(self.label),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette::TEXT))
                    .child(self.body),
            )
    }
}

#[derive(IntoElement)]
struct Badge {
    text: SharedString,
    color: u32,
}

impl RenderOnce for Badge {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .px_1p5()
            .rounded_sm()
            .border_1()
            .border_color(rgb(self.color))
            .text_xs()
            .text_color(rgb(self.color))
            .child(self.text)
    }
}

struct DecisionFeed {
    store: Store,
    bridge: T3Bridge,
    decisions: Vec<Decision>,
    last_id: i64,
    thread_filter: Option<String>,
    status: Option<SharedString>,
    _poll: Task<()>,
}

impl DecisionFeed {
    fn new(store: Store, bridge: T3Bridge, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                if this.update(cx, |feed, cx| feed.refresh(cx)).is_err() {
                    return;
                }
            }
        });
        let mut feed = Self {
            store,
            bridge,
            decisions: Vec::new(),
            last_id: 0,
            thread_filter: None,
            status: None,
            _poll: poll,
        };
        feed.load_new();
        feed
    }

    fn load_new(&mut self) {
        match self.store.list_after(self.last_id) {
            Ok(new) => {
                if let Some(last) = new.last() {
                    self.last_id = last.id;
                }
                self.decisions.extend(new);
            }
            Err(error) => self.status = Some(format!("Could not read decisions: {error:#}").into()),
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load_new();
        // Notify every tick, not only on new rows, so the relative timestamps stay current.
        cx.notify();
    }

    fn open_thread(&mut self, thread_id: &str, cx: &mut Context<Self>) {
        self.status = self
            .bridge
            .open_thread(thread_id)
            .err()
            .map(|error| format!("{error:#}").into());
        cx.notify();
    }

    fn set_thread_filter(&mut self, filter: Option<String>, cx: &mut Context<Self>) {
        self.thread_filter = filter;
        cx.notify();
    }

    fn is_visible(&self, decision: &Decision) -> bool {
        self.thread_filter
            .as_ref()
            .is_none_or(|filter| decision.origin.thread_id.as_ref() == Some(filter))
    }

    fn render_meta(decision: &Decision, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let reversibility = decision.input.reversibility;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(palette::MUTED))
            .child(format!("#{}", decision.id))
            .child(relative_time(decision.created_at_ms))
            .child(where_label(decision))
            .child(Badge {
                text: format!("{} to undo", reversibility.as_str()).into(),
                color: reversibility_color(reversibility),
            })
            .when_some(decision.origin.thread_id.clone(), |meta, thread_id| {
                meta.child(
                    div()
                        .id(format!("filter-{}", decision.id))
                        .cursor_pointer()
                        .text_color(rgb(palette::ACCENT))
                        .hover(|style| style.underline())
                        .child(format!("thread {}", short_id(&thread_id)))
                        .on_click(cx.listener(move |feed, _, _, cx| {
                            feed.set_thread_filter(Some(thread_id.clone()), cx)
                        })),
                )
            })
    }

    fn render_actions(decision: &Decision, cx: &mut Context<Self>) -> AnyElement {
        let Some(thread_id) = decision.origin.thread_id.clone() else {
            return div()
                .text_xs()
                .text_color(rgb(palette::MUTED))
                .child("No T3 thread id: recorded outside T3")
                .into_any_element();
        };
        div()
            .flex()
            .child(
                div()
                    .id(format!("open-{}", decision.id))
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(palette::ACCENT))
                    .text_sm()
                    .text_color(rgb(palette::ACCENT))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(palette::BORDER)))
                    .active(|style| style.opacity(0.8))
                    .child("Open thread in T3")
                    .on_click(cx.listener(move |feed, _, _, cx| feed.open_thread(&thread_id, cx))),
            )
            .into_any_element()
    }

    fn render_card(&self, decision: &Decision, cx: &mut Context<Self>) -> AnyElement {
        let input = &decision.input;
        let alternatives = input
            .alternatives
            .clone()
            .filter(|text| !text.trim().is_empty());

        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(rgb(palette::CARD))
            .border_1()
            .border_color(rgb(palette::BORDER))
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette::TEXT))
                    .child(input.title.clone()),
            )
            .child(Self::render_meta(decision, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Section {
                        label: "Context",
                        body: input.context.clone().into(),
                    })
                    .child(Section {
                        label: "Decision",
                        body: input.decision.clone().into(),
                    })
                    .child(Section {
                        label: "Why",
                        body: input.why.clone().into(),
                    })
                    .when_some(alternatives, |body, text| {
                        body.child(Section {
                            label: "Alternatives considered",
                            body: text.into(),
                        })
                    }),
            )
            .child(Self::render_actions(decision, cx))
            .into_any_element()
    }

    fn render_header(&self, visible: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(rgb(palette::BORDER))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette::TEXT))
                    .child("Agent decisions"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(palette::MUTED))
                    .child(format!("{visible} shown")),
            )
            .when_some(
                self.thread_filter.as_deref().map(short_id),
                |header, filter| {
                    header.child(
                        div()
                            .id("clear-filter")
                            .px_2()
                            .rounded_md()
                            .bg(rgb(palette::BORDER))
                            .text_xs()
                            .text_color(rgb(palette::TEXT))
                            .cursor_pointer()
                            .child(format!("thread {filter}  ×"))
                            .on_click(
                                cx.listener(|feed, _, _, cx| feed.set_thread_filter(None, cx)),
                            ),
                    )
                },
            )
    }
}

impl Render for DecisionFeed {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cards: Vec<_> = self
            .decisions
            .iter()
            .rev()
            .filter(|decision| self.is_visible(decision))
            .map(|decision| self.render_card(decision, cx))
            .collect();
        let visible = cards.len();

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(palette::BG))
            .child(self.render_header(visible, cx))
            .when_some(self.status.clone(), |root, message| {
                root.child(
                    div()
                        .px_4()
                        .py_2()
                        .text_sm()
                        .bg(Hsla::from(rgb(palette::DANGER)).opacity(0.15))
                        .text_color(rgb(palette::DANGER))
                        .child(message),
                )
            })
            .child(
                div()
                    .id("feed")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(cards)
                    .when(visible == 0, |feed| {
                        feed.child(
                            div()
                                .text_sm()
                                .text_color(rgb(palette::MUTED))
                                .child("No decisions yet. They appear here as agents record them."),
                        )
                    }),
            )
    }
}

fn main() -> anyhow::Result<()> {
    let store = Store::open(&default_db_path())?;
    let bridge = T3Bridge::load()?;

    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(560.0), px(820.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Decision Log".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| DecisionFeed::new(store, bridge, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}
