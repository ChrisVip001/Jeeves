use chrono::Local;

/// The thin soul: for models that already know how to be an assistant. The same text as
/// `docs/design/voice.zh.md` §6 — change one, change both.
pub const THIN_SOUL: &str = include_str!("../../../profiles/personas/jeeves-thin.zh.md");

/// The full soul: the thin one plus a short addendum for local models that need things spelled
/// out. Every line of the thin text still applies; the addendum only adds habits.
pub const DEFAULT_SOUL: &str = include_str!("../../../profiles/personas/jeeves.zh.md");

/// SHA-256 of each retired built-in persona after trimming its outer whitespace.
const RETIRED_SOUL_DIGESTS: [&str; 14] = [
    "c368eb87e111705db37f6b94dbf9b4f6f63c16e7a68a3ac03d79f4410197719a",
    "78bbc8e4c86df1f70e47592e847b48b5ab7ba829d08e5d8fd6a58359587f63eb",
    "18d1a43c042edcc4f076764b0e9e0b65f4e0da86019eb245aade3fa6adacbc55",
    "af2247bbb9fdbb3655c1839167590afb72d5d9e2ca6a6239bcfd9ae9109aeb77",
    "32e27e809bc97e27e734c862e157811dc2a15d2a522b423ff43028894e6f079a",
    "6655de04032888b7dd71fd0065e765b3ffe2465974afa7071cef6a414d757b67",
    "513d631ba91678cdb6a28acf48ed3f74942048c6b1c10f0c36a2092a5eb912be",
    "d371da4f43a9e08c228afa9d646e26074ab5cccaaefb7f668828960b2857d116",
    "ab4802fa419453377ca049c0908945fa97a13e871c101e6587560eb24ab0a352",
    "eeb3a0b7ff659d2b31db996a529bea76289ed83c0262d0b2cd6b02c3c5e80be5",
    "3e313ad75f2fef4eb785030da3b4298979291c11245fb8eff6259007f38f340d",
    "d196bd250ecbf5b7fce9527046052c9d482fd9eeb0c0f5836c2807a98a83ef4b",
    "7c3db0ab99df3547dc3f4beea61beb74d83c0c3820cb6709d84a3e77f5cfd9a0",
    "c0db2c6c00c97a3221228d100ff161a5dda85af113066e166f0e162494359f49",
];

pub const CONVERSATION_RULES: &str = "Conversation grounding:
- Claim prior recall only when supplied history or retrieved records support it; otherwise say what is missing.
- Historical tool failures are past observations, not current capability status: judge availability from the current tools and permissions, and name the one operation that failed instead of generalizing.
- In history, [tools used: …] lines record calls from earlier turns. Present a result as freshly checked only if a call in this turn returned it. Reuse values the user explicitly keeps without rechecking; attribute earlier results to the earlier turn when attribution is requested or material. A call that failed without changing anything may be retried; ask again for a denied approval only when the user asks again; when an earlier partial effect is unknown, check it first. When the user asks you to act now, the work stays in this conversation, you have the tool and the target is clear, make the call; the Runtime asks for any approval it needs. If you do not make the call, say it was not run.
- Respect requests to just listen. Do not present inferred diagnoses or causes of feelings as facts, claim human feelings, or promise continuous availability.";

/// Does this model get the thin soul?
///
/// `auto` treats the hosted vendors as strong and the local ones (ollama / LM Studio) as
/// the ones that need scaffolding — the honest ceiling of what we know without asking the
/// catalog for a parameter count it does not carry. `thin` / `full` override it outright,
/// and `Settings::validate` rejects anything else at startup.
pub fn thin_soul_for(mode: &str, provider: &str) -> bool {
    match mode {
        "thin" => true,
        "full" => false,
        _ => !matches!(provider, "ollama" | "lmstudio"),
    }
}

/// SOUL.md is the user-editable persona file, created on first run.
///
/// Editing it changes who Jeeves is — the plainest form of procedural memory. So the file
/// wins: a soul the user wrote is returned as-is, whatever the mode says. The mode only
/// decides which built-in text seeds the file and what an **untouched** default becomes —
/// detecting the default by content, because "you never edited this" is exactly the case
/// where a shorter prompt is a pure win, and overwriting an edited file would be theft.
pub fn load_soul(home: &std::path::Path, thin: bool) -> String {
    let path = home.join("SOUL.md");
    let seed = if thin { THIN_SOUL } else { DEFAULT_SOUL };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            let _ = std::fs::write(&path, seed);
            return seed.to_string();
        }
    };
    let untouched = [DEFAULT_SOUL, THIN_SOUL]
        .iter()
        .any(|built_in| text.trim() == built_in.trim())
        || RETIRED_SOUL_DIGESTS
            .contains(&jeeves_state::ledger::digest_of(text.trim().as_bytes()).as_str());
    if untouched {
        if text.trim() != seed.trim() {
            let _ = std::fs::write(&path, seed);
        }
        return seed.to_string();
    }
    text
}

