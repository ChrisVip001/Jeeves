//! One model description for pickers, configuration, and request preparation.
//! The bundled data supplies offline defaults. Costs never determine reasoning levels.
use super::*;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

#[derive(Deserialize)]
struct Builtins {
    models: BTreeMap<String, Vec<String>>,
    efforts: Vec<String>,
    default_effort: String,
    pricing: Vec<ModelPricing>,
}

#[derive(Deserialize)]
pub(super) struct ModelPricing {
    matches: Vec<String>,
    pub context_window: u64,
    pub max_output: u64,
    pub input_per_m: f64,
    pub cached_per_m: f64,
    pub output_per_m: f64,
}

static BUILTINS: LazyLock<Builtins> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog.json")).expect("valid bundled model data")
});

pub(super) fn model_pricing(id: &str) -> Option<&'static ModelPricing> {
    let lower = id.to_ascii_lowercase();
    BUILTINS
        .pricing
        .iter()
        .find(|rule| rule.matches.iter().any(|part| lower.contains(part)))
}

pub(super) fn default_effort() -> String {
    BUILTINS.default_effort.clone()
}

impl ProviderKind {
    pub fn default_model(self) -> &'static str {
        &BUILTINS.models[self.as_str()][0]
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct CatalogModel {
    pub slug: String,
    pub display_name: String,
    pub efforts: Vec<String>,
    pub default: Option<String>,
    #[serde(default)]
    reported_efforts: bool,
}

#[derive(Deserialize, Serialize)]
pub struct ModelCatalog {
    pub(super) updated_at: u64,
    pub models: Vec<CatalogModel>,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 200
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:/".contains(&b))
}

impl CatalogModel {
    fn fallback(id: &str) -> Self {
        Self {
            slug: id.to_owned(),
            display_name: String::new(),
            efforts: BUILTINS.efforts.clone(),
            default: Some(default_effort()),
            reported_efforts: false,
        }
    }

    pub fn fit(&self, requested: &str) -> Option<&str> {
        self.efforts
            .iter()
            .find(|e| e.as_str() == requested)
            .map(String::as_str)
            .or(self.default.as_deref())
            .or_else(|| self.efforts.first().map(String::as_str))
    }

    pub(crate) fn metadata(&self) -> Value {
        let pricing = model_pricing(&self.slug);
        json!({
            "model": self.slug, "known": pricing.is_some(),
            "context_window": pricing.map_or(128_000,|p|p.context_window),
            "max_output_tokens": pricing.map_or(16_384,|p|p.max_output),
            "reasoning_efforts":self.efforts,"default_reasoning_effort":self.default,
            "pricing":pricing.map(|p|json!({
                "input_per_million":p.input_per_m, "cached_input_per_million":p.cached_per_m,
                "output_per_million":p.output_per_m
            }))
        })
    }
}

impl ModelCatalog {
    pub(super) fn parse(body: &Value, plan: bool) -> Result<Self, String> {
        let entries = body["models"]
            .as_array()
            .or_else(|| if plan { None } else { body["data"].as_array() })
            .ok_or("Missing model catalog")?;
        let mut models = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in entries {
            if (plan || entry.get("visibility").is_some()) && entry["visibility"] != "list" {
                continue;
            }
            let id = if plan {
                entry["slug"].as_str().filter(|s| valid_id(s))
            } else {
                ["id", "slug", "name"]
                    .iter()
                    .find_map(|k| entry[*k].as_str())
                    .or_else(|| entry.as_str())
                    .filter(|v| !v.is_empty() && v.len() <= 1000 && !v.contains(char::is_control))
            };
            let Some(id) = id else {
                if plan {
                    return Err("Invalid ChatGPT model ID".into());
                }
                continue;
            };
            if !seen.insert(id) {
                continue;
            }
            let mut model = CatalogModel::fallback(id);
            if let Some(name) = entry["display_name"]
                .as_str()
                .or_else(|| entry["name"].as_str())
                .filter(|s| !s.trim().is_empty() && s.len() <= 256 && *s != id)
            {
                model.display_name = name.to_owned();
            }
            // A missing API capability list uses the offline policy. An explicit
            // empty list means the service chooses the level; never invent one.
            let levels = entry
                .get("supported_reasoning_levels")
                .or_else(|| entry.get("reasoning_efforts"))
                .or_else(|| {
                    entry
                        .get("effort")
                        .and_then(|effort| effort.get("supported_levels"))
                });
            if plan || levels.is_some() {
                model.reported_efforts = levels.is_some();
                model.efforts.clear();
                if let Some(levels) = levels {
                    for level in levels.as_array().ok_or("Invalid reasoning level list")? {
                        let name = level["effort"]
                            .as_str()
                            .or_else(|| level.as_str())
                            .filter(|s| valid_id(s))
                            .ok_or("Invalid reasoning effort")?;
                        if !model.efforts.iter().any(|e| e == name) {
                            model.efforts.push(name.to_owned());
                        }
                    }
                }
                model.default = entry["default_reasoning_level"]
                    .as_str()
                    .or_else(|| entry["default_reasoning_effort"].as_str())
                    .or_else(|| entry["effort"]["default_level"].as_str())
                    .filter(|v| model.efforts.iter().any(|e| e == v))
                    .map(str::to_owned)
                    .or_else(|| model.efforts.first().cloned());
            }
            models.push(model);
        }
        if models.is_empty() {
            return Err("The service returned no visible models".into());
        }
        Ok(Self {
            updated_at: now_ms(),
            models,
        })
    }

