//! General: Jeeves's self-developed coding-agent CLI/TUI on the shared kernel.
mod general_acp;
mod general_stats;
mod general_tui;
mod general_web;

use agent_local::{
    GeneralConfig, GeneralEvent, GeneralHost, McpServer, ProviderKind, SessionMeta, ShellMode,
    TranscriptEntry,
};
use std::io::{self, IsTerminal, Read, Write};
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "Usage: agent-general [OPTIONS] [FIRST_MESSAGE]
       agent-general -p TASK [--json]
       agent-general login [openai|deepseek|anthropic|chatgpt|copilot|vertex|...] [--key-env NAME]
       agent-general logout [openai|deepseek|chatgpt|copilot|vertex]
       agent-general status
       agent-general models [--provider NAME] [--sync]
       agent-general usage
       agent-general sessions [list|search QUERY|rm ID|export ID]
       agent-general evidence ID
       agent-general verify ID 'COMMAND'
       agent-general trace [ID] [--verify] [--request N] [--json]
       agent-general stats [--days N] [--by-model]
       agent-general skills
       agent-general trust [--deny] DIR
       agent-general mcp [list|add NAME ...|remove NAME|tools NAME [TOOL]|call NAME TOOL JSON]
       agent-general acp
       agent-general web [--port N] [--no-open] [--json]
       agent-general gc [--days N] [--dry-run]
       agent-general update [--check]
       agent-general check [service] [--provider NAME] [--model NAME] [--api-base URL] [--api-key-env NAME]
       agent-general doctor

Options:
  -p, --print TASK        run one task without the interactive UI ('-' reads stdin)
      --isolated          create a restricted macOS shell session, or require one on resume
      --json              with -p: print one JSON event per line
  -c, --continue          continue the latest session in this folder
      --resume [SESSION]  resume a session by id/prefix (or latest here)
      --fork              with -c/--resume: branch the session into a copy
      --provider NAME     openai-responses (gpt), deepseek, openai-chat or anthropic
      --model NAME        model id
      --api-base URL      override provider API base
      --api-key-env NAME  environment variable holding the API key
      --effort LEVEL      low, medium or high
      --cwd DIR           workspace folder (default: current directory)
  -h, --help              show this help
  -V, --version           show version";

#[derive(Default)]
struct RootArgs {
    isolated: bool,
    task: Option<String>,
    json: bool,
    cont: bool,
    resume: Option<Option<String>>,
    fork: bool,
    provider: Option<String>,
    model: Option<String>,
    api_base: Option<String>,
    api_key_env: Option<String>,
    effort: Option<String>,
    cwd: Option<PathBuf>,
    first_message: Option<String>,
}

// Both Web and ACP run on the multi-thread runtime. A slow subscriber may
// skip live output chunks, but the final preview and all control events remain.
// stdout and ACP can only append. Release each reply once it reaches
// a tool boundary or the final answer, so a retry never prints twice.
fn committed_events(
    emit: impl Fn(GeneralEvent) + Send + Sync + 'static,
) -> Arc<dyn Fn(GeneralEvent) + Send + Sync> {
    let pending = std::sync::Mutex::new(Vec::new());
    Arc::new(move |event| {
        let mut buffer = pending.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            GeneralEvent::StreamReset => {
                buffer.clear();
                return;
            }
            GeneralEvent::TextDelta { .. } | GeneralEvent::ReasoningDelta { .. } => {
                buffer.push(event);
                return;
            }
            GeneralEvent::Error { .. } => buffer.clear(),
            _ => {
                for item in buffer.drain(..) {
                    emit(item);
                }
            }
        }
        emit(event);
    })
}

fn forward_event(tx: &tokio::sync::mpsc::Sender<GeneralEvent>, event: GeneralEvent) {
    if let Err(tokio::sync::mpsc::error::TrySendError::Full(event)) = tx.try_send(event)
        && !matches!(event, GeneralEvent::ToolOutput { .. })
    {
        let _ = tokio::task::block_in_place(|| tx.blocking_send(event));
    }
}

fn jeeves_home() -> io::Result<PathBuf> {
    if let Some(value) = std::env::var_os("JEEVES_HOME")
        && !value.is_empty()
    {
        return Ok(PathBuf::from(value));
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".jeeves"))
        .ok_or_else(|| io::Error::other("HOME or JEEVES_HOME is required"))
}

fn read_stdin() -> Result<String, String> {
    let mut text = String::new();
    io::stdin()
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    Ok(text)
}

fn take_value(args: &[String], index: &mut usize, flag: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse_root(args: &[String]) -> Result<RootArgs, String> {
    let mut parsed = RootArgs::default();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        if let Some(value) = arg.strip_prefix("--resume=") {
            parsed.resume = Some((!value.is_empty()).then(|| value.to_owned()));
            index += 1;
            continue;
        }
        if let Some((flag, value)) = arg.split_once('=')
            && flag.starts_with("--")
        {
            let value = value.to_owned();
            match flag {
                "--provider" => parsed.provider = Some(value),
                "--model" => parsed.model = Some(value),
                "--api-base" => parsed.api_base = Some(value),
                "--api-key-env" => parsed.api_key_env = Some(value),
                "--effort" => parsed.effort = Some(value),
                "--cwd" => parsed.cwd = Some(PathBuf::from(value)),
                _ => return Err(format!("unknown option {flag}")),
            }
            index += 1;
            continue;
        }
        match arg {
            "-p" | "--print" => {
                let task = take_value(args, &mut index, arg)?;
                parsed.task = Some(if task == "-" { read_stdin()? } else { task });
            }
            "--isolated" => parsed.isolated = true,
            "--json" => parsed.json = true,
            "-c" | "--continue" => parsed.cont = true,
            "--fork" | "--fork-session" => parsed.fork = true,
            "--resume" => {
                let next = args.get(index + 1).filter(|value| !value.starts_with('-'));
                if let Some(id) = next {
                    parsed.resume = Some(Some(id.clone()));
                    index += 1;
                } else {
                    parsed.resume = Some(None);
                }
            }
            "--provider" => parsed.provider = Some(take_value(args, &mut index, arg)?),
            "--model" => parsed.model = Some(take_value(args, &mut index, arg)?),
            "--api-base" => parsed.api_base = Some(take_value(args, &mut index, arg)?),
            "--api-key-env" => parsed.api_key_env = Some(take_value(args, &mut index, arg)?),
            "--effort" => parsed.effort = Some(take_value(args, &mut index, arg)?),
            "--cwd" => parsed.cwd = Some(PathBuf::from(take_value(args, &mut index, arg)?)),
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            _ => {
                if parsed.first_message.is_some() {
                    return Err("unexpected extra argument".to_owned());
                }
                parsed.first_message = Some(arg.to_owned());
            }
        }
        index += 1;
    }
    if parsed.task.is_some() && parsed.first_message.is_some() {
        return Err("give the task once: after -p, or as the first message".to_owned());
    }
    if parsed.fork && parsed.resume.is_none() && !parsed.cont {
        return Err("--fork requires -c/--continue or --resume".to_owned());
    }
    if parsed.cont && parsed.resume.is_some() {
        return Err("-c and --resume cannot be combined".to_owned());
    }
    Ok(parsed)
}

