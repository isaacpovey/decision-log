mod ui;

use std::time::Duration;

use anyhow::Result;
use decision_log::store::feed::{Anchor, Filters, Reading};
use decision_log::store::{Decision, Store, default_db_path};
use decision_log::t3::T3Bridge;
use gpui::{
    App, Bounds, Context, KeyBinding, ListAlignment, ListOffset, ListState, Menu, MenuItem, Task,
    TitlebarOptions, WindowBounds, WindowOptions, actions, prelude::*, px, size,
};
use gpui_platform::application;

actions!(decision_log, [Quit]);

const POLL_INTERVAL: Duration = Duration::from_millis(750);

struct Timeline {
    store: Store,
    reading: Reading,
    rows: Vec<Decision>,
    list: ListState,
    latest: i64,
    pending: i64,
}

impl Timeline {
    fn load(store: Store) -> Result<Self> {
        let reading = store.reading()?;
        let mut timeline = Self {
            store,
            reading,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(320.)),
            latest: 0,
            pending: 0,
        };
        timeline.reload(timeline.reading.top)?;
        Ok(timeline)
    }

    fn anchor(&self) -> Option<Anchor> {
        let top = self.list.logical_scroll_top();
        self.rows.get(top.item_ix).map(|row| Anchor {
            id: row.id,
            offset: top.offset_in_item.as_f32(),
        })
    }

    fn save(&mut self) -> Result<()> {
        self.reading.top = self.anchor();
        self.store.save_reading(&self.reading)
    }

    fn reload(&mut self, anchor: Option<Anchor>) -> Result<()> {
        self.latest = self.store.latest_id()?;
        let mut rows = self.store.visible(&self.reading)?;
        self.pending = self.store.pending(&self.reading)?;
        if rows.is_empty() && self.pending > 0 {
            self.reading.through = self.latest;
            rows = self.store.visible(&self.reading)?;
            self.pending = self.store.pending(&self.reading)?;
        }
        self.rows = rows;
        self.list.reset(self.rows.len());
        if let Some(anchor) = anchor {
            // If an open-only filter removed the anchor, keep its next older neighbour in place.
            let index = self.rows.partition_point(|row| row.id > anchor.id);
            if let Some(row) = self.rows.get(index) {
                self.list.scroll_to(ListOffset {
                    item_ix: index,
                    offset_in_item: px(if row.id == anchor.id {
                        anchor.offset
                    } else {
                        0.
                    }),
                });
            }
        }
        self.save()
    }

    fn poll(&mut self) -> Result<bool> {
        if self.anchor() != self.reading.top {
            self.save()?;
        }
        let latest = self.store.latest_id()?;
        if latest == self.latest {
            return Ok(false);
        }
        if self.rows.is_empty() {
            self.reload(None)?;
        } else {
            self.pending = self.store.pending(&self.reading)?;
            self.latest = latest;
        }
        Ok(true)
    }

    fn jump_to_latest(&mut self) -> Result<()> {
        if self.reading.return_to.is_none() {
            self.reading.return_to = self.anchor();
        }
        self.reading.through = self.latest;
        self.reload(None)
    }

    fn return_to_reading(&mut self) -> Result<()> {
        let anchor = self.reading.return_to.take();
        self.reload(anchor)
    }

    fn filter(&mut self, filters: Filters) -> Result<()> {
        self.reading.filters = filters;
        self.reading.return_to = None;
        self.reload(None)
    }

    fn toggle_details(&mut self, index: usize) -> Result<()> {
        let id = self.rows[index].id;
        if !self.reading.expanded.remove(&id) {
            self.reading.expanded.insert(id);
        }
        self.reading.viewed = Some(id);
        self.list.remeasure_items(index..index + 1);
        self.save()
    }

    fn toggle_review(&mut self, index: usize) -> Result<()> {
        let row = &self.rows[index];
        let changed = self.store.set_resolved(row.id, !row.resolved)?;
        self.reading.viewed = Some(row.id);
        if self.reading.filters.review.is_some() {
            return self.reload(self.anchor());
        }
        for updated in changed {
            // Rows are newest first. The previous marker may be outside the active filters.
            if let Ok(i) = self.rows.binary_search_by(|row| updated.id.cmp(&row.id)) {
                self.rows[i] = updated;
                self.list.remeasure_items(i..i + 1);
            }
        }
        self.save()
    }

    fn resolve_through(&mut self, index: usize) -> Result<()> {
        let id = self.rows[index].id;
        self.store.resolve_through(&self.reading.filters, id)?;
        self.reading.viewed = Some(id);
        self.reload(self.anchor())
    }
}