/// Every section the system prompt can carry, in one place.
///
/// A struct, not nine positional arguments: the order used to be the only thing keeping
/// "memory" and "memory_index" apart, and the split below turns on knowing exactly which
/// sections are stable — a named field makes that a refactor, not a hunting trip through
/// call sites.
pub struct PromptParts<'a> {
    pub soul: &'a str,
    pub model: &'a str,
    pub provider: &'a str,
    pub memory: &'a str,
    pub memory_index: Option<&'a str>,
    /// Every skill's name plus its one-line description — small enough to ride along on
    /// every turn, so the model **chooses** a skill instead of hoping a keyword hits.
    pub skill_index: Option<&'a str>,
    /// The bodies of the skills whose trigger fired this turn (`$name` or a keyword match).
    pub skills: &'a str,
    pub todo: Option<&'a str>,
    pub summary: Option<&'a str>,
    /// The repository's own conventions (`AGENTS.md` upwards from the working directory).
    /// Sits in the dynamic half: it changes when the human switches project, not per turn,
    /// but it must not be part of the cached stable prefix either.
    pub instructions: Option<&'a str>,
    /// What this machine **cannot** do right now (no shell, no file writes). Said once per
    /// turn, in the prompt, because the alternative is the model discovering it by trial:
    /// a turn asked to clean up calendar events had no shell and no delete tool, so it spent
    /// eight iterations reading this repository's docs to find out where events live.
    pub capabilities: Option<&'a str>,
}

/// The system prompt cut in two at the cache boundary.
///
/// `stable` is byte-identical for the whole session (soul + model identity + conversation rules); `tail` is
/// everything that moves — the day, the todo list, memory hits, the skill catalog, the
/// rolling summary. Providers that want an explicit cache boundary (Anthropic) mark the
/// end of `stable`; the ones with automatic prefix caching simply need `stable` never to
/// move. Putting the clock in `tail` is the whole reason it is day-granular there: a
/// minute-level timestamp would invalidate the prefix sixty times an hour.
pub struct SystemPrompt {
    pub stable: String,
    pub tail: String,
}

impl SystemPrompt {
    /// One string, prefix first — for anyone who only wants to assert on the whole text
    /// (`full_turn` and the subagent pass the two halves through separately, so the cache
    /// boundary survives).
    pub fn full(&self) -> String {
        if self.tail.is_empty() {
            self.stable.clone()
        } else {
            format!("{}\n{}", self.stable, self.tail)
        }
    }
}

/// What this machine cannot do right now, phrased as an instruction.
///
/// Two switches decide it, and both are off by default: `runtime.exec_enabled` (shell) and `runtime.write_enabled`
/// (files). Without a line like this the model has no way to tell "the tool is missing" from
/// "I have not found the right tool yet" — it reads directories, greps docs and spends the
/// budget. Both Claude Code and Codex put their permission scope in the prompt for the same
/// reason; the difference is that theirs usually says *what is allowed*.
///
/// `None` when nothing is missing: the common case stays free.
pub fn capability_note(
    settings: &jeeves_config::Settings,
    tools_available: bool,
) -> Option<String> {
    if !tools_available {
        return Some("No tools are available for this turn. Tool references elsewhere do not grant access. Reply in plain text using the supplied context; explain when missing tools prevent verification. Do not emit tool-call syntax or claim a lookup or action occurred.".into());
    }
    let vault = vault_note(settings);
    let mut missing: Vec<&str> = Vec::new();
    if !settings.exec_enabled {
        missing.push("- running commands (shell) — off until the user turns it on in Settings (or sets `runtime.exec_enabled=1`)");
    }
    if !settings.write_enabled {
        missing.push("- writing or editing files — off until the user turns it on in Settings (or sets `runtime.write_enabled=1`)");
    }
    if missing.is_empty() {
        return vault;
    }
    let mut note = format!(
        "What this machine cannot do right now:\n{}\nIf a request needs one of these, say so in one sentence and stop — do not approximate it with the tools you do have, and do not go reading source code to find a workaround.",
        missing.join("\n")
    );
    if !settings.exec_enabled {
        note.push_str("\nFile-name and text searches do not require a shell.");
    }
    if let Some(vault) = vault {
        note.push_str("\n\n");
        note.push_str(&vault);
    }
    Some(note)
}