fn validate_overrides(args: &RootArgs) -> Result<Option<ProviderKind>, String> {
    if let Some(provider) = &args.provider
        && ProviderKind::parse(provider).is_none()
    {
        return Err(format!(
            "unknown provider {provider:?}; use openai-responses (gpt), deepseek, openai-chat, anthropic or vertex"
        ));
    }
    if let Some(effort) = &args.effort
        && !matches!(effort.as_str(), "low" | "medium" | "high")
    {
        return Err(format!(
            "unknown effort {effort:?}; use low, medium or high"
        ));
    }
    Ok(args.provider.as_deref().and_then(ProviderKind::parse))
}

fn apply_config_args(config: &mut GeneralConfig, args: &RootArgs, provider: Option<ProviderKind>) {
    if let Some(provider) = provider {
        config.provider = provider;
        if args.model.is_none() {
            config.model = provider.default_model().to_owned();
        }
    }
    if let Some(model) = &args.model {
        config.model = model.clone();
    }
    if let Some(base) = &args.api_base {
        config.api_base = Some(base.clone());
    }
    if let Some(env) = &args.api_key_env {
        config.api_key_env = Some(env.clone());
    }
    if let Some(effort) = &args.effort {
        config.reasoning = effort.clone();
    }
}

fn apply_overrides(host: &GeneralHost, args: &RootArgs) -> Result<(), String> {
    let provider = validate_overrides(args)?;
    host.override_config(|config| apply_config_args(config, args, provider));
    Ok(())
}

fn has_overrides(args: &RootArgs) -> bool {
    args.provider.is_some()
        || args.model.is_some()
        || args.api_base.is_some()
        || args.api_key_env.is_some()
        || args.effort.is_some()
}

fn format_time(ms: u64) -> String {
    let secs = ms / 1000;
    if let Ok(out) = std::process::Command::new("date")
        .args(["-r", &secs.to_string(), "+%Y-%m-%d %H:%M"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout).trim().to_owned();
    }
    if let Ok(out) = std::process::Command::new("date")
        .args(["-d", &format!("@{secs}"), "+%Y-%m-%d %H:%M"])
        .output()
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout).trim().to_owned();
    }
    ms.to_string()
}

fn find_session(sessions: &[SessionMeta], prefix: &str) -> Result<SessionMeta, String> {
    let matches: Vec<&SessionMeta> = sessions
        .iter()
        .filter(|session| session.id.starts_with(prefix))
        .collect();
    match matches.as_slice() {
        [] => Err(format!("no session matches {prefix:?}")),
        [one] => Ok((*one).clone()),
        _ => Err(format!(
            "{prefix:?} matches {} sessions; use a longer prefix",
            matches.len()
        )),
    }
}

fn service_login_spec(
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
        "xai" => (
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
        _ => return None,
    })
}

fn valid_region_name(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() >= 3
        && parts[0].len() == 2
        && parts[0].chars().all(|ch| ch.is_ascii_lowercase())
        && parts[1].len() >= 2
        && parts[1].chars().all(|ch| ch.is_ascii_lowercase())
        && parts
            .last()
            .is_some_and(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
}

fn valid_resource_name(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    !lower.is_empty()
        && lower.len() <= 63
        && lower
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        && lower
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && lower
            .chars()
            .last()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
}

fn resolve_service_base(
    template: &str,
    region: Option<&str>,
    resource: Option<&str>,
    project: Option<&str>,
) -> Result<String, String> {
    let mut base = template.to_owned();
    if base.contains("{region}") {
        let region = region.unwrap_or("us-east-1").trim();
        if !valid_region_name(region) {
            return Err("--region must be a region name like us-east-1".to_owned());
        }
        base = base.replace("{region}", region);
    }
    if base.contains("{resource}") {
        let Some(resource) = resource.map(str::trim).filter(|value| !value.is_empty()) else {
            return Err("This service needs --resource NAME (for example my-resource)".to_owned());
        };
        if !valid_resource_name(resource) {
            return Err("--resource must be a resource name like my-resource".to_owned());
        }
        base = base.replace("{resource}", &resource.to_ascii_lowercase());
    }
    if base.contains("{project}") {
        let project = project
            .map(str::to_owned)
            .or_else(|| std::env::var("GOOGLE_CLOUD_PROJECT").ok())
            .filter(|value| !value.trim().is_empty())
            .ok_or("This service needs --project ID (a Google Cloud project)")?;
        let valid = (6..=30).contains(&project.len())
            && project
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_lowercase())
            && project
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
            && project
                .chars()
                .last()
                .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit());
        if !valid {
            return Err("--project must be a Google Cloud project ID like my-project".to_owned());
        }
        base = base.replace("{project}", &project);
    }
    Ok(base)
}
async fn cmd_login(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let mut service = "openai".to_owned();
    let mut key_env = None;
    let mut model = None;
    let mut api_base = None;
    let mut project = None;
    let mut region: Option<String> = None;
    let mut resource: Option<String> = None;
    let mut deployment: Option<String> = None;
    let mut port: u16 = 1455;
    let mut no_browser = false;
    let mut new_account = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if matches!(
            arg.as_str(),
            "--key-env"
                | "--model"
                | "--api-base"
                | "--project"
                | "--port"
                | "--region"
                | "--resource"
                | "--deployment"
        ) {
            let value = iter
                .next()
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value"))?;
            match arg.as_str() {
                "--key-env" => key_env = Some(value),
                "--model" => model = Some(value),
                "--api-base" => api_base = Some(value),
                "--project" => project = Some(value),
                "--region" => region = Some(value),
                "--resource" => resource = Some(value),
                "--deployment" => deployment = Some(value),
                "--port" => {
                    port = value
                        .parse()
                        .map_err(|_| "--port must be a number".to_owned())?
                }
                _ => {} // regional cloud options are accepted for compatibility
            }
        } else if let Some(value) = arg.strip_prefix("--key-env=") {
            key_env = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--model=") {
            model = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--api-base=") {
            api_base = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--project=") {
            project = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--region=") {
            region = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--resource=") {
            resource = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--deployment=") {
            deployment = Some(value.to_owned());
        } else if let Some(value) = arg.strip_prefix("--port=") {
            port = value
                .parse()
                .map_err(|_| "--port must be a number".to_owned())?;
        } else if matches!(
            arg.as_str(),
            "--no-browser" | "--allow-plaintext" | "--default" | "--new-account"
        ) {
            if arg == "--no-browser" {
                no_browser = true;
            } else if arg == "--new-account" {
                new_account = true;
            }
        } else if arg.starts_with('-') {
            return Err(format!("unknown option {arg}"));
        } else {
            service = arg.to_ascii_lowercase();
        }
    }
    if service == "chatgpt" {
        let email = host
            .login_chatgpt(
                port,
                no_browser,
                &|message| println!("{message}"),
                new_account,
            )
            .await?;
        if email.is_empty() {
            println!("Signed in with ChatGPT. New sessions use your ChatGPT sign-in.");
        } else {
            println!("Signed in with ChatGPT as {email}. New sessions use your ChatGPT sign-in.");
        }
        return Ok(0);
    }
    if service == "copilot" {
        host.login_copilot(&|message| println!("{message}")).await?;
        println!("Signed in with GitHub Copilot. New sessions use Copilot.");
        return Ok(0);
    }
    if service == "vertex" {
        let (project, location) = host.login_vertex(project.as_deref())?;
        println!(
            "New sessions use Google Vertex AI in project {project} ({location}), signed in with Google ADC."
        );
        return Ok(0);
    }
    let Some((provider, default_env, default_model, preset_base)) = service_login_spec(&service)
    else {
        return Err(format!(
            "unsupported service {service:?}; use openai, anthropic, deepseek, openrouter, ollama, gemini, azure, bedrock or an OpenAI-compatible service"
        ));
    };
    let preset_base = match preset_base {
        Some(template) if api_base.is_none() => Some(resolve_service_base(
            template,
            region.as_deref(),
            resource.as_deref(),
            project.as_deref(),
        )?),
        other => other.map(str::to_owned),
    };
    let env_name = key_env.unwrap_or_else(|| default_env.to_owned());
    let key = if io::stdin().is_terminal() {
        eprint!("{env_name} API key (input is visible): ");
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        line
    } else {
        read_stdin()?
    };
    let mut key = key.trim().to_owned();
    if key.is_empty() && service == "ollama" {
        key = "local".to_owned();
    }
    if key.is_empty() {
        eprintln!("No key given; nothing was saved.");
        return Ok(1);
    }
    let model = deployment.or(model).unwrap_or_else(|| {
        if default_model.is_empty() {
            host.config().model
        } else {
            default_model.to_owned()
        }
    });
    if model.trim().is_empty() {
        eprintln!("This service needs --model NAME.");
        return Ok(1);
    }
    let api_base = api_base.or(preset_base);
    if provider == ProviderKind::Chat
        && api_base
            .as_deref()
            .is_none_or(|base| base.trim().is_empty())
    {
        eprintln!("openai-chat needs --api-base URL (for example https://api.example.com/v1).");
        return Ok(1);
    }
    host.save_key(&env_name, &key)
        .map_err(|error| error.to_string())?;
    host.configure(|config| {
        config.provider = provider;
        config.model = model.clone();
        config.api_key_env = Some(env_name.clone());
        config.api_base = api_base.clone();
        config.auth.clear();
    })
    .map_err(|error| error.to_string())?;
    println!(
        "Saved {env_name} in {} (0600). New sessions use {} with {}.",
        host.auth_path().display(),
        provider.as_str(),
        model
    );
    Ok(0)
}