struct DecisionFeed {
    timeline: Timeline,
    bridge: T3Bridge,
    menu: Option<ui::Menu>,
    options: Vec<(String, String)>,
    status: Option<String>,
    _poll: Task<()>,
}

impl DecisionFeed {
    fn new(timeline: Timeline, bridge: T3Bridge, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL_INTERVAL).await;
                if this
                    .update(cx, |feed, cx| {
                        match feed.timeline.poll() {
                            Ok(false) => return,
                            Ok(true) => (),
                            Err(error) => {
                                feed.status = Some(format!("Could not refresh: {error:#}"))
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.on_release(|feed, _| {
            if let Err(error) = feed.timeline.save() {
                eprintln!("Could not save reading position: {error:#}");
            }
        })
        .detach();
        Self {
            timeline,
            bridge,
            menu: None,
            options: Vec::new(),
            status: None,
            _poll: poll,
        }
    }
}

fn main() -> Result<()> {
    let timeline = Timeline::load(Store::open(&default_db_path())?)?;
    let bridge = T3Bridge::load()?;
    application().run(move |cx: &mut App| {
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", Quit, None),
        ]);
        cx.set_menus([
            Menu::new("Decision Log").items([MenuItem::action("Quit Decision Log", Quit)])
        ]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let portrait = cx.displays().into_iter().find(|display| {
            let size = display.visible_bounds().size;
            size.height > size.width
        });
        let bounds = portrait.as_ref().map_or_else(
            || {
                let mut available = size(px(920.), px(1120.));
                if let Some(display) = cx.primary_display() {
                    available = available.min(&display.visible_bounds().size);
                }
                Bounds::centered(None, available, cx)
            },
            |display| display.visible_bounds(),
        );
        cx.open_window(
            WindowOptions {
                display_id: portrait.map(|d| d.id()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Decision Log".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_, cx| cx.new(|cx| DecisionFeed::new(timeline, bridge, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use decision_log::store::{Assessment, DecisionInput, NewDecision, Origin, Reversibility};
    use std::path::Path;

    fn insert(store: &Store, thread: &str) -> i64 {
        store
            .record(
                NewDecision {
                    input: &DecisionInput {
                        title: "Store retries on the job".into(),
                        decision: "Add the counter to the job record.".into(),
                        context: "The retry queue restarts during deploys.".into(),
                        why: "A restart would otherwise reset the counter.".into(),
                        alternatives: None,
                        reversibility: Reversibility::Moderate,
                    },
                    origin: &Origin {
                        thread_id: Some(thread.into()),
                        ..Origin::default()
                    },
                },
                &Assessment {
                    fit: "assumption".into(),
                    basis: "No storage requirement was specified.".into(),
                    action: "code_edit".into(),
                    scope: "Two files".into(),
                    undo: "Revert patch".into(),
                },
            )
            .unwrap()
    }

    fn empty() -> Timeline {
        Timeline::load(Store::open(Path::new(":memory:")).unwrap()).unwrap()
    }

    #[test]
    fn timeline_returns_to_same_item_and_offset_after_arrivals_and_restart() {
        let mut feed = empty();
        let id = insert(&feed.store, "A");
        insert(&feed.store, "A");
        feed.poll().unwrap();
        let filters = Filters {
            thread: Some("A".into()),
            ..Filters::default()
        };
        feed.filter(filters.clone()).unwrap();
        feed.toggle_details(1).unwrap();
        feed.list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(37.),
        });
        insert(&feed.store, "B");
        let newer = insert(&feed.store, "A");
        assert!(feed.poll().unwrap());
        assert_eq!(feed.pending, 1);
        let anchor = Some(Anchor { id, offset: 37. });
        assert_eq!(feed.anchor(), anchor);
        let mut feed = Timeline::load(feed.store).unwrap();
        assert_eq!(feed.reading.filters, filters);
        assert_eq!(feed.anchor(), anchor);
        assert_eq!(feed.reading.viewed, Some(id));
        assert!(feed.reading.expanded.contains(&id));
        assert!(!feed.rows[1].resolved);
        assert_eq!(feed.pending, 1);
        feed.jump_to_latest().unwrap();
        assert_eq!(feed.rows[0].id, newer);
        assert_eq!(feed.pending, 0);
        feed.return_to_reading().unwrap();
        assert_eq!(feed.anchor(), anchor);
    }

    #[test]
    fn timeline_preserves_original_return_point_across_multiple_batches() {
        let mut feed = empty();
        let id = insert(&feed.store, "A");
        feed.poll().unwrap();
        feed.list.scroll_to(ListOffset {
            item_ix: 0,
            offset_in_item: px(24.),
        });
        for _ in 0..2 {
            let latest = insert(&feed.store, "A");
            feed.poll().unwrap();
            feed.jump_to_latest().unwrap();
            assert_eq!(feed.rows[0].id, latest);
        }
        insert(&feed.store, "A");
        let mut feed = Timeline::load(feed.store).unwrap();
        assert_eq!(feed.pending, 1);
        feed.return_to_reading().unwrap();
        assert_eq!(feed.anchor(), Some(Anchor { id, offset: 24. }));
        assert_eq!(feed.pending, 1);
        assert!(feed.reading.return_to.is_none());
    }

    #[test]
    fn timeline_moves_last_checked_back_when_reopening_a_decision() {
        let mut feed = empty();
        for _ in 0..3 {
            insert(&feed.store, "A");
        }
        feed.poll().unwrap();
        feed.toggle_review(2).unwrap();
        feed.toggle_review(0).unwrap();
        assert!(feed.rows[0].last_checked);
        assert!(!feed.rows[2].last_checked);
        assert!(feed.rows[2].resolved);
        feed.toggle_review(0).unwrap();
        assert!(!feed.rows[0].resolved);
        assert!(!feed.rows[0].last_checked);
        assert!(feed.rows[2].last_checked);
    }

    #[test]
    fn timeline_review_is_individual_and_range_respects_filters() {
        let mut feed = empty();
        let oldest = insert(&feed.store, "A");
        let hidden = insert(&feed.store, "B");
        let middle = insert(&feed.store, "A");
        let newest = insert(&feed.store, "A");
        feed.poll().unwrap();
        feed.toggle_review(1).unwrap();
        assert!(feed.rows[1].last_checked);
        assert!(!feed.rows[3].resolved);
        feed.toggle_review(1).unwrap();
        assert!(!feed.rows[1].resolved);
        feed.filter(Filters {
            thread: Some("A".into()),
            review: Some("open".into()),
            ..Filters::default()
        })
        .unwrap();
        feed.resolve_through(1).unwrap();
        assert_eq!(feed.rows.len(), 1);
        assert_eq!(feed.rows[0].id, newest);
        feed.filter(Filters::default()).unwrap();
        let feed = Timeline::load(feed.store).unwrap();
        assert_eq!(
            feed.rows
                .iter()
                .map(|d| (d.id, d.resolved, d.last_checked))
                .collect::<Vec<_>>(),
            [
                (newest, false, false),
                (middle, true, true),
                (hidden, false, false),
                (oldest, true, false)
            ]
        );
    }
}