/// Which stored credentials a command may use. **Names only**: the values are injected into the one
/// process and scrubbed from its output, so the model can use a credential and never read it.
fn vault_note(settings: &jeeves_config::Settings) -> Option<String> {
    if !settings.exec_enabled {
        return None;
    }
    let names = jeeves_config::vault::names(&settings.home);
    if names.is_empty() {
        return None;
    }
    let vars: Vec<String> = names
        .iter()
        .map(|n| format!("${}{n}", jeeves_config::vault::ENV_PREFIX))
        .collect();
    Some(format!(
        "Stored credentials the owner lets commands use: {}. Reference them as environment variables in authorized shell commands (e.g. `curl -H \"Authorization: Bearer $JEEVES_SECRET_NAME\" ...`). You cannot read their values and must never try to print them; the output is scrubbed.",
        vars.join(", ")
    ))
}

/// The minute a message was sent, put in front of the live ask. The system prompt carries only
/// the day so its cached prefix holds; "in two hours" or a `run_at` needs the minute, and it
/// rides on the one message that is new this turn. Stored history keeps the bare text.
pub fn sent_stamp(now: chrono::DateTime<Local>) -> String {
    format!(
        "[Sent {} ({}), UTC{}]",
        now.format("%Y-%m-%d %H:%M"),
        now.format("%A"),
        now.format("%:z")
    )
}

const CAPABILITY_USE: &str = concat!(
    "\nCapability use: when the user changes a target or asks for a fresh lookup, read that source in this turn. ",
    "Earlier tool summaries are leads. Retain facts the user explicitly carries forward. ",
    "Check the tools and Skill/MCP catalogs before declaring a capability missing. Compose existing tools first. ",
    "For an outstanding requirement that existing tools cannot meet, a permitted workspace script runs under the same sandbox and approvals; ",
    "it cannot grant access, invent credentials, install global extensions or register tasks."
);

