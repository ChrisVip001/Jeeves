//! ChatGPT plan discovery. Persist only picker fields, never server prompts or credentials.
use super::*;
use sha2::{Digest, Sha256};
use std::time::Duration;

const CATALOG_TTL: u64 = 15 * 60 * 1000;
const MAX_BYTES: usize = 16 * 1024 * 1024;

impl ModelCatalog {
    pub fn fresh(&self) -> bool {
        now_ms()
            .checked_sub(self.updated_at)
            .is_some_and(|age| age < CATALOG_TTL)
    }
}

impl GeneralHost {
    pub(crate) fn plan_scope(&self, config: &GeneralConfig) -> Option<String> {
        if config.auth != "chatgpt" || config.provider != ProviderKind::Gpt {
            return None;
        }
        let a = crate::host::auth::account(&self.auth_path(), "chatgpt")?;
        let subject = a["subject"].as_str().filter(|s| !s.is_empty())?;
        let client = a["client_id"].as_str().filter(|s| !s.is_empty())?;
        let identity = json!([a["issuer"], a["resource"], client, subject]);
        Some(format!("{:x}", Sha256::digest(identity.to_string())))
    }

    fn plan_path(&self, scope: &str) -> PathBuf {
        self.general_dir()
            .join(format!("chatgpt-models-{scope}.json"))
    }

    pub(crate) fn plan_catalog(&self, config: &GeneralConfig) -> Option<ModelCatalog> {
        let scope = self.plan_scope(config)?;
        let catalog: ModelCatalog =
            serde_json::from_slice(&std::fs::read(self.plan_path(&scope)).ok()?).ok()?;
        (!catalog.models.is_empty()).then_some(catalog)
    }

    pub(crate) async fn sync_plan(
        &self,
        config: &GeneralConfig,
        force: bool,
    ) -> Result<ModelCatalog, String> {
        let scope = self
            .plan_scope(config)
            .ok_or("Sign in with ChatGPT to list models")?;
        let mut previous = self.inner.plan_sync.lock().await;
        if !force {
            if let Some(catalog) = self.plan_catalog(config).filter(ModelCatalog::fresh) {
                return Ok(catalog);
            }
            if let Some((key, at, error)) = &*previous
                && key == &scope
                && now_ms().saturating_sub(*at) < 60_000
            {
                return Err(error.clone());
            }
        }
        let result = self.fetch_plan(config, &scope).await;
        *previous = result.as_ref().err().map(|e| (scope, now_ms(), e.clone()));
        result
    }

    async fn fetch_plan(
        &self,
        config: &GeneralConfig,
        scope: &str,
    ) -> Result<ModelCatalog, String> {
        let (token, _, _) = self.resolve_credentials(config).await?;
        if self.plan_scope(config).as_deref() != Some(scope) {
            return Err("ChatGPT account changed".into());
        }
        let url = crate::host::auth::models_url(&self.auth_path(), &token)?;
        let client = reqwest::Client::builder()
            .http1_only()
            .gzip(true)
            .user_agent(concat!("Jeeves/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(75))
            .build()
            .map_err(|_| "Could not build ChatGPT catalog client")?;
        let mut response = client
            .get(url)
            .bearer_auth(token)
            .header("Accept", "application/json")
            .header("Accept-Encoding", "gzip")
            .send()
            .await
            .map_err(|_| "ChatGPT catalog connection failed")?;
        if !response.status().is_success() {
            return Err(format!(
                "ChatGPT model catalog returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| {
            if e.is_timeout() {
                "ChatGPT model catalog timed out"
            } else {
                "ChatGPT catalog download interrupted"
            }
        })? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err("ChatGPT model catalog is too large".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let catalog = ModelCatalog::parse(
            &serde_json::from_slice(&bytes).map_err(|_| "Invalid ChatGPT model catalog")?,
            true,
        )?;
        if self.plan_scope(config).as_deref() != Some(scope) {
            return Err("ChatGPT account changed".into());
        }
        state::write_value(&self.plan_path(scope), &json!(catalog))?;
        self.repair_config_model();
        Ok(catalog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_picker_metadata_is_cached_in_server_order() {
        let source = json!({"models":[
            {"visibility":"hidden","slug":"hidden"},
            {"visibility":"list","slug":"new-model","display_name":"New Model",
             "supported_reasoning_levels":[{"effort":"ultra","description":"ignored"},{"effort":"persistent"},"ultra"],
             "default_reasoning_level":"persistent","base_instructions":"ignored"},
            {"visibility":"list","slug":"new-model"},
            {"visibility":"list","slug":"auto"}
        ]});
        let catalog = ModelCatalog::parse(&source, true).unwrap();
        assert!(catalog.fresh());
        assert_eq!(catalog.models.len(), 2);
        let first = &catalog.models[0];
        assert_eq!(first.slug, "new-model");
        assert_eq!(first.efforts, ["ultra", "persistent"]);
        assert_eq!(first.fit("medium"), Some("persistent"));
        assert_eq!(first.fit("ultra"), Some("ultra"));
        assert_eq!(catalog.models[1].fit("high"), None);
        assert!(!json!(catalog).to_string().contains("ignored"));
        for bad in [
            json!({"data":[{"id":"api-only"}]}),
            json!({"models":[]}),
            json!({"models":[{"visibility":"list","slug":"bad\nid"}]}),
        ] {
            assert!(ModelCatalog::parse(&bad, true).is_err());
        }
    }

    #[test]
    fn plan_cache_follows_the_account_and_registration_not_access_tokens() {
        let temp = tempfile::tempdir().unwrap();
        let host = GeneralHost::open(temp.path()).unwrap();
        let config = GeneralConfig {
            auth: "chatgpt".into(),
            model: "fixture".into(),
            ..Default::default()
        };
        let set = |subject: &str, client: &str, token: &str| {
            crate::host::auth::save_account(
                &host.auth_path(),
                "chatgpt",
                json!({
                    "client_id":client,"subject":subject,"access_token":token
                }),
            )
            .unwrap()
        };
        set("one", "first", "old");
        let scope = host.plan_scope(&config).unwrap();
        let catalog=ModelCatalog::parse(&json!({"models":[
            {"slug":"fixture","visibility":"list","supported_reasoning_levels":["future","ultra"],"default_reasoning_level":"ultra"}
        ]}),true).unwrap();
        state::write_value(&host.plan_path(&scope), &json!(catalog)).unwrap();
        set("one", "first", "renewed");
        assert_eq!(host.model_efforts(&config), ["future", "ultra"]);
        assert_eq!(
            host.reasoning(&config, "future").unwrap(),
            Reasoning::Custom("future".into())
        );
        assert_eq!(host.model_selection(&config).1, "ultra");
        assert!(host.plan_catalog(&GeneralConfig::default()).is_none());
        set("one", "second", "other");
        assert!(host.plan_catalog(&config).is_none());
        set("two", "first", "other");
        assert!(host.plan_catalog(&config).is_none());
    }
}
