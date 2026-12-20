use super::*;

pub(super) const INDEX: &str = include_str!("../../../clients/web/index.html");

pub(super) fn static_asset(path: &[&str]) -> Option<(&'static str, &'static str)> {
    Some(match path {
        ["follow-weekly.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/follow-weekly.js"),
        ),
        ["follow-device.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/follow-device.js"),
        ),
        ["follow.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/follow.js"),
        ),
        ["follow.css"] => (
            "text/css; charset=utf-8",
            include_str!("../../../clients/web/follow.css"),
        ),
        ["app.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/app.js"),
        ),
        ["auth.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/auth.js"),
        ),
        ["file-icons.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/file-icons.js"),
        ),
        ["i18n.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/i18n.js"),
        ),
        ["md.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/md.js"),
        ),
        ["panels.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/panels.js"),
        ),
        ["pen.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/pen.js"),
        ),
        ["splash.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/splash.js"),
        ),
        ["state.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/state.js"),
        ),
        ["suggestions.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/suggestions.js"),
        ),
        ["terminal.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/terminal.js"),
        ),
        ["timeline.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/timeline.js"),
        ),
        ["welcome-motion.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/welcome-motion.js"),
        ),
        ["workbench.js"] => (
            "text/javascript; charset=utf-8",
            include_str!("../../../clients/web/workbench.js"),
        ),
        ["app.css"] => (
            "text/css; charset=utf-8",
            include_str!("../../../clients/web/app.css"),
        ),
        ["file-icons.css"] => (
            "text/css; charset=utf-8",
            include_str!("../../../clients/web/file-icons.css"),
        ),
        ["panels.css"] => (
            "text/css; charset=utf-8",
            include_str!("../../../clients/web/panels.css"),
        ),
        ["workbench.css"] => (
            "text/css; charset=utf-8",
            include_str!("../../../clients/web/workbench.css"),
        ),
        ["favicon.svg"] => (
            "image/svg+xml",
            include_str!("../../../clients/web/favicon.svg"),
        ),
        ["jeeves.svg"] => (
            "image/svg+xml",
            include_str!("../../../clients/web/jeeves.svg"),
        ),
        ["logo-on-light.svg"] => (
            "image/svg+xml",
            include_str!("../../../clients/web/logo-on-light.svg"),
        ),
        ["logo-on-dark.svg"] => (
            "image/svg+xml",
            include_str!("../../../clients/web/logo-on-dark.svg"),
        ),
        ["splash.svg"] => (
            "image/svg+xml",
            include_str!("../../../clients/web/splash.svg"),
        ),
        ["welcome-tagline.svg"] => (
            "image/svg+xml",
            include_str!("../../../clients/web/welcome-tagline.svg"),
        ),
        _ => return None,
    })
}
fn model_icons_index() -> &'static Value {
    static INDEX: OnceLock<Value> = OnceLock::new();
    INDEX.get_or_init(|| {
        serde_json::from_str(include_str!("../../../clients/cli/assets/model-icons.json"))
            .unwrap_or_else(|_| json!({}))
    })
}

fn model_icon_svg_available(slug: &str) -> bool {
    model_icons_index()
        .get("svg")
        .and_then(|icons| icons.get(slug))
        .is_some_and(Value::is_string)
}

pub(super) fn model_icon_for(model: &str) -> String {
    let lower = model.to_ascii_lowercase();
    let direct = match lower.as_str() {
        "openai" => "openai",
        "claude" => "claude-color",
        "anthropic" => "anthropic",
        "deepseek" => "deepseek-color",
        "gemini" => "gemini-color",
        "vertexai" | "vertex" => "vertexai-color",
        "ollama" => "ollama",
        "lmstudio" => "lmstudio",
        "moonshot" | "kimi" => "kimi-color",
        "copilot" => "githubcopilot",
        "qwen" => "qwen-color",
        "xai" => "grok",
        "mistral" => "mistral-color",
        "meta" => "meta-color",
        _ => "",
    };
    if !direct.is_empty() && model_icon_svg_available(direct) {
        return direct.to_owned();
    }
    let pairs = [
        ("claude", "claude-color"),
        ("anthropic", "claude-color"),
        ("gpt", "openai"),
        ("openai", "openai"),
        ("codex", "openai"),
        ("chatgpt", "openai"),
        ("deepseek", "deepseek-color"),
        ("gemini", "gemini-color"),
        ("vertex", "vertexai-color"),
        ("grok", "grok"),
        ("xai", "grok"),
        ("qwen", "qwen-color"),
        ("llama", "meta-color"),
        ("mistral", "mistral-color"),
        ("kimi", "kimi-color"),
        ("moonshot", "kimi-color"),
        ("ollama", "ollama"),
        ("lmstudio", "lmstudio"),
    ];
    for (needle, slug) in pairs {
        if lower.contains(needle) && model_icon_svg_available(slug) {
            return slug.to_owned();
        }
    }
    String::new()
}

pub(super) fn model_icon_svg(slug: &str) -> Option<String> {
    model_icons_index()
        .get("svg")
        .and_then(|icons| icons.get(slug))
        .and_then(Value::as_str)
        .map(str::to_owned)
}