async fn cmd_models(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let mut provider = host.config().provider;
    let mut sync = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--provider" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--provider needs a value".to_owned())?;
                provider = ProviderKind::parse(value)
                    .ok_or_else(|| format!("unknown provider {value:?}"))?;
            }
            "--sync" => sync = true,
            "--catalog-url" => {
                let _ = iter.next();
            }
            "-h" | "--help" => {
                println!("Usage: agent-general models [--provider NAME] [--sync]");
                return Ok(0);
            }
            other => return Err(format!("unknown models option {other}")),
        }
    }
    if sync {
        match host.discover_models().await {
            Ok(models) => {
                println!(
                    "Synced {} models from the configured provider:",
                    models.len()
                );
                for model in models {
                    println!("{model}");
                }
                return Ok(0);
            }
            Err(error) => {
                eprintln!("Could not sync models: {error}");
                return Ok(1);
            }
        }
    }
    let known = GeneralHost::known_models(provider);
    let current = host.config().model;
    println!("provider: {}", provider.as_str());
    println!("default: {}", provider.default_model());
    println!("current: {current}");
    if known.is_empty() {
        println!(
            "Known models for this endpoint are provider-specific; set one with --model or /model."
        );
    } else {
        for model in known {
            println!(
                "{}{}",
                model,
                if *model == current { "  (current)" } else { "" }
            );
        }
    }
    Ok(0)
}

fn cmd_logout(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let service = args.first().map(|value| value.to_ascii_lowercase());
    if let Some(service) = service.as_deref() {
        if matches!(service, "chatgpt" | "copilot" | "vertex") {
            let removed = host.remove_account(service)?;
            if removed {
                println!("Removed saved {service} sign-in.");
                return Ok(0);
            }
            println!("No saved {service} sign-in to remove.");
            return Ok(0);
        }
    } else {
        let mut removed_any = false;
        for account in ["chatgpt", "copilot", "vertex"] {
            if host.remove_account(account)? {
                println!("Removed saved {account} sign-in.");
                removed_any = true;
            }
        }
        if removed_any {
            return Ok(0);
        }
    }
    let env_names: Vec<String> = match service.as_deref() {
        None => {
            let mut keys = host.saved_keys();
            if keys.is_empty() {
                if let Some(env) = host.config().api_key_env {
                    keys.push(env);
                } else {
                    keys.push(host.config().provider.default_key_env().to_owned());
                }
            }
            keys
        }
        Some("openai") | Some("gpt") | Some("openai-responses") => {
            vec!["OPENAI_API_KEY".to_owned()]
        }
        Some("deepseek") => vec!["DEEPSEEK_API_KEY".to_owned()],
        Some("anthropic") | Some("claude") => vec!["ANTHROPIC_API_KEY".to_owned()],
        Some(other) => return Err(format!("unsupported service {other:?}")),
    };
    let mut removed = 0;
    for env in env_names {
        if host.remove_key(&env).map_err(|error| error.to_string())? {
            println!("Removed saved {env}.");
            removed += 1;
        }
    }
    if removed == 0 {
        println!("No saved key to remove.");
    }
    Ok(0)
}

async fn cmd_status(host: &GeneralHost) -> Result<i32, String> {
    let config = host.config();
    let env_name = config
        .api_key_env
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| config.provider.default_key_env().to_owned());
    let env_set = std::env::var(&env_name)
        .ok()
        .is_some_and(|value| !value.trim().is_empty());
    let saved = host.saved_keys().iter().any(|name| name == &env_name);
    println!("agent-general {VERSION}");
    println!("home: {}", host.home().display());
    println!(
        "provider: {} · model: {} · effort: {}",
        config.provider.as_str(),
        config.model,
        config.reasoning
    );
    if !config.auth.is_empty() {
        println!("auth: {}", config.auth);
    }
    for service in ["chatgpt", "copilot", "vertex"] {
        if let Some(summary) = host.account_summary(service) {
            println!("signed in: {service} {summary}");
        }
    }
    if let Some(base) = &config.api_base {
        println!("api_base: {base}");
    }
    if config.auth.is_empty() {
        println!(
            "key {env_name}: {}",
            if env_set {
                "set in environment"
            } else if saved {
                "saved in auth.json"
            } else {
                "missing (run `agent-general login`)"
            }
        );
    }
    println!(
        "sessions: {}",
        host.list_sessions()
            .await
            .map(|items| items.len())
            .unwrap_or(0)
    );
    Ok(0)
}