pub fn build_system(parts_in: PromptParts<'_>) -> SystemPrompt {
    let PromptParts {
        soul,
        model,
        provider,
        memory,
        memory_index,
        skill_index,
        skills,
        todo,
        summary,
        instructions,
        capabilities,
    } = parts_in;
    let now = Local::now();
    let stable = format!(
        "{soul}\nYour model: you are running on '{model}' via the '{provider}' provider, inside Jeeves, an open-source personal assistant.\n{CONVERSATION_RULES}{CAPABILITY_USE}"
    );

    let mut parts = vec![format!(
        "\nRight now it is {} ({}, UTC{})",
        now.format("%A, %Y-%m-%d"),
        now.format("%Z"),
        now.format("%:z")
    )];
    if let Some(capabilities) = capabilities {
        parts.push(format!("\n{capabilities}"));
    }
    if let Some(todo) = todo {
        parts.push(format!("\n{todo}"));
    }
    if !memory.is_empty() {
        parts.push(format!("\nRelevant memory:\n{memory}"));
    }
    if let Some(index) = memory_index
        && !index.trim().is_empty()
    {
        parts.push(format!("\nMemory library (catalog):\n{index}"));
    }
    if let Some(index) = skill_index
        && !index.trim().is_empty()
    {
        parts.push(format!(
            "\nSkills (catalog of available procedures):\n{index}"
        ));
    }
    if !skills.is_empty() {
        parts.push(format!("\nRelevant skill instructions:\n{skills}"));
    }
    if let Some(instructions) = instructions {
        parts.push(instructions.to_string());
    }
    if let Some(section) = summary.and_then(jeeves_memory::compaction::summary_section) {
        parts.push(section);
    }
    SystemPrompt {
        stable,
        tail: parts.join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_prompt_grounds_tool_results_in_current_turn_calls() {
        let prompt = build_system(PromptParts {
            soul: "A custom persona.",
            model: "test-model",
            provider: "mock",
            memory: "",
            memory_index: None,
            skill_index: None,
            skills: "",
            todo: None,
            summary: None,
            instructions: None,
            capabilities: None,
        })
        .full();
        let rule = prompt
            .lines()
            .find(|line| line.contains("lines record calls from earlier turns"))
            .expect("the system prompt must explain historical tool calls");
        assert!(rule.contains("a call in this turn returned it"), "{rule}");
        assert!(rule.contains("attribute earlier results"), "{rule}");
        assert!(
            rule.contains("failed without changing anything may be retried"),
            "{rule}"
        );
        assert!(
            rule.contains("partial effect is unknown, check it first"),
            "{rule}"
        );
        assert!(
            rule.contains("the work stays in this conversation"),
            "{rule}"
        );
    }

    #[test]
    fn the_built_in_personas_only_forbid_redoing_calls_that_took_effect() {
        use super::{DEFAULT_SOUL, THIN_SOUL};
        for soul in [THIN_SOUL, DEFAULT_SOUL] {
            let line = soul
                .lines()
                .find(|line| line.contains("[tools used: ...]"))
                .expect("each persona explains the history footer");
            assert!(line.contains("已经生效的不要重做"), "{line}");
            assert!(line.contains("对方拒绝过的不要再申请"), "{line}");
        }
    }

    #[test]
    fn the_system_prompt_carries_the_catalog_not_the_pages() {
        let catalog = "# Memory index\n\n2 pages · last updated 2026-11-12T00:00:00Z\n\n- [Alex](alex.md) · person — likes morning meetings\n";
        let with = build_system(PromptParts {
            soul: "You are Jeeves.",
            model: "test-model",
            provider: "mock",
            memory: "",
            memory_index: Some(catalog),
            skill_index: None,
            skills: "",
            todo: None,
            summary: None,
            instructions: None,
            capabilities: None,
        })
        .full();
        assert!(with.contains("Memory library"), "{with}");
        assert!(
            with.contains("[Alex](alex.md)"),
            "the catalog has to go in: {with}"
        );
        assert!(
            !with.contains("read_page"),
            "reader instructions belong to the visible schema: {with}"
        );
        assert!(
            !with.contains("Alice likes"),
            "page bodies must not ride along: {with}"
        );

        let without = build_system(PromptParts {
            soul: "You are Jeeves.",
            model: "test-model",
            provider: "mock",
            memory: "",
            memory_index: Some(""),
            skill_index: None,
            skills: "",
            todo: None,
            summary: None,
            instructions: None,
            capabilities: None,
        })
        .full();
        assert!(
            !without.contains("Memory library"),
            "an empty index takes up no prompt: {without}"
        );
        assert!(
            without.len() < with.len(),
            "the catalog is what makes it longer"
        );
    }

    #[test]
    fn the_thin_soul_trades_scaffolding_for_tokens_and_a_user_edit_wins() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let home = dir.path().to_path_buf();

        let thin = load_soul(&home, true);
        assert!(
            thin.contains("像一个懂行、了解对方的同事"),
            "the thin version has to keep the identity: {thin}"
        );
        assert!(
            !thin.contains("补充说明"),
            "the thin version must not carry the long scaffolding's details: {thin}"
        );

        let full = load_soul(&home, false);
        assert!(
            full.contains("补充说明"),
            "the full seed should carry the complete rules: {full}"
        );

        assert!(full.contains("复杂长任务"));
        assert!(thin.contains("复杂长任务"));
        for seed in [&thin, &full] {
            assert!(seed.contains("日常事务"));
            assert!(seed.contains("整理成要达成的结果"));
        }
        assert_eq!(load_soul(&home, true), thin);
        assert_eq!(std::fs::read_to_string(home.join("SOUL.md")).unwrap(), thin);

        std::fs::write(home.join("SOUL.md"), "Call me captain and nothing else.")
            .expect("write SOUL.md");
        assert_eq!(load_soul(&home, true), "Call me captain and nothing else.");
        assert_eq!(load_soul(&home, false), "Call me captain and nothing else.");
    }

    #[test]
    fn both_previous_default_souls_upgrade_without_overwriting_edits() {
        use super::{DEFAULT_SOUL, THIN_SOUL};

        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("SOUL.md");
        let old_intro = "你是 Jeeves，负责完成复杂长任务的超级个人助理。把用户的目标、约束和交付物贯穿计划、执行和恢复；用可核验的结果说明完成情况。";
        for (thin, seed) in [(true, THIN_SOUL), (false, DEFAULT_SOUL)] {
            let (_, body) = seed.split_once("\n\n").unwrap();
            let old_body = body
            .replace(
                "- 承诺的交付物要真的产出：文件写进磁盘，操作真的执行。说了下一步要做什么，就接着做完，不要停在计划上。核对时以原始要求为准，\"每个\"\"所有\"要逐项对，自己的推断和自造的测试代替不了原始要求。",
                "- 编码类委托中承诺的每项交付物都要写入磁盘，新增的测试文件和修改的代码也不例外；说了\"接下来写测试\"就继续调用工具写完，不要结束回合；运行完验收命令再汇报结果。\n- 文档和注释里的规格优先于自己写的实现和自造测试；\"每个操作\"\"无论哪种情况\"这类全称量词要逐操作枚举核对；自造测试不能替代或推翻原始规格。",
            )
            .replace(
                "动手前想清楚目标和完成的标准。做完后对照标准检查，再汇报。",
                "动手前想清楚目标和完成的标准；做完后对照标准检查，再汇报。\n- 遇到对方没说清楚、又会影响结果的地方，先问一个问题，不要猜。",
            )
            .replace(
                "[tools used: ...] 是你之前做过的调用。已经生效的不要重做；对方拒绝过的不要再申请，除非对方重新要求。",
                "[tools used: ...] 是你之前真正做过的事，不要重做。",
            )
            .replace(
                "一套流程做过不止一次，或者明显会反复用到，做完后主动提议存成 skill：一句话问对方要不要，同意后再写入。不要等对方自己想起来。",
                "想把一套流程存成 skill 之前，先问对方。",
            );
            let retired = format!("{old_intro}\n\n{old_body}");
            assert_ne!(retired, seed);

            let edited = format!("{retired}\n\n称呼我为船长。");
            std::fs::write(&path, &edited).unwrap();
            assert_eq!(load_soul(home.path(), thin), edited);

            std::fs::write(&path, retired).unwrap();
            assert_eq!(load_soul(home.path(), thin), seed);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), seed);
        }
    }

    #[test]
    fn the_stable_prefix_does_not_move_between_turns() {
        let parts = |todo: Option<&'static str>| PromptParts {
            soul: "You are Jeeves.",
            model: "test-model",
            provider: "mock",
            memory: "Alex likes morning meetings",
            memory_index: Some("- [Alex](alex.md) — person"),
            skill_index: Some("- demo — a workflow"),
            skills: "",
            todo,
            summary: None,
            instructions: None,
            capabilities: None,
        };
        let first = build_system(parts(None));
        let second = build_system(parts(Some("## To-do\n- [ ] write tests")));

        assert_eq!(
            first.stable, second.stable,
            "the prefix must be byte-identical across turns"
        );
        assert_ne!(
            first.tail, second.tail,
            "the to-do board changed, so the tail should change"
        );
        assert!(
            first.tail.contains("Right now it is"),
            "the date lives in the tail"
        );
        let now = chrono::Local::now();
        assert!(first.tail.contains(&now.format("%Y-%m-%d").to_string()));
        assert!(!first.tail.contains(&now.format("%H:%M").to_string()));
        assert!(
            first.stable.contains("Capability use:"),
            "static capability guidance belongs in the cached prefix"
        );
        assert!(
        first
            .stable
            .contains("it cannot grant access, invent credentials, install global extensions or register tasks"),
        "the generated-code guardrail must stay in the cached prefix"
    );
        assert!(
            !first.tail.contains("Capability use:"),
            "the tail must not re-send the capability paragraph every round"
        );
    }

    #[test]
    fn the_prompt_says_what_the_machine_cannot_do() {
        let off = jeeves_config::Settings::default();
        assert!(
            !off.exec_enabled && !off.write_enabled,
            "both switches are off by default"
        );

        let note = capability_note(&off, true).expect("with everything off it has to appear");
        assert!(note.contains("runtime.exec_enabled"), "{note}");
        assert!(note.contains("runtime.write_enabled"), "{note}");
        assert!(
            note.contains("say so"),
            "the point is \"if you cannot, say so\": {note}"
        );
        assert!(
            note.contains("File-name and text searches"),
            "no shell is not no search: {note}"
        );

        let half = jeeves_config::Settings {
            exec_enabled: true,
            ..jeeves_config::Settings::default()
        };
        let note = capability_note(&half, true).expect("writing files is missing");
        assert!(
            note.contains("runtime.write_enabled") && !note.contains("runtime.exec_enabled"),
            "{note}"
        );
        assert!(
            !note.contains("no shell") && !note.contains("Searching is not"),
            "with the shell on, the searching aside would only confuse: {note}"
        );

        let full = jeeves_config::Settings {
            exec_enabled: true,
            write_enabled: true,
            ..jeeves_config::Settings::default()
        };
        assert!(
            capability_note(&full, true).is_none(),
            "with both on they must take up no prompt"
        );
    }
}
