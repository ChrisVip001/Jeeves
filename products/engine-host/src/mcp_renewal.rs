//! Idle, resident credential maintenance. No turn or business tool is dispatched here.
use jeeves_mcp::{config::Inventory, oauth::TokenStore, renewal::refresh};
use std::{collections::HashMap, time::Duration};

pub async fn run(server: crate::Server) {
    let home = server.home();
    let mut failures = HashMap::new();
    loop {
        let inventory = Inventory::for_home(&home);
        let mut current: HashMap<_, _> = inventory
            .diagnostics
            .into_iter()
            .map(|(path, error)| (path.display().to_string(), error))
            .collect();
        for entry in inventory.servers {
            let spec = &entry.spec;
            if spec.oauth != Some(true) || spec.command.is_some() {
                continue;
            }
            let Some(url) = &spec.url else { continue };
            let store = TokenStore::new(entry.root(), &spec.name);
            match refresh(&store, url, true).await {
                Ok(true) => {
                    eprintln!("(jeeves) OAuth renewed for {}", spec.name);
                    server.host.capabilities.invalidate();
                    if !server.host.mcp.servers().contains(&spec.name) {
                        server.host.mcp.invalidate();
                    }
                }
                Err(error) => {
                    current.insert(spec.name.clone(), error);
                }
                Ok(false) => {}
            }
        }
        for (name, error) in &current {
            if failures.get(name) != Some(error) {
                eprintln!("(jeeves) MCP {name}: {error}");
                server.host.capabilities.invalidate();
            }
        }
        failures = current;
        tokio::time::sleep(Duration::from_secs(15)).await;
    }
}
