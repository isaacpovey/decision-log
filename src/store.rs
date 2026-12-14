pub mod feed;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, Row, params};
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reversibility {
    Easy,
    Moderate,
    Hard,
}

impl Reversibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Moderate => "moderate",
            Self::Hard => "hard",
        }
    }
}

impl FromSql for Reversibility {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "easy" => Ok(Self::Easy),
            "moderate" => Ok(Self::Moderate),
            "hard" => Ok(Self::Hard),
            other => Err(FromSqlError::Other(
                format!("unknown reversibility {other:?}").into(),
            )),
        }
    }
}

/// What the agent reports. Written for an engineer who has not seen the ticket or the code.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DecisionInput {
    pub title: String,
    pub context: String,
    pub decision: String,
    pub why: String,
    #[serde(default)]
    pub alternatives: Option<String>,
    pub reversibility: Reversibility,
}

pub const FITS: &[(&str, &str)] = &[
    ("within_brief", "Within brief"),
    ("assumption", "Assumption"),
    ("beyond_brief", "Beyond brief"),
    ("conflict", "Conflict"),
];

pub const ACTIONS: &[(&str, &str)] = &[
    ("analysis", "Analysis"),
    ("code_edit", "Code edit"),
    ("mcp_read", "MCP read"),
    ("mcp_write", "MCP write"),
    ("database_read", "DB read"),
    ("database_write", "DB write"),
    ("install", "Tool install"),
    ("command", "Command"),
    ("external", "External action"),
];

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Assessment {
    pub fit: String,
    pub basis: String,
    pub action: String,
    pub scope: String,
    pub undo: String,
}

/// Where the decision came from, filled in by the MCP server rather than the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origin {
    pub thread_id: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Decision {
    pub id: i64,
    pub created_at_ms: i64,
    pub input: DecisionInput,
    pub assessment: Option<Assessment>,
    pub resolved: bool,
    pub last_checked: bool,
    pub clock: String,
    pub day: String,
    pub origin: Origin,
}

pub struct NewDecision<'a> {
    pub input: &'a DecisionInput,
    pub origin: &'a Origin,
}

pub struct Store {
    conn: Connection,
}

pub fn default_db_path() -> PathBuf {
    if let Some(path) = std::env::var_os("DECISION_LOG_DB") {
        return PathBuf::from(path);
    }
    let home = std::env::var_os("HOME").map_or_else(PathBuf::new, PathBuf::from);
    home.join("Library/Application Support/decision-log/decisions.sqlite")
}

pub fn now_ms() -> i64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
}

fn decision_from_row(row: &Row) -> rusqlite::Result<Decision> {
    Ok(Decision {
        id: row.get("id")?,
        created_at_ms: row.get("created_at_ms")?,
        resolved: row.get("resolved")?,
        last_checked: row.get("last_checked")?,
        clock: row.get("clock")?,
        day: row.get("day")?,
        assessment: match row.get("fit")? {
            Some(fit) => Some(Assessment {
                fit,
                basis: row.get("basis")?,
                action: row.get("action")?,
                scope: row.get("scope")?,
                undo: row.get("undo")?,
            }),
            None => None,
        },
        input: DecisionInput {
            title: row.get("title")?,
            context: row.get("context")?,
            decision: row.get("decision")?,
            why: row.get("why")?,
            alternatives: row.get("alternatives")?,
            reversibility: row.get("reversibility")?,
        },
        origin: Origin {
            thread_id: row.get("thread_id")?,
            cwd: row.get("cwd")?,
            branch: row.get("branch")?,
        },
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::with_schema(conn)
    }

    fn with_schema(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS decisions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at_ms INTEGER NOT NULL,
                thread_id TEXT,
                cwd TEXT,
                branch TEXT,
                title TEXT NOT NULL,
                context TEXT NOT NULL,
                decision TEXT NOT NULL,
                why TEXT NOT NULL,
                alternatives TEXT,
                reversibility TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS decisions_thread ON decisions(thread_id, id);
            CREATE TABLE IF NOT EXISTS assessment (
                decision_id INTEGER PRIMARY KEY REFERENCES decisions(id),
                fit TEXT NOT NULL, basis TEXT NOT NULL, action TEXT NOT NULL,
                scope TEXT NOT NULL, undo TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS reviewed (
                sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                decision_id INTEGER NOT NULL UNIQUE REFERENCES decisions(id)
            );
            CREATE TABLE IF NOT EXISTS reading (id INTEGER PRIMARY KEY, state TEXT NOT NULL);",
        )?;
        Ok(Self { conn })
    }

    pub fn record(&self, decision: NewDecision<'_>, report: &Assessment) -> Result<i64> {
        let tx = self.conn.unchecked_transaction()?;
        let id = self.insert(decision)?;
        tx.execute(
            "INSERT INTO assessment (decision_id, fit, basis, action, scope, undo)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id,
                report.fit,
                report.basis,
                report.action,
                report.scope,
                report.undo
            ],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub fn insert(&self, NewDecision { input, origin }: NewDecision) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO decisions
                (created_at_ms, thread_id, cwd, branch, title, context, decision, why, alternatives, reversibility)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                now_ms(),
                origin.thread_id,
                origin.cwd,
                origin.branch,
                input.title,
                input.context,
                input.decision,
                input.why,
                input.alternatives,
                input.reversibility.as_str(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn temp_store() -> Store {
        Store::with_schema(Connection::open_in_memory().unwrap()).unwrap()
    }

    pub(crate) fn sample_input() -> DecisionInput {
        DecisionInput {
            title: "Use the job row for retry counts".into(),
            context: "Uploads retry on failure.".into(),
            decision: "Add retry_count to upload_jobs.".into(),
            why: "Survives restarts.".into(),
            alternatives: None,
            reversibility: Reversibility::Moderate,
        }
    }

    #[test]
    fn round_trips_a_decision() {
        let store = temp_store();
        let input = sample_input();
        let origin = Origin {
            thread_id: Some("thread-1".into()),
            cwd: Some("/repo".into()),
            branch: None,
        };

        let id = store
            .insert(NewDecision {
                input: &input,
                origin: &origin,
            })
            .unwrap();
        let decisions = store.list_after(0).unwrap();

        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].id, id);
        assert_eq!(decisions[0].input, input);
        assert_eq!(decisions[0].origin, origin);
    }

    #[test]
    fn lists_only_newer_decisions_in_order() {
        let store = temp_store();
        let input = sample_input();
        let origin = Origin::default();
        let ids: Vec<i64> = (0..3)
            .map(|_| {
                store
                    .insert(NewDecision {
                        input: &input,
                        origin: &origin,
                    })
                    .unwrap()
            })
            .collect();

        let listed: Vec<i64> = store
            .list_after(ids[0])
            .unwrap()
            .iter()
            .map(|d| d.id)
            .collect();

        assert_eq!(listed, ids[1..]);
    }

    #[test]
    fn rejects_unknown_reversibility_in_the_database() {
        let store = temp_store();
        store
            .conn
            .execute(
                "INSERT INTO decisions (created_at_ms, title, context, decision, why, reversibility)
                 VALUES (0, 't', 'c', 'd', 'w', 'sometimes')",
                [],
            )
            .unwrap();

        assert!(store.list_after(0).is_err());
    }
}
