use std::io::{BufRead, Write};
use std::path::Path;
use std::process::Command;

use anyhow::Result;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::{ACTIONS, Assessment, DecisionInput, FITS, NewDecision, Origin, Store};

const SERVER_NAME: &str = "decision-log";
const TOOL_NAME: &str = "record_decision";
const FALLBACK_PROTOCOL_VERSION: &str = "2025-06-18";
const METHOD_NOT_FOUND: i64 = -32601;
const PARSE_ERROR: i64 = -32700;

pub const INSTRUCTIONS: &str = "\
The user monitors your work through a live decision log. You MUST call record_decision every time \
you make a decision that the ticket, the user's instructions, or the repository's existing \
conventions did not already settle.

That includes: choosing between two or more reasonable approaches; interpreting an ambiguous or \
underspecified requirement; deciding scope (adding, cutting or deferring work); picking a default, \
name, data shape, library or threshold the user did not specify; deviating from an instruction or a \
convention; skipping a check, test or step; and working around a failure instead of fixing it.

It does not include mechanical steps the instructions already dictate (running the tests you were \
told to run, reading files, fixing a typo).

Call it at the moment you decide, before acting on the decision, not batched at the end. One call \
per decision.

Write for an accomplished engineer who has NOT read the ticket, this conversation or this codebase. \
Start the title with a verb. Put the one concrete consequence that drove the choice in why. \
Keep file paths and implementation details in context and decision. Do not repeat the title. \
Report the planned action and its reach. Compare it with the actual instruction. A log entry \
never authorizes an action or overrides a constraint.";

fn tool_definition() -> Value {
    json!({
        "name": TOOL_NAME,
        "description": "Record a decision you made that the ticket or the user's instructions did not settle. \
    Call it before acting on the decision. See the server instructions for what counts.",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "required": ["title", "context", "decision", "why", "reversibility", "fit", "basis", "action", "scope", "undo"],
            "properties": {
                "title": {
                    "type": "string",
                    "description": "One verb-led line under 80 characters. Example: Store retry counts on each upload job."
                },
                "context": {
                    "type": "string",
                    "description": "What the reader needs to follow the decision with no prior context: the task, the part of the system involved (files, services, tables) and the constraint or gap that forced a choice. 1-3 sentences."
                },
                "decision": {
                    "type": "string",
                    "description": "What you chose to do, concretely. 1-2 sentences."
                },
                "why": {
                    "type": "string",
                    "description": "One short sentence naming the consequence. Example: A restart would otherwise reset the retry limit."
                },
                "alternatives": {
                    "type": "string",
                    "description": "Other options you considered and why you rejected each. Optional."
                },
                "fit": {
                    "type": "string", "enum": FITS.iter().map(|(key, _)| key).collect::<Vec<_>>(),
                    "description": "within_brief: implementation detail inside the requested scope. assumption: inferred an unstated requirement. beyond_brief: expands the requested work. conflict: contradicts an explicit instruction. Stop for permission when required."
                },
                "basis": {
                    "type": "string", "minLength": 1,
                    "description": "One sentence comparing what was requested with the specific choice left open or changed."
                },
                "action": {
                    "type": "string", "enum": ACTIONS.iter().map(|(key, _)| key).collect::<Vec<_>>(),
                    "description": "Most consequential planned operation. Classify a database update or install by its effect even if invoked via MCP. Ignore this logging call."
                },
                "scope": {
                    "type": "string", "minLength": 1,
                    "description": "Short target and scale, e.g. 3 Rust files, Linear issue LAB-123, local CLI, production upload_jobs table. Do not invent counts."
                },
                "undo": {
                    "type": "string", "minLength": 1,
                    "description": "Short concrete reversal step, e.g. Revert one commit, Restore backup, Read only, or Cannot recall sent email."
                },
                "reversibility": {
                    "type": "string",
                    "enum": ["easy", "moderate", "hard"],
                    "description": "How costly it is to undo: easy (a local edit), moderate (touches several files or other people's work), hard (data migration, published API, external side effect)."
                }
            }
        }
    })
}

fn git_branch(cwd: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!branch.is_empty()).then_some(branch)
}

/// Reads the calling agent's thread and checkout. T3 Code sets `T3CODE_THREAD_ID` on every
/// agent process, and stdio MCP servers inherit the agent's environment and working directory.
pub fn origin_from_env() -> Origin {
    let cwd = std::env::current_dir().ok();
    Origin {
        thread_id: std::env::var("T3CODE_THREAD_ID")
            .ok()
            .filter(|id| !id.is_empty()),
        branch: cwd.as_deref().and_then(git_branch),
        cwd: cwd.map(|path| path.display().to_string()),
    }
}

fn tool_text(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": false })
}

fn tool_error(text: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

struct RpcError {
    id: Value,
    code: i64,
    message: String,
}

impl RpcError {
    fn into_json(self) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": self.id,
            "error": { "code": self.code, "message": self.message },
        })
    }
}

pub struct McpServer {
    pub store: Store,
    pub origin: Origin,
}