async fn cmd_usage(host: &GeneralHost) -> Result<i32, String> {
    let sessions = host.list_sessions().await?;
    let calls: u64 = sessions.iter().map(|meta| meta.model_calls).sum();
    let input: u64 = sessions.iter().map(|meta| meta.input_tokens).sum();
    let output: u64 = sessions.iter().map(|meta| meta.output_tokens).sum();
    println!(
        "Jeeves General: {} sessions · {calls} model calls · {input} input tokens · {output} output tokens",
        sessions.len()
    );
    Ok(0)
}

async fn export_markdown(host: &GeneralHost, id: &str) -> Result<String, String> {
    let view = host.session(id).await?;
    let mut out = format!("# {}\n\n", view.meta.title);
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::User { text } => out.push_str(&format!("## User\n\n{text}\n\n")),
            TranscriptEntry::Assistant { text } => {
                out.push_str(&format!("## General\n\n{text}\n\n"))
            }
            TranscriptEntry::Tool {
                command,
                status,
                output,
                ..
            } => out.push_str(&format!(
                "```console\n$ {command}\n[{status}]\n{output}\n```\n\n"
            )),
            TranscriptEntry::Error { message } => out.push_str(&format!("> Error: {message}\n\n")),
            TranscriptEntry::Compaction { note } => out.push_str(&format!("> Note: {note}\n\n")),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => out.push_str(&format!(
                "```console\n$ !{command}\n{output}\n[rc {} · {}]\n```\n\n",
                rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                if *shared { "shared" } else { "local" }
            )),
        }
    }
    Ok(out)
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(crate) async fn export_html(host: &GeneralHost, id: &str) -> Result<String, String> {
    let view = host.session(id).await?;
    let meta = &view.meta;
    let mut body = String::new();
    for entry in &view.transcript {
        match entry {
            TranscriptEntry::User { text } => body.push_str(&format!(
                "<section class=\"msg user\"><label>User</label><pre>{}</pre></section>",
                html_escape(text)
            )),
            TranscriptEntry::Assistant { text } => body.push_str(&format!(
                "<section class=\"msg assistant\"><label>General</label><pre>{}</pre></section>",
                html_escape(text)
            )),
            TranscriptEntry::Tool {
                command,
                status,
                output,
                ..
            } => body.push_str(&format!(
                "<section class=\"msg tool\"><label>bash · {}</label><pre>$ {}\n\n{}</pre></section>",
                html_escape(status),
                html_escape(command),
                html_escape(output)
            )),
            TranscriptEntry::Error { message } => body.push_str(&format!(
                "<section class=\"msg error\"><pre>{}</pre></section>",
                html_escape(message)
            )),
            TranscriptEntry::Compaction { note } => body.push_str(&format!(
                "<section class=\"msg tool\"><label>Context</label><pre>{}</pre></section>",
                html_escape(note)
            )),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => body.push_str(&format!(
                "<section class=\"msg tool\"><label>! {} · {} · rc {}</label><pre>{}</pre></section>",
                html_escape(command),
                if *shared { "shared" } else { "local" },
                rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                html_escape(output)
            )),
        }
    }
    Ok(format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title><style>body{{font:15px/1.55 system-ui,sans-serif;margin:0;background:#0b0d10;color:#e6e8eb}}main{{max-width:880px;margin:0 auto;padding:28px}}header{{border-bottom:1px solid #1f242b;margin-bottom:20px}}h1{{font-size:20px;margin:0 0 8px}}p.meta{{color:#8b939c;font-size:12px}}section.msg{{border:1px solid #1f242b;border-radius:10px;padding:12px 14px;margin:10px 0;background:#11151a}}section.user{{background:#151b22}}section.error{{border-color:#5b2429;background:#2a1416}}label{{display:block;font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:#8b939c;margin-bottom:6px}}pre{{margin:0;white-space:pre-wrap;word-break:break-word;font:inherit}}section.tool pre{{font:12.5px/1.5 ui-monospace,Menlo,monospace}}</style></head><body><main><header><h1>{title}</h1><p class=\"meta\">{provider}/{model} · {cwd}</p></header>{body}</main></body></html>",
        title = html_escape(&meta.title),
        provider = html_escape(&meta.provider),
        model = html_escape(&meta.model),
        cwd = html_escape(&meta.cwd),
    ))
}

async fn cmd_sessions(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let action = args.first().map(String::as_str).unwrap_or("list");
    match action {
        "list" => {
            let limit = args
                .iter()
                .position(|arg| arg == "--limit")
                .and_then(|index| args.get(index + 1))
                .and_then(|value| value.parse::<usize>().ok());
            let all = args.iter().any(|arg| arg == "--all");
            let cwd = std::env::current_dir()
                .ok()
                .and_then(|path| path.canonicalize().ok())
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            let sessions = host.list_sessions().await?;
            let sessions: Vec<SessionMeta> = sessions
                .into_iter()
                .filter(|meta| all || meta.cwd == cwd)
                .take(limit.unwrap_or(30))
                .collect();
            if sessions.is_empty() {
                println!("No sessions yet.");
                return Ok(0);
            }
            for meta in sessions {
                println!(
                    "{}  {}  {:>4} calls  {}  {}  {}",
                    &meta.id[..meta.id.len().min(10)],
                    format_time(meta.updated_at),
                    meta.model_calls,
                    meta.model,
                    meta.cwd,
                    if meta.title.is_empty() {
                        "(untitled)"
                    } else {
                        &meta.title
                    }
                );
            }
            Ok(0)
        }
        "search" | "find" => {
            let Some(needle) = args.get(1) else {
                eprintln!("Usage: agent-general sessions search QUERY");
                return Ok(2);
            };
            let needle = needle.to_lowercase();
            let sessions = host.list_sessions().await?;
            let mut found = 0;
            for meta in sessions {
                if meta.title.to_lowercase().contains(&needle)
                    || meta.cwd.to_lowercase().contains(&needle)
                    || meta.model.to_lowercase().contains(&needle)
                {
                    println!(
                        "{}  {}  {}",
                        &meta.id[..meta.id.len().min(10)],
                        meta.title,
                        meta.cwd
                    );
                    found += 1;
                }
            }
            if found == 0 {
                println!("No matching sessions.");
            }
            Ok(0)
        }
        "rm" | "delete" => {
            let Some(prefix) = args.get(1) else {
                eprintln!("Usage: agent-general sessions rm ID");
                return Ok(2);
            };
            let meta = find_session(&host.list_sessions().await?, prefix)?;
            host.purge_session(&meta.id).await?;
            println!("Deleted {}", meta.id);
            Ok(0)
        }
        "export" => {
            let Some(prefix) = args.get(1) else {
                eprintln!("Usage: agent-general sessions export ID [--html] [-o FILE]");
                return Ok(2);
            };
            let meta = find_session(&host.list_sessions().await?, prefix)?;
            let html = args.iter().any(|arg| arg == "--html");
            let content = if html {
                export_html(host, &meta.id).await?
            } else {
                export_markdown(host, &meta.id).await?
            };
            if let Some(path) = args
                .iter()
                .position(|arg| arg == "-o" || arg == "--output")
                .and_then(|index| args.get(index + 1))
            {
                std::fs::write(path, content).map_err(|error| error.to_string())?;
                println!("Exported to {path}");
            } else {
                print!("{content}");
            }
            Ok(0)
        }
        other => {
            eprintln!("Unknown sessions action {other:?}");
            Ok(2)
        }
    }
}

fn cmd_skills(host: &GeneralHost) -> Result<i32, String> {
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let mut printed = false;
    for name in ["AGENTS.override.md", "AGENTS.md"] {
        let path = cwd.join(name);
        if path.is_file() {
            println!("Project instructions: {}", path.display());
            printed = true;
            break;
        }
    }
    for (name, path) in GeneralHost::project_skill_paths(&cwd) {
        println!("Skill: {name} ({})", path.display());
        printed = true;
    }
    if !printed {
        println!("No AGENTS.md or project skills found in {}.", cwd.display());
    }
    println!("General home: {}", host.general_dir().display());
    Ok(0)
}

fn cmd_doctor(host: &GeneralHost) -> Result<i32, String> {
    println!("agent-general {VERSION} doctor");
    println!("  home      {}", host.home().display());
    println!(
        "  config    {}",
        host.general_dir().join("config.json").display()
    );
    let git = std::process::Command::new("git")
        .arg("--version")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
    println!(
        "  git       {}",
        git.unwrap_or_else(|| "not found (workspace undo/diff disabled)".to_owned())
    );
    let config = host.config();
    println!(
        "  model     {} · {} · {}",
        config.provider.as_str(),
        config.model,
        config.reasoning
    );
    let env_name = config
        .api_key_env
        .unwrap_or_else(|| config.provider.default_key_env().to_owned());
    let available = std::env::var(&env_name)
        .ok()
        .is_some_and(|value| !value.trim().is_empty())
        || host.saved_keys().iter().any(|name| name == &env_name);
    println!(
        "  key       {env_name}: {}",
        if available { "ready" } else { "missing" }
    );
    println!(
        "  web       {} static files",
        include_str!("../../web/index.html").len()
    );
    Ok(0)
}

fn parse_pairs(values: &[String]) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut out = std::collections::BTreeMap::new();
    for value in values {
        let Some((key, val)) = value.split_once('=') else {
            return Err(format!("{value:?} is not NAME=VALUE"));
        };
        out.insert(key.to_owned(), val.to_owned());
    }
    Ok(out)
}