    pub fn ids(&self) -> Vec<&str> {
        self.models.iter().map(|m| m.slug.as_str()).collect()
    }

    pub(crate) fn entry(&self, id: &str) -> CatalogModel {
        self.models
            .iter()
            .find(|m| m.slug == id)
            .cloned()
            .unwrap_or_else(|| CatalogModel::fallback(id))
    }

    pub fn discovered(&self) -> bool {
        self.updated_at != 0
    }

    /// The ID this catalog serves for a saved model name. Only a provider-discovered
    /// catalog is authoritative: built-ins and custom endpoints may accept IDs Jeeves
    /// does not know. A retired ID matches a current entry by display name, then falls
    /// back to the provider default so a stale setting cannot become an HTTP 400.
    pub(super) fn current_id(&self, requested: &str, default_model: &str) -> Option<String> {
        if !self.discovered() || self.models.iter().any(|model| model.slug == requested) {
            return None;
        }
        let wanted = comparable_model_name(requested);
        if !wanted.is_empty()
            && let Some(model) = self.models.iter().find(|model| {
                !model.display_name.is_empty()
                    && comparable_model_name(&model.display_name) == wanted
            })
        {
            return Some(model.slug.clone());
        }
        if self.models.iter().any(|model| model.slug == default_model) {
            return Some(default_model.to_owned());
        }
        self.models.first().map(|model| model.slug.clone())
    }
}

fn comparable_model_name(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

impl GeneralHost {
    pub fn default_efforts() -> &'static [String] {
        &BUILTINS.efforts
    }

    pub(super) fn provider_catalog_path(&self, config: &GeneralConfig) -> PathBuf {
        let scope = json!([
            config.provider,
            config.api_base,
            config.auth,
            config.api_key_env
        ]);
        let key = Sha256::digest(scope.to_string());
        self.general_dir().join(format!("models-{key:x}.json"))
    }

    pub fn model_catalog(&self, config: &GeneralConfig) -> ModelCatalog {
        let config = apply_gateway_route(config);
        if config.auth == "chatgpt" {
            if let Some(catalog) = self.plan_catalog(&config) {
                return catalog;
            }
        } else if let Ok(bytes) = std::fs::read(self.provider_catalog_path(&config))
            && let Ok(catalog) = serde_json::from_slice::<ModelCatalog>(&bytes)
            && !catalog.models.is_empty()
        {
            return catalog;
        }
        let mut models: Vec<_> = BUILTINS.models[config.provider.as_str()]
            .iter()
            .filter(|_| config.provider != ProviderKind::Chat)
            .map(|id| CatalogModel::fallback(id))
            .collect();
        if !config.model.trim().is_empty() && !models.iter().any(|m| m.slug == config.model) {
            models.insert(0, CatalogModel::fallback(&config.model));
        }
        ModelCatalog {
            updated_at: 0,
            models,
        }
    }

    /// The current provider ID for a saved model, if the connection's discovered
    /// catalog no longer serves it.
    pub(crate) fn current_model(&self, config: &GeneralConfig) -> Option<String> {
        let routed = apply_gateway_route(config);
        let catalog = self.model_catalog(&routed);
        let default_model = routed.provider.default_model();
        catalog.current_id(&config.model, default_model)
    }

    pub(crate) fn reconcile_model(&self, config: &mut GeneralConfig) -> bool {
        let Some(model) = self.current_model(config) else {
            return false;
        };
        config.model = model;
        true
    }

    /// Rewrite a saved global model that the provider no longer offers, so new
    /// conversations do not inherit a retired ID.
    pub(crate) fn repair_config_model(&self) {
        let mut config = self.config();
        if self.reconcile_model(&mut config) {
            let _ = self.configure(|saved| saved.model = config.model.clone());
        }
    }

    pub(crate) fn model_entry(&self, config: &GeneralConfig) -> CatalogModel {
        self.model_catalog(config).entry(&config.model)
    }

    pub fn model_efforts(&self, config: &GeneralConfig) -> Vec<String> {
        self.model_entry(config).efforts
    }

    pub fn model_selection(&self, config: &GeneralConfig) -> (Vec<String>, String) {
        let model = self.model_entry(config);
        let selected = model.fit(&config.reasoning).unwrap_or_default().to_owned();
        (model.efforts, selected)
    }

    pub(crate) fn reasoning(
        &self,
        config: &GeneralConfig,
        requested: &str,
    ) -> Result<Reasoning, String> {
        let catalog = self.model_catalog(config);
        let model = catalog.entry(&config.model);
        if !catalog.discovered()
            && !requested.is_empty()
            && !model.efforts.iter().any(|v| v == requested)
        {
            return Err(format!(
                "Unsupported reasoning effort {requested:?} for {}",
                config.model
            ));
        }
        // Compatible gateways often reject unknown fields. Only send the
        // optional Chat Completions parameter if this model advertised it.
        if config.provider.adapter() == Provider::Chat && !model.reported_efforts {
            return Ok(Reasoning::ModelDefault);
        }
        Ok(model
            .fit(requested)
            .map(|e| Reasoning::Custom(e.to_owned()))
            .unwrap_or(Reasoning::ModelDefault))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_defaults_are_selectable() {
        assert!(BUILTINS.efforts.contains(&default_effort()));
        for (provider, ids) in &BUILTINS.models {
            let kind = ProviderKind::parse(provider).unwrap();
            assert_eq!(kind.as_str(), provider);
            assert_eq!(Some(kind.default_model()), ids.first().map(String::as_str));
            assert!(ids.iter().all(|id| valid_id(id)));
        }
    }

    #[test]
    fn deepseek_models_endpoint_sets_current_ids_and_effort_levels() {
        let source = json!({"object":"list","data":[
            {"id":"deepseek-flash","object":"model","name":"DeepSeek-V4.1-Flash",
             "effort":{"supported_levels":["low","high","max"],"default_level":"high"}},
            {"id":"deepseek-v4-pro","object":"model","name":"DeepSeek-V4-Pro",
             "effort":{"supported_levels":["low","high","max"],"default_level":"high"}}
        ]});
        let catalog = ModelCatalog::parse(&source, false).unwrap();
        assert_eq!(catalog.ids(), ["deepseek-flash", "deepseek-v4-pro"]);
        let model = catalog.entry("deepseek-flash");
        assert_eq!(model.display_name, "DeepSeek-V4.1-Flash");
        assert_eq!(model.efforts, ["low", "high", "max"]);
        assert_eq!(model.default.as_deref(), Some("high"));
        assert!(model.reported_efforts);
    }

    #[test]
    fn api_levels_override_offline_defaults_independently_of_pricing() {
        let priced = ProviderKind::Gpt.default_model();
        let source = json!({"data":[
            {"id":priced,"reasoning_efforts":["swift","deliberate","swift"],"default_reasoning_effort":"deliberate"},
            {"name":"auto","reasoning_efforts":[],"default_reasoning_effort":"unused"},
            "future-model",
            {"slug":"custom","reasoning_efforts":["fast","faster"],"default_reasoning_effort":"invalid"}
        ]});
        let catalog = ModelCatalog::parse(&source, false).unwrap();
        assert_eq!(catalog.ids(), [priced, "auto", "future-model", "custom"]);
        let model = catalog.entry(priced);
        assert_eq!(
            model.metadata()["reasoning_efforts"],
            json!(["swift", "deliberate"])
        );
        assert_eq!(model.fit("medium"), Some("deliberate"));
        assert_eq!(catalog.entry("auto").fit("medium"), None);
        assert_eq!(catalog.entry("future-model").efforts, BUILTINS.efforts);
        assert_eq!(catalog.entry("custom").fit("medium"), Some("fast"));
    }

    fn deepseek_catalog() -> ModelCatalog {
        ModelCatalog::parse(
            &json!({"object":"list","data":[
                {"id":"deepseek-flash","object":"model","name":"DeepSeek-V4.1-Flash",
                 "effort":{"supported_levels":["low","high","max"],"default_level":"high"}},
                {"id":"deepseek-v4-pro","object":"model","name":"DeepSeek-V4-Pro",
                 "effort":{"supported_levels":["low","high","max"],"default_level":"high"}}
            ]}),
            false,
        )
        .unwrap()
    }

    #[test]
    fn retired_saved_model_ids_resolve_through_the_discovered_catalog() {
        let catalog = deepseek_catalog();
        assert_eq!(catalog.current_id("deepseek-flash", "deepseek-flash"), None);
        assert_eq!(
            catalog
                .current_id("deepseek-v4.1-flash", "deepseek-flash")
                .as_deref(),
            Some("deepseek-flash")
        );
        assert_eq!(
            catalog
                .current_id("deepseek-chat", "deepseek-flash")
                .as_deref(),
            Some("deepseek-flash")
        );
        assert_eq!(
            catalog
                .current_id("something-else", "not-listed")
                .as_deref(),
            Some("deepseek-flash")
        );
        let offline = ModelCatalog {
            updated_at: 0,
            models: catalog.models.clone(),
        };
        assert_eq!(
            offline.current_id("deepseek-v4.1-flash", "deepseek-flash"),
            None
        );
    }

    #[tokio::test]
    async fn opening_the_host_repairs_retired_models_for_new_and_saved_sessions() {
        let home = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let stale = GeneralConfig {
            provider: ProviderKind::DeepSeek,
            model: "deepseek-v4.1-flash".into(),
            api_key_env: Some("DEEPSEEK_API_KEY".into()),
            ..Default::default()
        };
        std::fs::create_dir_all(home.path().join("general")).unwrap();
        let config_path = home.path().join("general/config.json");
        std::fs::write(&config_path, serde_json::to_vec(&stale).unwrap()).unwrap();
        let first = GeneralHost::open(home.path()).unwrap();
        assert_eq!(first.config().model, "deepseek-v4.1-flash");
        state::write_value(
            &first.provider_catalog_path(&stale),
            &json!(deepseek_catalog()),
        )
        .unwrap();
        drop(first);

        let host = GeneralHost::open(home.path()).unwrap();
        assert_eq!(host.config().model, "deepseek-flash");
        let saved: GeneralConfig =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(saved.model, "deepseek-flash");
        let view = host.create_session(workspace.path(), None).await.unwrap();
        assert_eq!(view.meta.model, "deepseek-flash");
        let session = host.session_config(&view.meta.id).await.unwrap();
        assert_eq!(session.model, "deepseek-flash");

        let path = host.session_path(&view.meta.id).unwrap();
        let mut raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        raw["config"]["model"] = json!("deepseek-v4.1-flash");
        raw["meta"]["model"] = json!("deepseek-v4.1-flash");
        std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        drop(host);
        let reopened = GeneralHost::open(home.path()).unwrap();
        assert_eq!(
            reopened.session_config(&view.meta.id).await.unwrap().model,
            "deepseek-flash"
        );
        let (_, snapshot, _) = reopened.session_snapshot(&view.meta.id).await.unwrap();
        assert_eq!(snapshot.model, "deepseek-flash");
    }
}
