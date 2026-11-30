//! Resolve a human-facing OAuth start request to a configured connector target.

use jeeves_connector::config::FeishuConfig;
use std::path::{Path, PathBuf};

pub enum Target {
    Feishu(FeishuConfig),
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
            Self::Feishu(config) => jeeves_connector::feishu_oauth::login_with(&config, home, ready)
                .await
                .is_ok(),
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
        let oauth = crate::manifest::builtin_auth(connector)
            == Some(jeeves_protocol::ConnectorAuth::Oauth);
        if !oauth {
            return Err("this connector does not support OAuth initiation".into());
        }
    }
    if id == "connector:feishu" {
        let f = jeeves_connector::config::load(home)
            .map_err(|_| "invalid connector configuration")?
            .feishu
            .ok_or("Feishu is not configured")?;
        if f.identity() != Ok("user") || !https_url(&f.base_url) {
            return Err("configure Feishu as a user with an HTTPS service URL first".into());
        }
        return Ok(Target::Feishu(f));
    }
    let name = id
        .strip_prefix("mcp:")
        .filter(|s| !s.is_empty())
        .ok_or("this connector does not support OAuth initiation")?;
    for path in config_paths {
        if !path.exists() {
            continue;
        }
        let config = crate::config::Config::read(&path).map_err(|_| "invalid MCP configuration")?;
        if let Some(spec) = config.servers.into_iter().find(|s| s.name == name) {
            let url = spec
                .url
                .filter(|u| https_url(u))
                .ok_or("MCP OAuth requires an HTTPS service URL")?;
            if !spec.oauth.unwrap_or(false) {
                return Err("OAuth is not enabled for this MCP server".into());
            }
            return Ok(Target::Mcp {
                home: path.parent().unwrap_or(home).to_path_buf(),
                name: name.to_string(),
                url,
            });
        }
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
}
