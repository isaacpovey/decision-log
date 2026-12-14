use std::path::Path;

use anyhow::Result;
use decision_log::{
    store::feed::Filters,
    store::{ACTIONS, Decision, FITS, Reversibility},
};
use gpui::{
    AnyElement, Context, Div, FontWeight, Stateful, Window, div, list, prelude::*, px, rems, rgb,
};

use super::DecisionFeed;

const BG: u32 = 0x101219;
const HEADER: u32 = 0x14161f;
const CARD: u32 = 0x191c25;
const BORDER: u32 = 0x303340;
const TEXT: u32 = 0xf3f4f8;
const BODY: u32 = 0xc5c9d6;
const MUTED: u32 = 0xa2a9bc;
const LAVENDER: u32 = 0xc2b3ff;
const SELECTED: u32 = 0x373052;
const GREEN: u32 = 0x81d6bb;
const AMBER: u32 = 0xf5c37b;
const CORAL: u32 = 0xff999e;

const COSTS: &[(&str, &str)] = &[
    ("hide_easy", "Hide easy"),
    ("easy", "Low"),
    ("moderate", "Medium"),
    ("hard", "High"),
];

fn repo_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(|| path.to_owned(), |s| s.to_string_lossy().into_owned())
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn label<'a>(choices: &'a [(&str, &str)], key: &'a str) -> &'a str {
    choices
        .iter()
        .find(|(id, _)| *id == key)
        .map_or(key, |(_, text)| *text)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Menu {
    Fit,
    Action,
    Undo,
    Repo,
    Thread,
}

impl Menu {
    fn value(self, filters: &Filters) -> Option<&str> {
        match self {
            Self::Fit => filters.fit.as_deref(),
            Self::Action => filters.action.as_deref(),
            Self::Undo => filters.undo.as_deref(),
            Self::Repo => filters.repo.as_deref(),
            Self::Thread => filters.thread.as_deref(),
        }
    }

    fn title(self, value: Option<&str>) -> String {
        match (self, value) {
            (Self::Fit, None) => "Instructions".into(),
            (Self::Action, None) => "Action".into(),
            (Self::Undo, None) => "Undo cost".into(),
            (Self::Repo, None) => "All repos".into(),
            (Self::Thread, None) => "All threads".into(),
            (Self::Fit, Some(v)) => label(FITS, v).into(),
            (Self::Action, Some(v)) => label(ACTIONS, v).into(),
            (Self::Undo, Some("hide_easy")) => "Hide easy".into(),
            (Self::Undo, Some(v)) => format!("Undo · {}", label(COSTS, v)),
            (Self::Repo, Some(v)) => repo_label(v),
            (Self::Thread, Some(v)) => short_id(v),
        }
    }

    fn select(self, filters: &mut Filters, value: Option<String>) {
        match self {
            Self::Fit => filters.fit = value,
            Self::Action => filters.action = value,
            Self::Undo => filters.undo = value,
            Self::Repo => filters.repo = value,
            Self::Thread => filters.thread = value,
        }
    }
}

fn button(
    id: impl Into<String>,
    text: impl Into<String>,
    active: bool,
    cx: &Context<DecisionFeed>,
    click: impl Fn(&mut DecisionFeed) -> Result<()> + 'static,
) -> Stateful<Div> {
    div()
        .id(id.into())
        .cursor_pointer()
        .rounded_md()
        .px_3()
        .py_1p5()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(if active { LAVENDER } else { BODY }))
        .bg(rgb(if active { SELECTED } else { 0x202430 }))
        .hover(|s| s.bg(rgb(0x403959)).text_color(rgb(TEXT)))
        .child(text.into())
        .on_click(cx.listener(move |feed, _, _, cx| {
            cx.stop_propagation();
            feed.status = click(feed).err().map(|error| format!("{error:#}"));
            cx.notify();
        }))
}

fn badge(text: impl Into<String>, color: u32, background: u32) -> Div {
    div()
        .rounded_md()
        .px_2()
        .py_0p5()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .bg(rgb(background))
        .text_color(rgb(color))
        .child(text.into())
}

