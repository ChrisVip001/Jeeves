//! Built-in service login presets shared by CLI, TUI and web connection flows.
//! The CLI is a thin transport channel; provider defaults belong to the product.
use super::ProviderKind;

/// Loopback bases for bundled local model servers, shared by CLI and web presets.
pub(super) const OLLAMA_BASE: &str = "http://127.0.0.1:11434/v1";
pub(super) const LMSTUDIO_BASE: &str = "http://127.0.0.1:1234/v1";

pub fn local_service_base(name: &str) -> Option<&'static str> {
    match name {
        "ollama" => Some(OLLAMA_BASE),
        "lmstudio" => Some(LMSTUDIO_BASE),
        _ => None,
    }
}

/// Built-in provider preset used by CLI, TUI and login flows.
/// Returns `(provider, key_env, default_model, optional_api_base_template)`.
pub fn service_login_spec(
    name: &str,
) -> Option<(
    ProviderKind,
    &'static str,
    &'static str,
    Option<&'static str>,
)> {
    Some(match name {
        "openai" | "gpt" | "openai-responses" | "deepseek" | "anthropic" | "claude" => {
            let provider = ProviderKind::parse(name)?;
            (
                provider,
                provider.default_key_env(),
                provider.default_model(),
                None,
            )
        }
        "openrouter" => (
            ProviderKind::Chat,
            "OPENROUTER_API_KEY",
            "openai/gpt-4o-mini",
            Some("https://openrouter.ai/api/v1"),
        ),
        "ollama" => (
            ProviderKind::Chat,
            "OLLAMA_API_KEY",
            "llama3.1",
            local_service_base("ollama"),
        ),
        "openai-chat" | "chat" | "compatible" => (ProviderKind::Chat, "OPENAI_API_KEY", "", None),
        "gemini" => (
            ProviderKind::Chat,
            "GEMINI_API_KEY",
            "gemini-2.5-pro",
            Some("https://generativelanguage.googleapis.com/v1beta/openai"),
        ),
        "xai" | "grok" => (
            ProviderKind::Chat,
            "XAI_API_KEY",
            "grok-4",
            Some("https://api.x.ai/v1"),
        ),
        "groq" => (
            ProviderKind::Chat,
            "GROQ_API_KEY",
            "llama-3.3-70b-versatile",
            Some("https://api.groq.com/openai/v1"),
        ),
        "mistral" => (
            ProviderKind::Chat,
            "MISTRAL_API_KEY",
            "mistral-large-latest",
            Some("https://api.mistral.ai/v1"),
        ),
        "aimlapi" => (
            ProviderKind::Chat,
            "AIMLAPI_API_KEY",
            "anthropic/claude-opus-5-5",
            Some("https://api.aimlapi.com/v1"),
        ),
        "kimi" => (
            ProviderKind::Chat,
            "MOONSHOT_API_KEY",
            "kimi-k3.1-pro",
            Some("https://api.moonshot.ai/v1"),
        ),
        "kimi-cn" => (
            ProviderKind::Chat,
            "MOONSHOT_API_KEY",
            "kimi-k3.1-pro",
            Some("https://api.moonshot.cn/v1"),
        ),
        "qwen" => (
            ProviderKind::Chat,
            "DASHSCOPE_API_KEY",
            "qwen3.8-max",
            Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"),
        ),
        "qwen-cn" => (
            ProviderKind::Chat,
            "DASHSCOPE_API_KEY",
            "qwen3.8-max",
            Some("https://dashscope.aliyuncs.com/compatible-mode/v1"),
        ),
        "zai" => (
            ProviderKind::Chat,
            "ZAI_API_KEY",
            "glm-5.3",
            Some("https://api.z.ai/api/paas/v4"),
        ),
        "zhipu" => (
            ProviderKind::Chat,
            "ZHIPU_API_KEY",
            "glm-5.3",
            Some("https://open.bigmodel.cn/api/paas/v4"),
        ),
        "minimax" => (
            ProviderKind::Chat,
            "MINIMAX_API_KEY",
            "MiniMax-M3",
            Some("https://api.minimax.io/v1"),
        ),
        "minimax-cn" => (
            ProviderKind::Chat,
            "MINIMAX_API_KEY",
            "MiniMax-M3",
            Some("https://api.minimax.cn/v1"),
        ),
        "azure" => (
            ProviderKind::Gpt,
            "AZURE_OPENAI_API_KEY",
            ProviderKind::Gpt.default_model(),
            Some("https://{resource}.openai.azure.com/openai/v1"),
        ),
        "azure-claude" => (
            ProviderKind::Anthropic,
            "ANTHROPIC_FOUNDRY_API_KEY",
            "claude-opus-5-5",
            Some("https://{resource}.services.ai.azure.com/anthropic/v1"),
        ),
        "bedrock" => (
            ProviderKind::Anthropic,
            "AWS_BEARER_TOKEN_BEDROCK",
            "global.anthropic.claude-opus-5-5",
            Some("https://bedrock-runtime.{region}.amazonaws.com/anthropic/v1"),
        ),
        "bedrock-openai" => (
            ProviderKind::Chat,
            "AWS_BEARER_TOKEN_BEDROCK",
            "openai.gpt-oss-120b-1:0",
            Some("https://bedrock-runtime.{region}.amazonaws.com/openai/v1"),
        ),
        "together" => (
            ProviderKind::Chat,
            "TOGETHER_API_KEY",
            "meta-llama/Llama-3.3-70B-Instruct-Turbo",
            Some("https://api.together.xyz/v1"),
        ),
        "fireworks" => (
            ProviderKind::Chat,
            "FIREWORKS_API_KEY",
            "accounts/fireworks/models/llama-v3p3-70b-instruct",
            Some("https://api.fireworks.ai/inference/v1"),
        ),
        "cerebras" => (
            ProviderKind::Chat,
            "CEREBRAS_API_KEY",
            "llama-3.3-70b",
            Some("https://api.cerebras.ai/v1"),
        ),
        "deepinfra" => (
            ProviderKind::Chat,
            "DEEPINFRA_API_KEY",
            "meta-llama/Llama-3.3-70B-Instruct",
            Some("https://api.deepinfra.com/v1/openai"),
        ),
        "perplexity" => (
            ProviderKind::Chat,
            "PERPLEXITY_API_KEY",
            "sonar-pro",
            Some("https://api.perplexity.ai"),
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_share_one_spec() {
        for aliases in [
            &["openai", "gpt", "openai-responses"][..],
            &["anthropic", "claude"][..],
            &["xai", "grok"][..],
            &["openai-chat", "chat", "compatible"][..],
        ] {
            let first = service_login_spec(aliases[0]).unwrap();
            for alias in aliases.iter().skip(1) {
                assert_eq!(service_login_spec(alias).unwrap(), first, "alias {alias}");
            }
        }
        assert!(service_login_spec("unknown-service").is_none());
    }

    #[test]
    fn local_service_bases_are_shared_by_login_and_connection_presets() {
        assert_eq!(
            local_service_base("ollama"),
            service_login_spec("ollama").unwrap().3
        );
        assert_eq!(
            local_service_base("ollama").unwrap(),
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            local_service_base("lmstudio").unwrap(),
            "http://127.0.0.1:1234/v1"
        );
        assert!(local_service_base("unknown").is_none());
    }

    #[test]
    fn builtin_provider_models_come_from_the_catalog() {
        for name in ["openai", "deepseek", "anthropic"] {
            let (provider, _, model, base) = service_login_spec(name).unwrap();
            assert_eq!(model, provider.default_model());
            assert!(base.is_none());
        }
    }
}
