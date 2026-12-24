//! crosstrees-mcp — stdio MCP server entry point.
//!
//! Point an MCP client (editor, CLI agent) at this binary; it speaks
//! newline-delimited JSON-RPC on stdin/stdout and answers read-only queries
//! about the local Crosstrees store.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        // Diagnostics go to stderr; stdout is the protocol channel.
        eprintln!("crosstrees-mcp: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let store_path = store_path();
    let store = crosstrees_store::Store::open(&store_path)
        .await
        .map_err(|e| format!("open store {}: {e}", store_path.display()))?;
    crosstrees_mcp::serve(store).await
}

/// Where the app's store lives: `$CROSSTREES_HOME/crosstrees.db`, defaulting
/// to `./.crosstrees` — the same convention the desktop shell uses.
fn store_path() -> PathBuf {
    let home = std::env::var("CROSSTREES_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(".crosstrees"));
    let home = if home.is_absolute() {
        home
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(home)
    };
    home.join("crosstrees.db")
}