impl McpServer {
    fn call_tool(&self, params: &Value) -> Value {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name != TOOL_NAME {
            return tool_error(&format!("Unknown tool {name}"));
        }
        let arguments = &params["arguments"];
        let report = match Assessment::deserialize(arguments) {
            Ok(report) => report,
            Err(error) => return tool_error(&format!("Invalid assessment: {error}")),
        };
        if !FITS.iter().any(|(key, _)| *key == report.fit)
            || !ACTIONS.iter().any(|(key, _)| *key == report.action)
            || [&report.basis, &report.scope, &report.undo]
                .iter()
                .any(|text| text.trim().is_empty())
        {
            return tool_error("Use a listed fit and action and supply basis, scope and undo.");
        }
        let input = match DecisionInput::deserialize(arguments) {
            Ok(input) => input,
            Err(error) => return tool_error(&format!("Invalid arguments: {error}")),
        };
        match self.store.record(
            NewDecision {
                input: &input,
                origin: &self.origin,
            },
            &report,
        ) {
            Ok(id) => tool_text(&format!("Recorded decision #{id}. Carry on.")),
            Err(error) => tool_error(&format!("Could not record decision: {error:#}")),
        }
    }

    /// Answers one JSON-RPC message. Returns `None` for notifications, which carry no id.
    pub fn handle_message(&self, message: &Value) -> Option<Value> {
        let id = message.get("id")?.clone();
        let method = message
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = &message["params"];

        let result = match method {
            "initialize" => {
                let version = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(FALLBACK_PROTOCOL_VERSION);
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
                    "instructions": INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": [tool_definition()] }),
            "tools/call" => self.call_tool(params),
            _ => {
                let message = format!("Method not found: {method}");
                return Some(
                    RpcError {
                        id,
                        code: METHOD_NOT_FOUND,
                        message,
                    }
                    .into_json(),
                );
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    pub fn serve_stdio(&self) -> Result<()> {
        let mut stdout = std::io::stdout().lock();
        for line in std::io::stdin().lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Value>(&line) {
                Ok(message) => self.handle_message(&message),
                Err(error) => Some(
                    RpcError {
                        id: Value::Null,
                        code: PARSE_ERROR,
                        message: format!("Parse error: {error}"),
                    }
                    .into_json(),
                ),
            };
            if let Some(response) = response {
                serde_json::to_writer(&mut stdout, &response)?;
                stdout.write_all(b"\n")?;
                stdout.flush()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_store;

    fn server() -> McpServer {
        McpServer {
            store: temp_store(),
            origin: Origin {
                thread_id: Some("thread-1".into()),
                cwd: None,
                branch: None,
            },
        }
    }

    fn call(arguments: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": TOOL_NAME, "arguments": arguments },
        })
    }

    #[test]
    fn initialize_echoes_protocol_version_and_sends_instructions() {
        let response = server()
            .handle_message(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": { "protocolVersion": "2025-03-26" },
            }))
            .unwrap();

        assert_eq!(response["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(response["result"]["instructions"], INSTRUCTIONS);
    }

    #[test]
    fn notifications_get_no_response() {
        let response = server()
            .handle_message(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));

        assert_eq!(response, None);
    }

    #[test]
    fn records_a_valid_decision_with_the_server_origin() {
        let server = server();
        let response = server
            .handle_message(&call(json!({
                "title": "t", "context": "c", "decision": "d", "why": "w", "reversibility": "easy",
                "fit": "assumption", "basis": "The ticket leaves the format open.",
                "action": "code_edit", "scope": "one file", "undo": "Revert the edit",
            })))
            .unwrap();

        assert_eq!(response["id"], 7);
        assert_eq!(response["result"]["isError"], false);
        let stored = server.store.list_after(0).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].origin, server.origin);
        let report = stored[0].assessment.as_ref().unwrap();
        assert_eq!(report.action, "code_edit");
        assert_eq!(report.fit, "assumption");
        assert_eq!(report.undo, "Revert the edit");
    }

    #[test]
    fn assessment_schema_and_server_reject_incomplete_or_unknown_classifications() {
        let server = server();
        let schema = tool_definition();
        let required = schema["inputSchema"]["required"].as_array().unwrap();
        let valid = json!({
            "title": "t", "context": "c", "decision": "d", "why": "w", "reversibility": "hard",
            "fit": "conflict", "basis": "Only reading was requested.",
            "action": "database_write", "scope": "jobs", "undo": "Restore snapshot",
        });
        for key in ["fit", "basis", "action", "scope", "undo"] {
            assert!(required.contains(&json!(key)));
            let mut invalid = valid.clone();
            invalid[key] = if matches!(key, "action" | "fit") {
                json!("invented")
            } else {
                json!(" ")
            };
            let response = server.handle_message(&call(invalid)).unwrap();
            assert_eq!(response["result"]["isError"], true);
        }
        assert_eq!(server.store.latest_id().unwrap(), 0);
    }

    #[test]
    fn rejects_a_decision_missing_required_fields() {
        let server = server();
        let response = server
            .handle_message(&call(json!({
                "title": "t",
                "fit": "within_brief", "basis": "Format unspecified.",
                "action": "code_edit", "scope": "one file", "undo": "Revert the edit",
            })))
            .unwrap();

        assert_eq!(response["result"]["isError"], true);
        assert!(server.store.list_after(0).unwrap().is_empty());
    }

    #[test]
    fn unknown_methods_return_method_not_found() {
        let response = server()
            .handle_message(&json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list" }))
            .unwrap();

        assert_eq!(response["error"]["code"], METHOD_NOT_FOUND);
    }
}
