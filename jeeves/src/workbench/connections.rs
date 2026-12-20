//! Local credentials, account selection and provider model discovery.
use super::*;

impl GeneralHost {
    pub fn auth_path(&self) -> PathBuf {
        self.inner.general_dir.join("auth.json")
    }

    pub fn save_key(&self, env_name: &str, key: &str) -> io::Result<()> {
        if env_name.trim().is_empty() || key.trim().is_empty() {
            return Err(invalid("environment variable and API key must be nonempty"));
        }
        crate::host::auth::edit_auth(&self.auth_path(), "api_keys", |keys| {
            keys.insert(env_name.to_owned(), json!(key.trim()));
        })
    }

    pub fn remove_key(&self, env_name: &str) -> io::Result<bool> {
        crate::host::auth::edit_auth(&self.auth_path(), "api_keys", |keys| {
            keys.remove(env_name).is_some()
        })
    }

    pub fn saved_keys(&self) -> Vec<String> {
        crate::host::auth::read_auth(&self.auth_path())["api_keys"]
            .as_object()
            .map(|keys| keys.keys().cloned().collect())
            .unwrap_or_default()
    }

    fn api_key(&self, config: &GeneralConfig) -> Result<String, String> {
        let env_name = key_env(config);
        if let Ok(value) = std::env::var(&env_name)
            && !value.trim().is_empty()
        {
            return Ok(value);
        }
        let auth = crate::host::auth::checked_auth(&self.auth_path())
            .map_err(|e| format!("Cannot read auth.json: {e}"))?;
        auth["api_keys"][&env_name]
            .as_str()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                format!(
                    "No API key for {}. Set ${env_name} or run `jeeves login {}`.",
                    config.provider.as_str(),
                    config.provider.as_str()
                )
            })
    }

    /// Authorize an account without changing the selected connection.
    pub async fn authorize_connection(
        &self,
        service: &str,
        project: Option<&str>,
        new_account: bool,
        prompt: &(dyn Fn(&str, Option<&str>) + Send + Sync),
    ) -> Result<(), String> {
        let path = self.auth_path();
        match service {
            "chatgpt" => crate::host::auth::chatgpt_login(&path, 1455, true, prompt, new_account)
                .await
                .map(|_| ()),
            "copilot" => crate::host::auth::copilot_login(&path, prompt).await,
            "vertex" => crate::host::auth::verified_vertex_login(&path, project).await,
            _ => Err("Unknown sign-in service".to_owned()),
        }
    }

    /// A passive status read tries an expired credential once. Sending a new
    /// turn may retry a transient failure, and reauthorization replaces it.
    pub(crate) async fn refresh_chatgpt_status(&self) {
        let path = self.auth_path();
        if crate::host::auth::chatgpt_refresh_pending(&path) {
            let _guard = self.inner.chatgpt_refresh.lock().await;
            if crate::host::auth::chatgpt_refresh_pending(&path) {
                let _ = crate::host::auth::refresh_account(&path, "chatgpt").await;
            }
        }
    }

    pub fn account_ready(&self, service: &str) -> bool {
        crate::host::auth::account_ready(&self.auth_path(), service)
    }

    pub async fn login_chatgpt(
        &self,
        port: u16,
        no_browser: bool,
        prompt: &(dyn Fn(&str) + Send + Sync),
        new_account: bool,
    ) -> Result<String, String> {
        let email = crate::host::auth::chatgpt_login(
            &self.auth_path(),
            port,
            no_browser,
            &|url, _| {
                prompt(url);
                prompt("Waiting for the browser sign-in...");
            },
            new_account,
        )
        .await?;
        let _ = self.configure(|config| {
            config.provider = ProviderKind::Gpt;
            config.auth = "chatgpt".to_owned();
            config.api_key_env = None;
            config.api_base = None;
        });
        Ok(email)
    }

    pub async fn login_copilot(&self, prompt: &(dyn Fn(&str) + Send + Sync)) -> Result<(), String> {
        crate::host::auth::copilot_login(&self.auth_path(), &|url, code| {
            prompt(&format!(
                "Open {url} and enter code {}",
                code.unwrap_or_default()
            ));
        })
        .await?;
        let _ = self.configure(|config| {
            config.provider = ProviderKind::Chat;
            config.model = "gpt-4o".to_owned();
            config.auth = "copilot".to_owned();
            config.api_key_env = None;
            config.api_base = None;
        });
        Ok(())
    }

    pub fn login_vertex(&self, project: Option<&str>) -> Result<(String, String), String> {
        let (project, location) = crate::host::auth::login_vertex(&self.auth_path(), project)?;
        let _ = self.configure(|config| {
            config.provider = ProviderKind::Vertex;
            config.model = ProviderKind::Vertex.default_model().to_owned();
            config.auth = "google".to_owned();
            config.api_key_env = None;
            config.api_base = None;
        });
        Ok((project, location))
    }

    pub fn remove_account(&self, service: &str) -> Result<bool, String> {
        crate::host::auth::remove_account(&self.auth_path(), service)
    }

    pub fn account_summary(&self, service: &str) -> Option<String> {
        crate::host::auth::account_summary(&self.auth_path(), service)
    }

    pub fn accounts_overview(&self) -> Value {
        let path = self.auth_path();
        let mut services = Vec::new();
        for service in ["chatgpt", "copilot", "vertex"] {
            let active = crate::host::auth::account(&path, service);
            let pool = crate::host::auth::account_pool(&path, service);
            if active.is_none() && pool.is_empty() {
                continue;
            }
            let summarize = |value: &Value| {
                let id = ["email", "subject", "project", "id"]
                    .iter()
                    .find_map(|key| {
                        value[*key]
                            .as_str()
                            .filter(|text| !text.trim().is_empty())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "account".to_owned());
                json!({
                    "id": id,
                    "email": value["email"].as_str().unwrap_or(""),
                    "project": value["project"].as_str().unwrap_or(""),
                })
            };
            services.push(json!({
                "service": service,
                "active": active.as_ref().map(&summarize),
                "pool": pool.iter().map(&summarize).collect::<Vec<_>>(),
            }));
        }
        json!({"items": services})
    }

    pub fn switch_account(&self, service: &str, id: &str) -> Result<bool, String> {
        let switched = crate::host::auth::switch_account(&self.auth_path(), service, id)?;
        if switched {
            match service {
                "chatgpt" => {
                    let _ = self.configure(|config| {
                        config.provider = ProviderKind::Gpt;
                        config.auth = "chatgpt".to_owned();
                        config.api_key_env = None;
                        config.api_base = None;
                    });
                }
                "copilot" => {
                    let _ = self.configure(|config| {
                        config.provider = ProviderKind::Chat;
                        config.model = "gpt-4o".to_owned();
                        config.auth = "copilot".to_owned();
                        config.api_key_env = None;
                        config.api_base = None;
                    });
                }
                "vertex" => {
                    let _ = self.configure(|config| {
                        config.provider = ProviderKind::Vertex;
                        config.auth = "google".to_owned();
                        config.api_key_env = None;
                        config.api_base = None;
                    });
                }
                _ => {}
            }
        }
        Ok(switched)
    }

    pub fn remove_pool_account(&self, service: &str, id: &str) -> Result<bool, String> {
        crate::host::auth::remove_pool_account(&self.auth_path(), service, id)
    }

    pub(crate) async fn resolve_credentials(
        &self,
        config: &GeneralConfig,
    ) -> Result<(String, Vec<(String, String)>, Option<String>), String> {
        if let Some(problem) = self.config_problem() {
            return Err(problem);
        }
        match config.auth.as_str() {
            "none" => Ok((String::new(), Vec::new(), None)),
            "chatgpt" => {
                if config.provider != ProviderKind::Gpt
                    || config.api_base.as_ref().is_some_and(|s| !s.is_empty())
                {
                    return Err(
                        "ChatGPT sign-in requires the built-in Responses endpoint.".to_owned()
                    );
                }
                let _guard = self.inner.chatgpt_refresh.lock().await;
                let token = crate::host::auth::refresh_account(&self.auth_path(), "chatgpt")
                    .await?
                    .ok_or_else(|| {
                        "ChatGPT is not signed in. Run `jeeves login chatgpt`.".to_owned()
                    })?;
                Ok((token, Vec::new(), None))
            }
            "copilot" => {
                let token = crate::host::auth::refresh_account(&self.auth_path(), "copilot")
                    .await?
                    .ok_or_else(|| {
                        "Copilot is not signed in. Run `jeeves login copilot`.".to_owned()
                    })?;
                let account =
                    crate::host::auth::account(&self.auth_path(), "copilot").unwrap_or_default();
                let base = account["api_base"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| std::env::var("JEEVES_COPILOT_BASE").ok())
                    .unwrap_or_else(|| "https://api.githubcopilot.com".to_owned());
                Ok((
                    token,
                    vec![
                        ("Editor-Version".to_owned(), "vscode/1.96.0".to_owned()),
                        (
                            "Copilot-Integration-Id".to_owned(),
                            "vscode-chat".to_owned(),
                        ),
                    ],
                    Some(base),
                ))
            }
            "google" => {
                let (token, project, location) =
                    crate::host::auth::vertex_token(&self.auth_path()).await?;
                let base = crate::host::auth::vertex_endpoint(
                    &project,
                    &location,
                    config.api_base.as_deref(),
                )?;
                Ok((token, Vec::new(), Some(base)))
            }
            _ => {
                let key = self.api_key(config)?;
                Ok((key, Vec::new(), None))
            }
        }
    }

    /// Query the configured provider's model list endpoint and cache it in
    /// `$JEEVES_HOME/general/models.json`.
    pub async fn discover_models(&self) -> Result<Vec<String>, String> {
        let config = self.config();
        if matches!(config.provider, ProviderKind::Vertex) {
            return Err("Vertex model discovery requires an explicit endpoint".to_owned());
        }
        let config = apply_gateway_route(&config);
        let (key, extra_headers, auth_base) = self.resolve_credentials(&config).await?;
        let base = auth_base
            .or_else(|| config.api_base.clone())
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| match config.provider {
                ProviderKind::Gpt => "https://api.openai.com/v1".to_owned(),
                ProviderKind::DeepSeek => "https://api.deepseek.com".to_owned(),
                ProviderKind::Anthropic => "https://api.anthropic.com/v1".to_owned(),
                ProviderKind::Chat => String::new(),
                ProviderKind::Vertex => String::new(),
            });
        if base.is_empty() {
            return Err("This provider needs an API base before syncing models.".to_owned());
        }
        let url = format!("{}/models", base.trim_end_matches('/'));
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| "could not build HTTP client".to_owned())?;
        let mut request = client.get(&url);
        if !key.is_empty() && config.provider == ProviderKind::Anthropic {
            request = request
                .header("x-api-key", &key)
                .header("anthropic-version", "2023-06-01");
        } else if !key.is_empty() {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        for (name, value) in extra_headers {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|_| "model discovery connection failed".to_owned())?;
        if !response.status().is_success() {
            return Err(format!(
                "model discovery returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let data: Value = response
            .json()
            .await
            .map_err(|_| "invalid model discovery response".to_owned())?;
        let mut models: Vec<String> = data["data"]
            .as_array()
            .or_else(|| data["models"].as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        item["id"]
                            .as_str()
                            .or_else(|| item["name"].as_str())
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .unwrap_or_default();
        models.sort();
        models.dedup();
        let cache = json!({
            "provider": config.provider.as_str(),
            "base": base,
            "updated_at": now_ms(),
            "models": models,
        });
        let _ = std::fs::write(
            self.inner.general_dir.join("models.json"),
            serde_json::to_vec_pretty(&cache).unwrap_or_default(),
        );
        Ok(models)
    }

    pub fn model_metadata(model: &str) -> Value {
        match model_pricing(model) {
            Some(pricing) => json!({
                "model": model,
                "known": true,
                "context_window": pricing.context_window,
                "max_output_tokens": pricing.max_output,
                "reasoning_efforts": pricing.efforts.split(' ').collect::<Vec<_>>(),
                "pricing": {
                    "input_per_million": pricing.input_per_m,
                    "cached_input_per_million": pricing.cached_per_m,
                    "output_per_million": pricing.output_per_m,
                },
            }),
            None => json!({
                "model": model,
                "known": false,
                "context_window": 128_000,
                "max_output_tokens": 16_384,
                "reasoning_efforts": ["low", "medium", "high"],
                "pricing": Value::Null,
            }),
        }
    }

    pub fn known_models(provider: ProviderKind) -> &'static [&'static str] {
        match provider {
            ProviderKind::DeepSeek => &[
                "deepseek-chat",
                "deepseek-reasoner",
                "deepseek-v4.1-flash",
                "deepseek-v4-pro",
            ],
            ProviderKind::Gpt => &[
                "gpt-6.2-sol",
                "gpt-6.2-astra",
                "gpt-6.1-sol",
                "gpt-6.1-terra",
            ],
            ProviderKind::Anthropic => &[
                "claude-sonnet-4-6",
                "claude-opus-5-5",
                "claude-haiku-5-5",
                "claude-fable-5",
            ],
            ProviderKind::Chat => &[],
            ProviderKind::Vertex => &["gemini-2.5-pro", "gemini-2.5-flash", "gemini-2.0-flash"],
        }
    }
}