fn section(name: &'static str, text: &str) -> Div {
    div()
        .flex()
        .gap_3()
        .child(
            div()
                .w(rems(6.3))
                .flex_shrink_0()
                .text_sm()
                .text_color(rgb(MUTED))
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(BODY))
                .child(text.to_owned()),
        )
}

impl DecisionFeed {
    fn toggle_menu(&mut self, menu: Menu) -> Result<()> {
        if self.menu == Some(menu) {
            self.menu = None;
            return Ok(());
        }
        let choices = match menu {
            Menu::Fit => FITS,
            Menu::Action => ACTIONS,
            Menu::Undo => COSTS,
            Menu::Repo | Menu::Thread => &[],
        };
        self.options = if choices.is_empty() {
            self.timeline
                .store
                .sources(menu == Menu::Thread)?
                .into_iter()
                .map(|key| {
                    let name = menu.title(Some(&key));
                    (key, name)
                })
                .collect()
        } else {
            choices
                .iter()
                .map(|(id, text)| (id.to_string(), text.to_string()))
                .collect()
        };
        self.menu = Some(menu);
        Ok(())
    }

    fn select(&mut self, menu: Menu, value: Option<String>) -> Result<()> {
        let mut filters = self.timeline.reading.filters.clone();
        menu.select(&mut filters, value);
        self.menu = None;
        self.timeline.filter(filters)
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let timeline = &self.timeline;
        let filters = &timeline.reading.filters;
        let mut controls = div().flex().flex_wrap().items_center().gap_1p5();
        for (key, title) in [
            (None, "All"),
            (Some("open"), "Open"),
            (Some("resolved"), "✓ Resolved"),
        ] {
            controls = controls.child(button(
                title,
                title,
                filters.review.as_deref() == key,
                cx,
                move |feed| {
                    let mut filters = feed.timeline.reading.filters.clone();
                    filters.review = key.map(String::from);
                    feed.menu = None;
                    feed.timeline.filter(filters)
                },
            ));
        }
        for menu in [
            Menu::Fit,
            Menu::Action,
            Menu::Undo,
            Menu::Repo,
            Menu::Thread,
        ] {
            let value = menu.value(filters);
            controls = controls.child(
                button(
                    format!("menu-{menu:?}"),
                    format!("{}  ⌄", menu.title(value)),
                    value.is_some() || self.menu == Some(menu),
                    cx,
                    move |feed| feed.toggle_menu(menu),
                )
                .max_w(rems(15.))
                .truncate(),
            );
        }
        if *filters != Filters::default() {
            controls = controls.child(button("clear", "Reset", false, cx, |feed| {
                feed.menu = None;
                feed.timeline.filter(Filters::default())
            }));
        }
        let mut head = div()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_2xl().text_color(rgb(LAVENDER)).child("◈"))
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Decision log"),
            )
            .child(div().text_sm().text_color(rgb(GREEN)).child("●  Live"))
            .child(div().flex_1());
        if timeline.reading.return_to.is_some() {
            head = head.child(button("return", "↩  Return", true, cx, |feed| {
                feed.timeline.return_to_reading()
            }));
        }
        if timeline.pending > 0 {
            head = head.child(button(
                "jump",
                format!("↑  {} new", timeline.pending),
                true,
                cx,
                |feed| feed.timeline.jump_to_latest(),
            ));
        }
        head = head.child(button(
            "size",
            "Aa",
            timeline.reading.text_size != 0,
            cx,
            |feed| {
                let timeline = &mut feed.timeline;
                timeline.reading.text_size = (timeline.reading.text_size + 1) % 3;
                timeline.list.remeasure();
                timeline.save()
            },
        ));
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_4()
            .px_6()
            .py_4()
            .bg(rgb(HEADER))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(head)
            .child(controls)
            .when_some(self.menu, |header, menu| {
                let mut options = div()
                    .id("choices")
                    .max_h(rems(10.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(button(
                        "any",
                        "Any",
                        menu.value(filters).is_none(),
                        cx,
                        move |feed| feed.select(menu, None),
                    ));
                for (value, text) in &self.options {
                    let selected = menu.value(filters) == Some(value.as_str());
                    let key = value.clone();
                    options = options.child(button(
                        format!("choice-{key}"),
                        text,
                        selected,
                        cx,
                        move |feed| feed.select(menu, Some(key.clone())),
                    ));
                }
                header.child(options)
            })
    }

    fn details(&self, row: &Decision, index: usize, cx: &Context<Self>) -> Div {
        let input = &row.input;
        let mut actions = div().flex().flex_wrap().gap_2().items_center();
        if !row.resolved {
            actions = actions.child(button(
                format!("through-{}", row.id),
                "✓  Resolve this & older matches",
                false,
                cx,
                move |feed| feed.timeline.resolve_through(index),
            ));
        }
        if let Some(thread) = &row.origin.thread_id {
            let filter = thread.clone();
            let target = thread.clone();
            let active = self.timeline.reading.filters.thread.as_ref() == Some(thread);
            actions = actions
                .child(button(
                    format!("thread-{}", row.id),
                    format!("Thread {}", short_id(thread)),
                    active,
                    cx,
                    move |feed| feed.select(Menu::Thread, (!active).then(|| filter.clone())),
                ))
                .child(button(
                    format!("open-{}", row.id),
                    "Open in T3  ↗",
                    true,
                    cx,
                    move |feed| feed.bridge.open_thread(&target),
                ));
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .pt_4()
            .mt_4()
            .border_t_1()
            .border_color(rgb(BORDER))
            .when_some(row.assessment.as_ref(), |el, a| {
                el.child(section("Instructions", &a.basis))
            })
            .child(section("Decision", &input.decision))
            .when_some(row.assessment.as_ref(), |el, a| {
                el.child(section("Undo", &a.undo))
            })
            .child(section("Context", &input.context))
            .when_some(
                input
                    .alternatives
                    .as_deref()
                    .filter(|s| !s.trim().is_empty()),
                |el, text| el.child(section("Alternative", text)),
            )
            .when_some(row.origin.branch.as_deref(), |el, text| {
                el.child(section("Branch", text))
            })
            .child(actions)
    }

    fn review_line(row: &Decision) -> Div {
        let (cost, color) = match row.input.reversibility {
            Reversibility::Easy => ("Low", GREEN),
            Reversibility::Moderate => ("Medium", AMBER),
            Reversibility::Hard => ("High", CORAL),
        };
        let mut effect = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_sm()
            .text_color(rgb(MUTED));
        if let Some(a) = &row.assessment {
            effect = effect
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(BODY))
                        .child(label(ACTIONS, &a.action).to_owned()),
                )
                .child(a.scope.clone())
                .child("·");
        }
        effect = effect.child(
            div()
                .text_color(rgb(color))
                .child(format!("{cost} undo cost")),
        );
        div()
            .flex()
            .items_center()
            .gap_3()
            .text_sm()
            .child(effect.flex_1().min_w_0())
            .child(
                div()
                    .flex_shrink_0()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if row.resolved { GREEN } else { LAVENDER }))
                    .child(if row.resolved {
                        "✓  Resolved"
                    } else {
                        "○  Resolve"
                    }),
            )
    }

    fn summary(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let row = &self.timeline.rows[index];
        let view = &self.timeline.reading;
        let id = row.id;
        let open = view.expanded.contains(&id);
        let held = view.viewed == Some(id);
        let repo = row
            .origin
            .cwd
            .as_deref()
            .map_or_else(|| "Unknown checkout".into(), repo_label);
        let mut meta = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .text_sm()
            .text_color(rgb(MUTED))
            .child(
                div()
                    .max_w(rems(18.))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(BODY))
                    .child(repo),
            )
            .child(format!("#{id}"))
            .when(row.last_checked, |el| {
                el.child(badge("✓ Last checked", GREEN, 0x19332f))
            })
            .when(held && !row.last_checked, |el| {
                el.child(badge("Last viewed", LAVENDER, SELECTED))
            })
            .child(div().flex_1());
        if let Some(a) = &row.assessment {
            let (fg, bg) = match a.fit.as_str() {
                "within_brief" => (GREEN, 0x19332f),
                "assumption" => (AMBER, 0x3a3026),
                "beyond_brief" => (CORAL, 0x40272f),
                _ => (TEXT, 0x943444),
            };
            meta = meta.child(badge(label(FITS, &a.fit), fg, bg));
        } else {
            meta = meta.child("Scope unreported");
        }
        let meta = meta.child(button(
            format!("details-{id}"),
            if open { "Less  ⌃" } else { "Details  ⌄" },
            open,
            cx,
            move |feed| feed.timeline.toggle_details(index),
        ));
        div()
            .id(format!("resolve-{id}"))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap_2()
            .child(meta)
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if row.resolved { BODY } else { TEXT }))
                    .child(row.input.title.clone()),
            )
            .child(
                div()
                    .text_color(rgb(if row.resolved { MUTED } else { BODY }))
                    .when(!open, |text| text.line_clamp(2))
                    .child(row.input.why.clone()),
            )
            .child(Self::review_line(row).mt_1())
            .on_click(cx.listener(move |feed, _, _, cx| {
                feed.status = feed
                    .timeline
                    .toggle_review(index)
                    .err()
                    .map(|e| e.to_string());
                cx.notify();
            }))
    }

    fn card(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let row = &self.timeline.rows[index];
        let view = &self.timeline.reading;
        let id = row.id;
        let open = view.expanded.contains(&id);
        let held = view.viewed == Some(id);
        let first = index == 0 || self.timeline.rows[index - 1].day != row.day;
        let rail_color = if row.resolved {
            GREEN
        } else if held {
            LAVENDER
        } else {
            MUTED
        };
        let rail = div()
            .flex()
            .pt_5()
            .gap_3()
            .flex_shrink_0()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(rail_color))
                    .child(row.clock.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(rail_color))
                            .child(if row.resolved { "✓" } else { "●" }),
                    )
                    .child(div().w(px(1.)).flex_1().bg(rgb(BORDER))),
            );
        let card = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .rounded_xl()
            .border_1()
            .px_5()
            .py_4()
            .border_color(rgb(if held { 0x8373c6 } else { BORDER }))
            .bg(rgb(if held {
                0x222137
            } else if row.resolved {
                0x151920
            } else {
                CARD
            }))
            .hover(|s| s.bg(rgb(0x222636)))
            .child(self.summary(index, cx))
            .when(open, |el| el.child(self.details(row, index, cx)));
        div()
            .w_full()
            .px_6()
            .flex()
            .flex_col()
            .when(first, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_sm()
                        .text_color(rgb(MUTED))
                        .pt_4()
                        .pb_3()
                        .child(row.day.clone())
                        .child(div().flex_1().h(px(1.)).bg(rgb(BORDER)))
                        .when(index == 0, |el| {
                            el.child(format!("{} shown", self.timeline.rows.len()))
                        }),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(rail)
                    .child(div().flex().flex_1().min_w_0().pb_3().child(card)),
            )
            .into_any_element()
    }
}

impl Render for DecisionFeed {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = (window.viewport_size().width.as_f32() / 70.).clamp(15., 21.);
        window.set_rem_size(px(base + f32::from(self.timeline.reading.text_size) * 2.));
        let empty = self.timeline.rows.is_empty();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .text_base()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .size_full()
                    .max_w(px(1280.))
                    .flex()
                    .flex_col()
                    .child(self.header(cx))
                    .when_some(self.status.clone(), |el, status| {
                        el.child(div().p_3().text_color(rgb(CORAL)).child(status))
                    })
                    .when(empty, |el| {
                        el.child(div().p_6().text_color(rgb(MUTED)).child(
                            if self.timeline.reading.filters == Filters::default() {
                                "Waiting for the first decision…"
                            } else {
                                "No matching decisions. Reset the filters to see everything."
                            },
                        ))
                    })
                    .child(
                        list(
                            self.timeline.list.clone(),
                            cx.processor(|feed, index, _, cx| feed.card(index, cx)),
                        )
                        .flex_1()
                        .w_full(),
                    ),
            )
    }
}
