//! Database-backed reading position, review state and filtered decision queries.
use std::collections::BTreeSet;

use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Decision, Store, decision_from_row};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Filters {
    pub repo: Option<String>,
    pub thread: Option<String>,
    pub fit: Option<String>,
    pub action: Option<String>,
    pub undo: Option<String>,
    pub review: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Anchor {
    pub id: i64,
    pub offset: f32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Reading {
    pub filters: Filters,
    pub through: i64,
    pub top: Option<Anchor>,
    pub viewed: Option<i64>,
    pub expanded: BTreeSet<i64>,
    pub text_size: u8,
    pub return_to: Option<Anchor>,
}

const PAGE_SIZE: i64 = 500;
const COLUMNS: &str = "d.*, a.fit, a.basis, a.action, a.scope, a.undo,
    r.decision_id IS NOT NULL AS resolved,
    coalesce(r.sequence = (SELECT max(sequence) FROM reviewed), 0) AS last_checked,
    strftime('%H:%M', d.created_at_ms/1000, 'unixepoch', 'localtime') AS clock,
    strftime('%d/%m/%Y', d.created_at_ms/1000, 'unixepoch', 'localtime') AS day";

const FROM: &str = "FROM decisions d
    LEFT JOIN assessment a ON a.decision_id = d.id
    LEFT JOIN reviewed r ON r.decision_id = d.id";
const MATCH: &str = "(?1 IS NULL OR d.cwd = ?1)
    AND (?2 IS NULL OR d.thread_id = ?2)
    AND (?3 IS NULL OR a.fit = ?3)
    AND (?4 IS NULL OR a.action = ?4)
    AND (?5 IS NULL OR d.reversibility = ?5
         OR (?5 = 'hide_easy' AND d.reversibility != 'easy'))
    AND (?6 IS NULL OR (r.decision_id IS NOT NULL) = (?6 = 'resolved'))";

impl Filters {
    fn bindings(&self, bound: i64) -> [rusqlite::types::Value; 7] {
        [
            self.repo.clone().into(),
            self.thread.clone().into(),
            self.fit.clone().into(),
            self.action.clone().into(),
            self.undo.clone().into(),
            self.review.clone().into(),
            bound.into(),
        ]
    }
}

impl Store {
    /// One page of decisions above `after_id`, oldest first.
    pub fn list_after(&self, after_id: i64) -> Result<Vec<Decision>> {
        let sql = format!("SELECT {COLUMNS} {FROM} WHERE d.id > ?1 ORDER BY d.id LIMIT ?2");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params![after_id, PAGE_SIZE], decision_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_reading(&self, reading: &Reading) -> Result<()> {
        self.conn.execute(
            "INSERT INTO reading (id, state) VALUES (1, ?1)
            ON CONFLICT(id) DO UPDATE SET state = excluded.state",
            [serde_json::to_string(reading)?],
        )?;
        Ok(())
    }

    pub fn reading(&self) -> Result<Reading> {
        let state: Option<String> = self
            .conn
            .query_row("SELECT state FROM reading WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?;
        match state {
            Some(json) => Ok(serde_json::from_str(&json)?),
            None => Ok(Reading {
                through: self.latest_id()?,
                ..Reading::default()
            }),
        }
    }

    pub fn latest_id(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("SELECT coalesce(max(id), 0) FROM decisions", [], |r| {
                r.get(0)
            })?)
    }

    pub fn pending(&self, view: &Reading) -> Result<i64> {
        let sql = format!("SELECT count(*) {FROM} WHERE d.id > ?7 AND {MATCH}");
        Ok(self
            .conn
            .prepare_cached(&sql)?
            .query_row(view.filters.bindings(view.through), |r| r.get(0))?)
    }

    pub fn visible(&self, view: &Reading) -> Result<Vec<Decision>> {
        let sql =
            format!("SELECT {COLUMNS} {FROM} WHERE d.id <= ?7 AND {MATCH} ORDER BY d.id DESC");
        let mut stmt = self.conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(view.filters.bindings(view.through), decision_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn sources(&self, threads: bool) -> Result<Vec<String>> {
        let sql = if threads {
            "SELECT thread_id FROM decisions WHERE thread_id IS NOT NULL GROUP BY thread_id ORDER BY max(id) DESC"
        } else {
            "SELECT cwd FROM decisions WHERE cwd IS NOT NULL GROUP BY cwd ORDER BY max(id) DESC"
        };
        let mut stmt = self.conn.prepare_cached(sql)?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Return the changed decision and both ends of a possible Last checked move.
    pub fn set_resolved(&self, id: i64, resolved: bool) -> Result<Vec<Decision>> {
        const LATEST: &str = "SELECT decision_id FROM reviewed ORDER BY sequence DESC LIMIT 1";
        let tx = self.conn.unchecked_transaction()?;
        let previous: Option<i64> = tx.query_row(LATEST, [], |row| row.get(0)).optional()?;
        if resolved {
            tx.execute("INSERT INTO reviewed(decision_id) VALUES (?1)", [id])?;
        } else {
            tx.execute("DELETE FROM reviewed WHERE decision_id = ?1", [id])?;
        }
        let sql = format!("SELECT {COLUMNS} {FROM} WHERE d.id IN (?1, ?2, ({LATEST}))");
        let changed = tx
            .prepare_cached(&sql)?
            .query_map(params![id, previous], decision_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        tx.commit()?;
        Ok(changed)
    }

    pub fn resolve_through(&self, filters: &Filters, id: i64) -> Result<usize> {
        let sql = format!("INSERT INTO reviewed(decision_id)
            SELECT d.id {FROM} WHERE d.id <= ?7 AND r.decision_id IS NULL AND {MATCH} ORDER BY d.id");
        Ok(self.conn.execute(&sql, filters.bindings(id))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{
        Assessment, NewDecision, Origin, Reversibility,
        tests::{sample_input, temp_store},
    };

    #[test]
    fn feed_preserves_unclassified_entries_and_combines_all_filter_dimensions() {
        let store = temp_store();
        let input = sample_input();
        let origin = Origin {
            cwd: Some("/repo".into()),
            thread_id: Some("thread-a".into()),
            branch: None,
        };
        let legacy = store
            .insert(NewDecision {
                input: &input,
                origin: &origin,
            })
            .unwrap();
        let mut view = store.reading().unwrap();
        let rows = store.visible(&view).unwrap();
        assert_eq!(rows[0].id, legacy);
        assert!(rows[0].assessment.is_none());
        let report = Assessment {
            fit: "beyond_brief".into(),
            action: "database_write".into(),
            scope: "job table".into(),
            basis: "Only a report was requested.".into(),
            undo: "Restore snapshot".into(),
        };
        let id = store
            .record(
                NewDecision {
                    input: &input,
                    origin: &origin,
                },
                &report,
            )
            .unwrap();
        let easy = crate::store::DecisionInput {
            reversibility: Reversibility::Easy,
            ..input.clone()
        };
        store
            .record(
                NewDecision {
                    input: &easy,
                    origin: &origin,
                },
                &report,
            )
            .unwrap();
        view.filters = Filters {
            fit: Some(report.fit.clone()),
            action: Some(report.action.clone()),
            undo: Some("hide_easy".into()),
            review: Some("open".into()),
            thread: origin.thread_id.clone(),
            repo: origin.cwd.clone(),
        };
        assert_eq!(store.pending(&view).unwrap(), 1);
        assert!(store.visible(&view).unwrap().is_empty());
        view.through = store.latest_id().unwrap();
        let rows = store.visible(&view).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].assessment.as_ref(), Some(&report));
        store.set_resolved(id, true).unwrap();
        assert!(store.visible(&view).unwrap().is_empty());
        view.filters.review = Some("resolved".into());
        assert_eq!(store.visible(&view).unwrap()[0].id, id);
        view.filters.action = Some("mcp_read".into());
        assert!(store.visible(&view).unwrap().is_empty());
    }
}