async fn cmd_mcp(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let action = args.first().map(String::as_str).unwrap_or("list");
    match action {
        "list" => {
            let servers = host.mcp_list()?;
            if args.iter().any(|arg| arg == "--json") {
                let items: Vec<serde_json::Value> = servers
                    .iter()
                    .map(|(name, server)| serde_json::json!({"name": name, "server": server}))
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&items).unwrap_or_default()
                );
            } else if servers.is_empty() {
                println!(
                    "No MCP servers configured. Add one with `agent-general mcp add NAME -- COMMAND [ARGS...]` or `--url URL`."
                );
            } else {
                for (name, server) in servers {
                    if let Some(url) = server.url {
                        println!("{name}  {url}");
                    } else {
                        println!(
                            "{name}  {} {}",
                            server.command.unwrap_or_default(),
                            server.args.join(" ")
                        );
                    }
                }
            }
            Ok(0)
        }
        "add" => {
            let mut name = None;
            let mut server = McpServer::default();
            let mut index = 1;
            while index < args.len() {
                match args[index].as_str() {
                    "--" => {
                        let command = args.get(index + 1).cloned();
                        if let Some(command) = command {
                            server.command = Some(command);
                            server.args = args[index + 2..].to_vec();
                        }
                        break;
                    }
                    "--url" => {
                        index += 1;
                        server.url = Some(
                            args.get(index)
                                .cloned()
                                .ok_or_else(|| "--url needs a value".to_owned())?,
                        );
                    }
                    "--header" => {
                        index += 1;
                        let pair = args
                            .get(index)
                            .cloned()
                            .ok_or_else(|| "--header needs NAME=VALUE".to_owned())?;
                        let pairs = parse_pairs(&[pair])?;
                        server.headers.extend(pairs);
                    }
                    "--env" => {
                        index += 1;
                        let pair = args
                            .get(index)
                            .cloned()
                            .ok_or_else(|| "--env needs NAME=VALUE".to_owned())?;
                        let pairs = parse_pairs(&[pair])?;
                        server.env.extend(pairs);
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("unknown mcp add option {other}"));
                    }
                    other => {
                        if name.is_some() {
                            return Err("unexpected extra argument in mcp add".to_owned());
                        }
                        name = Some(other.to_owned());
                    }
                }
                index += 1;
            }
            let Some(name) = name else {
                eprintln!(
                    "Usage: agent-general mcp add NAME [--env K=V] [--header K=V] [--url URL | -- COMMAND ...]"
                );
                return Ok(2);
            };
            if server.url.is_none() && server.command.is_none() {
                eprintln!("Give either --url URL or -- COMMAND [ARGS...].");
                return Ok(2);
            }
            host.mcp_add(&name, server)?;
            println!("Added MCP server {name}.");
            Ok(0)
        }
        "remove" | "rm" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: agent-general mcp remove NAME");
                return Ok(2);
            };
            if host.mcp_remove(name)? {
                println!("Removed MCP server {name}.");
                Ok(0)
            } else {
                eprintln!("No MCP server named {name:?}.");
                Ok(1)
            }
        }
        "tools" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: agent-general mcp tools NAME [TOOL] [--json]");
                return Ok(2);
            };
            let json_out = args.iter().any(|arg| arg == "--json");
            let tool = args
                .get(2)
                .filter(|value| !value.starts_with('-'))
                .map(String::as_str);
            let result = host.mcp_tools(name, tool).await?;
            let tools = result["tools"].as_array().cloned().unwrap_or_default();
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&tools).unwrap_or_default()
                );
            } else if let Some(tool_name) = tool {
                let Some(found) = tools
                    .iter()
                    .find(|item| item["name"].as_str() == Some(tool_name))
                else {
                    eprintln!("No tool named {tool_name:?} on {name}.");
                    return Ok(1);
                };
                println!("{}", found["name"].as_str().unwrap_or(""));
                println!("{}", found["description"].as_str().unwrap_or("").trim());
                println!(
                    "\nInput schema:\n{}",
                    serde_json::to_string_pretty(&found["inputSchema"]).unwrap_or_default()
                );
            } else {
                for tool in &tools {
                    let description = tool["description"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("");
                    println!(
                        "{}  {}",
                        tool["name"].as_str().unwrap_or(""),
                        description.chars().take(160).collect::<String>()
                    );
                }
                if tools.is_empty() {
                    println!("{name} offers no tools.");
                }
            }
            Ok(0)
        }
        "call" => {
            let Some(name) = args.get(1) else {
                eprintln!("Usage: agent-general mcp call NAME TOOL JSON");
                return Ok(2);
            };
            let Some(tool) = args.get(2) else {
                eprintln!("Usage: agent-general mcp call NAME TOOL JSON");
                return Ok(2);
            };
            let raw = args.get(3).map(String::as_str).unwrap_or("{}");
            let raw = if raw == "-" {
                read_stdin()?
            } else {
                raw.to_owned()
            };
            let arguments: serde_json::Value = serde_json::from_str(&raw)
                .map_err(|error| format!("arguments are not valid JSON: {error}"))?;
            if !arguments.is_object() {
                return Err("arguments must be a JSON object".to_owned());
            }
            let result = host.mcp_call(name, tool, arguments).await?;
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).unwrap_or_default()
                );
            } else if let Some(parts) = result["content"].as_array() {
                for part in parts {
                    if let Some(text) = part["text"].as_str() {
                        println!("{text}");
                    } else if part["type"].as_str() == Some("image") {
                        println!("[image: {}]", part["mimeType"].as_str().unwrap_or("image"));
                    }
                }
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&result).unwrap_or_default()
                );
            }
            Ok(if result["isError"] == serde_json::json!(true) {
                1
            } else {
                0
            })
        }
        other => {
            eprintln!("Unknown mcp action {other:?}");
            Ok(2)
        }
    }
}

