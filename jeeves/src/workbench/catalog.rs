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

/// Retired provider model IDs that still exist in saved settings. The provider
/// only serves the current names, so requests use the replacement.
pub(super) fn canonical_model(provider: ProviderKind, model: &str) -> String {
    if provider != ProviderKind::DeepSeek {
        return model.to_owned();
    }
    match model.trim().to_ascii_lowercase().as_str() {
        "deepseek-chat"
        | "deepseek-v4.1-flash"
        | "deepseek-v4-flash"
        | "deepseek-v4-flash-vision-exp" => "deepseek-flash".to_owned(),
        "deepseek-reasoner" => "deepseek-v4-pro".to_owned(),
        _ => model.to_owned(),
    }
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
                .filter(|s| !s.trim().is_empty() && s.len() <= 256)
            {
                model.display_name = name.to_owned();
            }
            // A missing API capability list uses the offline policy. An explicit
            // empty list means the service chooses the level; never invent one.
            let levels = entry
                .get("supported_reasoning_levels")
                .or_else(|| entry.get("reasoning_efforts"));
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
    fn retired_deepseek_models_map_to_current_wire_names() {
        for model in [
            "deepseek-chat",
            "deepseek-v4.1-flash",
            "deepseek-v4-flash",
            "deepseek-v4-flash-vision-exp",
        ] {
            assert_eq!(
                canonical_model(ProviderKind::DeepSeek, model),
                "deepseek-flash"
            );
        }
        assert_eq!(
            canonical_model(ProviderKind::DeepSeek, "deepseek-reasoner"),
            "deepseek-v4-pro"
        );
        assert_eq!(
            canonical_model(ProviderKind::DeepSeek, "custom-deepseek"),
            "custom-deepseek"
        );
        assert_eq!(
            canonical_model(ProviderKind::Gpt, "deepseek-flash"),
            "deepseek-flash"
        );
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
}
