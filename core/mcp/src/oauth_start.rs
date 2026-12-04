//! Resolve a human-facing OAuth start request to a configured connector target.

use std::path::{Path, PathBuf};

pub enum Target {
    Connector(Box<dyn jeeves_connectors::authorizer::SignIn>),
    Mcp {
        home: PathBuf,
        name: String,
        url: String,
    },
}

impl Target {
    /// Whether a successful sign-in changes what the MCP connections can see.
    pub fn refreshes_mcp(&self) -> bool {
        matches!(self, Self::Mcp { .. })
    }

    /// Run this target's browser authorization. `ready` receives the HTTPS authorization URL
    /// once the provider has prepared it. Returns whether credentials were stored.
    pub async fn sign_in(self, home: &Path, ready: &(dyn Fn(&str) + Send + Sync)) -> bool {
        match self {
            Self::Connector(sign_in) => sign_in.run(home, ready).await,
            Self::Mcp { home, name, url } => {
                let Ok(client) = reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(15))
                    .build()
                else {
                    return false;
                };
                crate::oauth::sign_in(&client, &home, &name, &url, ready)
                    .await
                    .is_ok()
            }
        }
    }
}

pub fn https_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
    })
}

pub fn target(
    home: &Path,
    id: &str,
    config_paths: impl IntoIterator<Item = PathBuf>,
) -> Result<Target, String> {
    if let Some(connector) = id.strip_prefix("connector:") {
        let declared =
            crate::manifest::builtin_auth(connector) == Some(jeeves_protocol::ConnectorAuth::Oauth);
        let authorizer = jeeves_connectors::authorizer::authorizer(connector)
            .filter(|_| declared)
            .ok_or("this connector does not support OAuth initiation")?;
        return authorizer.prepare(home).map(Target::Connector);
    }
    let name = id
        .strip_prefix("mcp:")
        .filter(|s| !s.is_empty())
        .ok_or("this connector does not support OAuth initiation")?;
    let inventory = crate::config::Inventory::read(&config_paths.into_iter().collect::<Vec<_>>());
    for entry in &inventory.servers {
        let spec = &entry.spec;
        if spec.name == name {
            let url = spec
                .url
                .clone()
                .filter(|u| https_url(u))
                .ok_or("MCP OAuth requires an HTTPS service URL")?;
            if !spec.oauth.unwrap_or(false) {
                return Err("OAuth is not enabled for this MCP server".into());
            }
            return Ok(Target::Mcp {
                home: entry.root().to_owned(),
                name: name.to_string(),
                url,
            });
        }
    }
    if let Some((_, error)) = inventory.diagnostics.into_iter().next() {
        return Err(error);
    }
    Err("no configured OAuth connector with that id".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_configured_oauth_targets_are_supported() {
        let home = tempfile::tempdir().unwrap();
        assert!(target(home.path(), "connector:email", []).is_err());
        assert!(target(home.path(), "mcp:missing", []).is_err());
        std::fs::write(home.path().join("mcp.json"),r#"{"servers":[{"name":"x","url":"https://example.test/mcp","oauth":true},{"name":"y","url":"https://example.test/mcp"}]}"#).unwrap();
        let paths = [home.path().join("mcp.json")];
        assert!(matches!(
            target(home.path(), "mcp:x", paths.clone()),
            Ok(Target::Mcp { .. })
        ));
        assert!(target(home.path(), "mcp:y", paths).is_err());
        assert!(!https_url("https://name:secret@example.test/"));
    }

    #[test]
    fn every_native_connector_declaring_oauth_has_an_authorizer() {
        for entry in crate::manifest::catalog().entries.iter().filter(|e| {
            e.setup == jeeves_protocol::ConnectorSetup::Builtin
                && e.manifest.auth == Some(jeeves_protocol::ConnectorAuth::Oauth)
        }) {
            assert!(
                jeeves_connectors::authorizer::authorizer(&entry.id).is_some(),
                "{} declares auth: oauth but has no registered Authorizer",
                entry.id
            );
        }
    }

    #[test]
    fn a_connector_without_oauth_is_refused_before_any_configuration_is_read() {
        let home = tempfile::tempdir().unwrap();
        for id in ["connector:unknown", "connector:notion"] {
            assert!(
                matches!(target(home.path(), id, []), Err(e) if e.contains("does not support"))
            );
        }
    }

    #[test]
    fn mail_and_calendar_need_their_oauth_app_configured_first() {
        let home = tempfile::tempdir().unwrap();
        for id in ["connector:email", "connector:calendar"] {
            assert!(
                matches!(target(home.path(), id, []), Err(e) if e.contains("configure the OAuth app"))
            );
        }
    }
}