async fn cmd_trace(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let mut id = None;
    let mut verify = false;
    let mut request = None;
    let mut json_out = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--verify" => verify = true,
            "--json" => json_out = true,
            "--request" => {
                index += 1;
                request = Some(
                    args.get(index)
                        .ok_or_else(|| "--request needs a number".to_owned())?
                        .parse::<usize>()
                        .map_err(|_| "--request must be a number".to_owned())?,
                );
            }
            other if !other.starts_with('-') => id = Some(other.to_owned()),
            other => return Err(format!("unknown trace option {other}")),
        }
        index += 1;
    }
    let sessions = host.list_sessions().await?;
    let meta = match id {
        Some(prefix) => find_session(&sessions, &prefix)?,
        None => {
            let cwd = std::env::current_dir()
                .ok()
                .and_then(|path| path.canonicalize().ok())
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            sessions
                .into_iter()
                .filter(|meta| meta.cwd == cwd)
                .max_by_key(|meta| meta.updated_at)
                .ok_or_else(|| "No session trace found in this folder.".to_owned())?
        }
    };
    let view = host.session(&meta.id).await?;
    if let Some(number) = request {
        let entry = view
            .transcript
            .get(number.saturating_sub(1))
            .ok_or_else(|| format!("No transcript event #{number}."))?;
        println!(
            "{}",
            serde_json::to_string_pretty(entry).unwrap_or_default()
        );
        return Ok(0);
    }
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&view).unwrap_or_default()
        );
        return Ok(0);
    }
    println!(
        "Session {} · {} · {} calls · {} in / {} cached / {} out tokens",
        view.meta.id,
        view.meta.model,
        view.meta.model_calls,
        view.meta.input_tokens,
        view.meta.cached_tokens,
        view.meta.output_tokens
    );
    for (index, entry) in view.transcript.iter().enumerate() {
        match entry {
            TranscriptEntry::User { text } => {
                println!("#{} user: {}", index + 1, text.lines().next().unwrap_or(""))
            }
            TranscriptEntry::Assistant { text } => println!(
                "#{} assistant: {}",
                index + 1,
                text.lines().next().unwrap_or("")
            ),
            TranscriptEntry::Tool {
                id,
                command,
                status,
                output,
            } => println!(
                "#{} tool {id} [{status}] {command} ({} chars)",
                index + 1,
                output.chars().count()
            ),
            TranscriptEntry::Error { message } => println!("#{} error: {message}", index + 1),
            TranscriptEntry::Compaction { note } => println!("#{} context: {note}", index + 1),
            TranscriptEntry::Shell {
                command,
                output,
                rc,
                shared,
            } => println!(
                "#{} shell: !{command} [rc {} · {}] {}",
                index + 1,
                rc.map_or_else(|| "signal".to_owned(), |code| code.to_string()),
                if *shared { "shared" } else { "local" },
                output.lines().next().unwrap_or("")
            ),
        }
    }
    if verify {
        println!(
            "verified {} transcript events · {} model calls",
            view.transcript.len(),
            view.meta.model_calls
        );
    }
    Ok(0)
}

async fn cmd_stats(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let mut days = 7.0;
    let mut by_model = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--days" => {
                index += 1;
                days = args
                    .get(index)
                    .ok_or_else(|| "--days needs a value".to_owned())?
                    .parse()
                    .map_err(|_| "--days must be a number".to_owned())?;
            }
            "--by-model" => by_model = true,
            other => return Err(format!("unknown stats option {other}")),
        }
        index += 1;
    }
    let groups = general_stats::collect(host, days).await?;
    println!(
        "Token use in the last {days} days (Jeeves sessions; Codex and Claude Code from local logs)"
    );
    if groups.is_empty() {
        println!("Nothing recorded in this period.");
    } else {
        for row in general_stats::report(&groups, by_model) {
            println!("{row}");
        }
    }
    Ok(0)
}

