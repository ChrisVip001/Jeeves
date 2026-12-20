//! Built-in connection presets for the terminal client.
use jeeves::ProviderKind;

/// Built-in provider preset used by CLI, TUI and login flows.
pub fn service_login_spec(
    name: &str,
) -> Option<(
    ProviderKind,
    &'static str,
    &'static str,
    Option<&'static str>,
)> {
    Some(match name {
        "openai" | "gpt" | "openai-responses" => {
            (ProviderKind::Gpt, "OPENAI_API_KEY", "gpt-6.2-sol", None)
        }
        "deepseek" => (
            ProviderKind::DeepSeek,
            "DEEPSEEK_API_KEY",
            "deepseek-chat",
            None,
        ),
        "anthropic" | "claude" => (
            ProviderKind::Anthropic,
            "ANTHROPIC_API_KEY",
            "claude-sonnet-4-6",
            None,
        ),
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
            Some("http://127.0.0.1:11434/v1"),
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
            "gpt-6.2-sol",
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
