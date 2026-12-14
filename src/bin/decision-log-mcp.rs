use decision_log::mcp::{McpServer, origin_from_env};
use decision_log::store::{Store, default_db_path};

fn main() -> anyhow::Result<()> {
    let server = McpServer {
        store: Store::open(&default_db_path())?,
        origin: origin_from_env(),
    };
    server.serve_stdio()
}