async fn cmd_gc(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let mut days = 30.0;
    let mut dry_run = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--days" => {
                index += 1;
                days = args
                    .get(index)
                    .ok_or_else(|| "--days needs a value".to_owned())?
                    .parse()
                    .map_err(|_| "--days must be a number".to_owned())?;
            }
            "--dry-run" => dry_run = true,
            other => return Err(format!("unknown gc option {other}")),
        }
        index += 1;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64);
    let cutoff = now_ms.saturating_sub((days * 86_400_000.0) as u64);
    let sessions = host.list_sessions().await?;
    let old: Vec<SessionMeta> = sessions
        .iter()
        .filter(|meta| meta.updated_at < cutoff)
        .cloned()
        .collect();
    let known: std::collections::HashSet<String> =
        sessions.iter().map(|meta| meta.id.clone()).collect();
    let sessions_dir = host.general_dir().join("sessions");
    let mut orphans = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() && !known.contains(&name) {
                orphans.push(entry.path());
            }
        }
    }
    let trash_dir = host.general_dir().join("trash");
    let mut old_trash = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&trash_dir) {
        for entry in entries.flatten() {
            let modified = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_millis() as u64);
            if entry.path().is_dir() && modified < cutoff {
                old_trash.push(entry.path());
            }
        }
    }
    // Stale snapshot repositories (their working folder is gone) and pack maintenance.
    let snapshots_dir = host.general_dir().join("snapshots");
    let mut stale_snapshots: Vec<std::path::PathBuf> = Vec::new();
    let mut active_snapshots: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&snapshots_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() || path.is_symlink() {
                continue;
            }
            let workdir = std::fs::read_to_string(path.join("workdir"))
                .ok()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
            match workdir {
                Some(workdir) if std::path::Path::new(&workdir).is_dir() => {
                    active_snapshots.push(path)
                }
                Some(_) | None => {
                    if path.join("HEAD").is_file() {
                        stale_snapshots.push(path);
                    }
                }
            }
        }
    }
    if dry_run {
        println!(
            "gc would remove {} old sessions (older than {days} days), {} orphan session directories, {} old trash entries and {} stale snapshot repositories; it would pack {} active snapshot repositories.",
            old.len(),
            orphans.len(),
            old_trash.len(),
            stale_snapshots.len(),
            active_snapshots.len()
        );
        return Ok(0);
    }
    for meta in &old {
        host.purge_session(&meta.id).await?;
    }
    for path in &orphans {
        let _ = std::fs::remove_dir_all(path);
    }
    for path in &old_trash {
        let _ = std::fs::remove_dir_all(path);
    }
    for path in &stale_snapshots {
        let _ = std::fs::remove_dir_all(path);
    }
    for path in &active_snapshots {
        let _ = std::process::Command::new("git")
            .arg(format!("--git-dir={}", path.display()))
            .args(["gc", "--auto", "--quiet"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    println!(
        "Removed {} old sessions, {} orphan session directories, {} old trash entries and {} stale snapshot repositories; packed {} active snapshot repositories.",
        old.len(),
        orphans.len(),
        old_trash.len(),
        stale_snapshots.len(),
        active_snapshots.len()
    );
    Ok(0)
}

fn cmd_update(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    if args.iter().any(|arg| arg == "--check") {
        println!(
            "agent-general {VERSION} is a source build. Rebuild from the Jeeves repository (`cargo build --release -p agent-cli --bin agent-general`) or pull the latest release artifact."
        );
    } else {
        println!("agent-general {VERSION}");
        println!(
            "executable: {}",
            std::env::current_exe()
                .map(|path| path.display().to_string())
                .unwrap_or_default()
        );
        println!("home: {}", host.home().display());
        println!(
            "Update by rebuilding from source or downloading the latest Jeeves release; settings and sessions stay in {}.",
            host.home().display()
        );
    }
    Ok(0)
}

async fn cmd_check(host: &GeneralHost, args: &[String]) -> Result<i32, String> {
    let mut provider = None;
    let mut model = None;
    let mut api_base = None;
    let mut key_env = None;
    let mut service = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--provider" => {
                index += 1;
                provider = args.get(index).cloned();
            }
            "--model" => {
                index += 1;
                model = args.get(index).cloned();
            }
            "--api-base" => {
                index += 1;
                api_base = args.get(index).cloned();
            }
            "--api-key-env" => {
                index += 1;
                key_env = args.get(index).cloned();
            }
            other if !other.starts_with('-') => service = Some(other.to_owned()),
            other => return Err(format!("unknown check option {other}")),
        }
        index += 1;
    }
    if let Some(service) = service.as_deref() {
        if let Some((p, _, m, base)) = service_login_spec(service) {
            provider = Some(p.as_str().to_owned());
            model = model.or_else(|| Some(m.to_owned()));
            api_base = api_base.or_else(|| base.map(str::to_owned));
        } else {
            return Err(format!("unsupported check service {service:?}"));
        }
    }
    host.override_config(|config| {
        if let Some(provider) = provider.as_deref().and_then(ProviderKind::parse) {
            config.provider = provider;
            if model.is_none() {
                config.model = provider.default_model().to_owned();
            }
        }
        if let Some(model) = &model {
            config.model = model.clone();
        }
        if let Some(base) = &api_base {
            config.api_base = Some(base.clone());
        }
        if let Some(env) = &key_env {
            config.api_key_env = Some(env.clone());
        }
    });
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let session = host
        .create_session(temp.path(), Some("provider check"))
        .await?;
    let emitter = Arc::new(|_event: GeneralEvent| {});
    let result = host
        .send_message(
            &session.meta.id,
            "Reply with exactly: OK. Do not call any tools.",
            emitter,
        )
        .await;
    let _ = host.delete_session(&session.meta.id).await;
    match result {
        Ok(turn) if turn.status == "completed" => {
            println!(
                "OK: {} responded ({} model calls, {} input / {} output tokens).",
                turn.session.meta.model, turn.model_calls, turn.input_tokens, turn.output_tokens
            );
            Ok(0)
        }
        Ok(turn) => {
            eprintln!("Provider check did not complete: {}", turn.status);
            Ok(1)
        }
        Err(error) => {
            eprintln!("Provider check failed: {error}");
            Ok(1)
        }
    }
}

async fn headless(
    host: &GeneralHost,
    session_id: &str,
    task: &str,
    json: bool,
) -> Result<i32, String> {
    let wrote = Arc::new(AtomicBool::new(false));
    let wrote_cb = wrote.clone();
    let error_seen = Arc::new(AtomicBool::new(false));
    let error_cb = error_seen.clone();
    let emitter = Arc::new(move |event: GeneralEvent| {
        if json {
            if let Ok(line) = serde_json::to_string(&event) {
                println!("{line}");
            }
            return;
        }
        match event {
            GeneralEvent::TextDelta { delta } => {
                print!("{delta}");
                let _ = io::stdout().flush();
                wrote_cb.store(true, Ordering::Relaxed);
            }
            GeneralEvent::ToolStart { command, .. } => {
                eprintln!("$ {command}");
            }
            GeneralEvent::ToolEnd { status, .. } => {
                eprintln!("[{status}]");
            }
            GeneralEvent::Error { message } => {
                error_cb.store(true, Ordering::Relaxed);
                eprintln!("error: {message}");
            }
            GeneralEvent::TurnDone { answer, .. } => {
                if !wrote_cb.swap(false, Ordering::Relaxed)
                    && let Some(answer) = answer
                {
                    print!("{answer}");
                }
                println!();
                let _ = io::stdout().flush();
            }
            _ => {}
        }
    });
    let emitter: Arc<dyn Fn(GeneralEvent) + Send + Sync> = if json {
        emitter
    } else {
        committed_events(move |event| emitter(event))
    };
    let result = host.send_message(session_id, task, emitter).await;
    match result {
        Ok(turn) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "type": "result",
                        "sessionId": turn.session.meta.id,
                        "shell": turn.session.meta.shell,
                        "status": turn.status,
                        "evidence": turn.evidence,
                        "answer": turn.answer,
                        "modelCalls": turn.model_calls,
                        "inputTokens": turn.input_tokens,
                        "outputTokens": turn.output_tokens,
                    })
                );
            }
            Ok(if matches!(turn.status.as_str(), "completed" | "no_text") {
                0
            } else {
                1
            })
        }
        Err(message) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"type": "result", "sessionId": session_id, "status": "error", "error": message})
                );
            } else if !error_seen.load(Ordering::Relaxed) {
                eprintln!("error: {message}");
            }
            Ok(1)
        }
    }
}

async fn run() -> Result<i32, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "-V" || arg == "--version") && args.len() == 1 {
        println!("Jeeves General {VERSION}");
        return Ok(0);
    }
    if args.is_empty() || args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return Ok(0);
    }
    let home = jeeves_home().map_err(|error| error.to_string())?;
    let host = GeneralHost::open(&home).map_err(|error| error.to_string())?;
    let first = args[0].as_str();
    if matches!(
        first,
        "login"
            | "logout"
            | "status"
            | "models"
            | "usage"
            | "sessions"
            | "trace"
            | "evidence"
            | "verify"
            | "stats"
            | "skills"
            | "trust"
            | "mcp"
            | "acp"
            | "doctor"
            | "web"
            | "gc"
            | "update"
            | "check"
    ) {
        return match first {
            "login" => cmd_login(&host, &args[1..]).await,
            "logout" => cmd_logout(&host, &args[1..]),
            "status" => cmd_status(&host).await,
            "models" => cmd_models(&host, &args[1..]).await,
            "usage" => cmd_usage(&host).await,
            "sessions" => cmd_sessions(&host, &args[1..]).await,
            "evidence" | "verify" => {
                let check = first == "verify";
                if args.len() != if check { 3 } else { 2 } {
                    return Err("usage: agent-general evidence ID | verify ID 'COMMAND'".into());
                }
                let id = find_session(&host.list_sessions().await?, &args[1])?.id;
                let changes = host.evidence(&id).await?;
                if !check {
                    println!("{changes}");
                    return Ok(0);
                }
                let revision = changes["revision"].as_str().ok_or("No checkable turn.")?;
                let result = host.verify(&id, revision, &args[2]).await?;
                println!("{result}");
                Ok(i32::from(result["verification"] != "passed"))
            }
            "trace" => cmd_trace(&host, &args[1..]).await,
            "stats" => cmd_stats(&host, &args[1..]).await,
            "skills" => cmd_skills(&host),
            "trust" => {
                let (dir, trusted) = match &args[1..] {
                    [dir] if !dir.starts_with('-') => (dir, true),
                    [flag, dir] if flag == "--deny" => (dir, false),
                    _ => return Err("usage: agent-general trust [--deny] DIR".into()),
                };
                host.set_project_trust(std::path::Path::new(dir), trusted)?;
                println!("Project instructions enabled: {trusted}");
                Ok(0)
            }
            "mcp" => cmd_mcp(&host, &args[1..]).await,
            "acp" => general_acp::serve(host).await,
            "doctor" => cmd_doctor(&host),
            "web" => general_web::serve(&host, &args[1..]).await,
            "gc" => cmd_gc(&host, &args[1..]).await,
            "update" => cmd_update(&host, &args[1..]),
            "check" => cmd_check(&host, &args[1..]).await,
            _ => unreachable!(),
        };
    }
    let parsed = parse_root(&args)?;
    apply_overrides(&host, &parsed)?;
    let cwd = match &parsed.cwd {
        Some(path) => path.clone(),
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    let cwd = cwd
        .canonicalize()
        .map_err(|error| format!("workspace {} is unavailable: {error}", cwd.display()))?;
    if !cwd.is_dir() {
        return Err("workspace must be a directory".to_owned());
    }

    let session = if let Some(resume) = &parsed.resume {
        let sessions = host.list_sessions().await?;
        let meta = match resume {
            Some(prefix) => find_session(&sessions, prefix)?,
            None => sessions
                .into_iter()
                .filter(|meta| meta.cwd == cwd.to_string_lossy())
                .max_by_key(|meta| meta.updated_at)
                .ok_or_else(|| "No session to resume in this folder.".to_owned())?,
        };
        if parsed.fork {
            host.fork_session(&meta.id).await?
        } else {
            host.session(&meta.id).await?
        }
    } else if parsed.cont {
        let meta = host
            .latest_session_for(&cwd)
            .await?
            .ok_or_else(|| "No session to continue in this folder.".to_owned())?;
        if parsed.fork {
            host.fork_session(&meta.id).await?
        } else {
            host.session(&meta.id).await?
        }
    } else {
        let shell = if parsed.isolated {
            ShellMode::Isolated
        } else {
            ShellMode::Native
        };
        host.create_session_with_shell(&cwd, None, shell).await?
    };
    if parsed.isolated && session.meta.shell != ShellMode::Isolated {
        return Err("This is a native session. Start a new isolated session.".into());
    }

    if has_overrides(&parsed) && (parsed.resume.is_some() || parsed.cont) {
        let provider = validate_overrides(&parsed)?;
        host.update_session_config(&session.meta.id, |config| {
            apply_config_args(config, &parsed, provider);
        })
        .await?;
    }
    if let Some(task) = parsed.task {
        headless(&host, &session.meta.id, &task, parsed.json).await
    } else {
        general_tui::run(host, session.meta.id, parsed.first_message).await
    }
}

fn main() {
    #[tokio::main]
    async fn entry() -> i32 {
        match run().await {
            Ok(code) => code,
            Err(message) => {
                eprintln!("{message}");
                2
            }
        }
    }
    std::process::exit(entry());
}

#[cfg(test)]
mod service_preset_tests {
    use super::*;

    #[test]
    fn resolves_cloud_service_placeholders() {
        let azure = service_login_spec("azure").unwrap();
        let base = resolve_service_base(azure.3.unwrap(), None, Some("My-Resource"), None).unwrap();
        assert_eq!(base, "https://my-resource.openai.azure.com/openai/v1");
        assert!(resolve_service_base(azure.3.unwrap(), None, None, None).is_err());
        assert!(resolve_service_base(azure.3.unwrap(), None, Some("../bad"), None).is_err());
        let bedrock = service_login_spec("bedrock").unwrap();
        let base = resolve_service_base(bedrock.3.unwrap(), Some("us-east-1"), None, None).unwrap();
        assert_eq!(
            base,
            "https://bedrock-runtime.us-east-1.amazonaws.com/anthropic/v1"
        );
        assert!(
            resolve_service_base(bedrock.3.unwrap(), Some("not a region"), None, None).is_err()
        );
        assert!(service_login_spec("kimi").is_some());
        assert!(service_login_spec("qwen-cn").is_some());
        assert!(service_login_spec("minimax").is_some());
    }
}
