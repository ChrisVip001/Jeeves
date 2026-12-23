//! Deterministic shell analysis for risk approval, user deny rules and the
//! non-bypassable hardline safety floor. This is not a sandbox: it only
//! improves which commands need a human and refuses a small set outright.
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Analysis {
    pub words: Vec<String>,
    pub opaque: bool,
}

/// Lex shell words without executing anything. Quotes and backslashes are
/// removed, separators split words, and unbalanced quoting is reported opaque.
pub fn analyze(command: &str) -> Analysis {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let push = |word: &mut String, words: &mut Vec<String>| {
        if !word.is_empty() {
            words.push(std::mem::take(word));
        }
    };
    for ch in command.chars() {
        if escaped {
            word.push(ch);
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    word.push(ch);
                }
            }
            Some('"') => match ch {
                '"' => quote = None,
                '\\' => escaped = true,
                _ => word.push(ch),
            },
            Some(_) => {}
            None => match ch {
                '\\' => escaped = true,
                '\'' | '"' => quote = Some(ch),
                c if c.is_whitespace() || ";|&()<>\n".contains(c) => push(&mut word, &mut words),
                c => word.push(c),
            },
        }
    }
    let opaque = quote.is_some() || escaped;
    push(&mut word, &mut words);
    Analysis { words, opaque }
}

fn lower_words(words: &[String]) -> Vec<String> {
    words.iter().map(|word| word.to_ascii_lowercase()).collect()
}

fn has_word(words: &[String], needles: &[&str]) -> bool {
    words.iter().any(|word| {
        needles.iter().any(|needle| {
            word == needle || word.rsplit('/').next().is_some_and(|base| base == *needle)
        })
    })
}

/// Commands whose text cannot be safely classified still require a human in
/// guarded approval mode; they are not silently treated as ordinary commands.
pub fn sensitive(command: &str) -> bool {
    const EFFECTS: &[&str] = &[
        "rm",
        "rmdir",
        "unlink",
        "shred",
        "trash",
        "-delete",
        "truncate",
        "drop",
        "sudo",
        "doas",
        "su",
        "chown",
        "chmod",
        "dd",
        "mkfs",
        "diskutil",
        "shutdown",
        "reboot",
        "ssh",
        "scp",
        "rsync",
        "sftp",
        "sendmail",
        "mail",
        "mailx",
        "osascript",
        "deploy",
        "publish",
        "destroy",
        "push",
        "--force",
        "--hard",
        "eval",
        "curl",
        "wget",
        "gh",
        "kubectl",
        "terraform",
        "aws",
        "gcloud",
        "az",
        "docker",
        "mcp",
    ];
    const GIT_CHANGES: &[&str] = &[
        "reset", "clean", "restore", "checkout", "rebase", "revert", "merge", "-d",
    ];
    const SCRIPT_EFFECTS: &[&str] = &[
        "shutil.rmtree(",
        ".unlink(",
        "os.remove(",
        "os.system(",
        "subprocess.",
        "requests.post(",
        "send_mail(",
        "smtplib.",
        "fs.rm",
        ">/etc/",
        "> /etc/",
    ];
    let parsed = analyze(command);
    let words = lower_words(&parsed.words);
    let plain = command.replace(['\\', '\'', '"'], "").to_ascii_lowercase();
    // Only the code argument immediately following `-c`/`-e` matters. Variables
    // elsewhere in the command (for example `$JEEVES_EXECUTABLE` or a `$tmp`
    // path interpolated into literal Python code) do not make the code dynamic.
    let dynamic_exec = words.iter().enumerate().any(|(index, word)| {
        let interpreter = matches!(
            word.as_str(),
            "bash"
                | "sh"
                | "zsh"
                | "dash"
                | "ksh"
                | "python"
                | "python3"
                | "node"
                | "ruby"
                | "perl"
        );
        if !interpreter {
            return false;
        }
        let Some(flag) = words
            .iter()
            .enumerate()
            .skip(index + 1)
            .find(|(_, word)| *word == "-c" || *word == "-e")
            .map(|(flag, _)| flag)
        else {
            return false;
        };
        words
            .get(flag + 1)
            .is_some_and(|code| code.starts_with('$') || code.contains("$(") || code.contains('`'))
    });
    let assignment_effect = words.iter().any(|word| {
        word.split_once('=').is_some_and(|(name, value)| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
                && has_word(&[value.to_owned()], EFFECTS)
        })
    });
    parsed.opaque
        || dynamic_exec
        || assignment_effect
        || has_word(&words, EFFECTS)
        || (has_word(&words, &["git"]) && has_word(&words, GIT_CHANGES))
        || SCRIPT_EFFECTS.iter().any(|sig| plain.contains(sig))
}

fn normalized(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Explicit user deny rules apply regardless of approval mode or edited text.
pub fn denied(command: &str, deny_commands: &[String]) -> bool {
    let command = normalized(command).to_ascii_lowercase();
    let parsed = lower_words(&analyze(command.as_str()).words);
    deny_commands.iter().any(|rule| {
        let rule = normalized(rule).to_ascii_lowercase();
        if rule.is_empty() {
            return false;
        }
        let rule_words: Vec<String> = rule.split_whitespace().map(str::to_owned).collect();
        // Prefix semantics: "touch denied" covers "touch denied.txt".
        // Word-prefix matching also catches quoting/whitespace normalisation.
        command.starts_with(&rule)
            || (parsed.len() >= rule_words.len()
                && parsed
                    .iter()
                    .zip(&rule_words)
                    .all(|(word, prefix)| word.starts_with(prefix)))
    })
}

/// A small floor that approval cannot override: wiping Jeeves account data,
/// overwriting the running binary, raw block-device writes and filesystem
/// destruction of root/home.
pub fn hardline(command: &str, home: &Path, executable: Option<&Path>) -> Option<&'static str> {
    let parsed = analyze(command);
    let words = lower_words(&parsed.words);
    let lower = command.to_ascii_lowercase();
    let destructive = has_word(
        &words,
        &[
            "rm",
            "rmdir",
            "shred",
            "truncate",
            "dd",
            "mkfs",
            "mkfs.ext4",
            "diskutil",
            "wipefs",
        ],
    ) || (has_word(&words, &["sed"]) && has_word(&words, &["-i", "-i.bak"]))
        || has_word(&words, &["mv", "cp", "tee", "install"]);
    let write_shell = lower.contains('>')
        || lower.contains("| tee ")
        || lower.contains("shutil.rmtree")
        || lower.contains("os.remove(")
        || lower.contains(": >");
    let home_text = home.to_string_lossy();
    let home_vars = ["$jeeves_home", "${jeeves_home}"];
    let touches_home = lower.contains(&home_text.to_ascii_lowercase())
        || home_vars.iter().any(|var| lower.contains(var));
    if touches_home && (destructive || write_shell) {
        return Some("commands cannot modify Jeeves account storage");
    }
    if let Some(executable) = executable {
        let exe = executable.to_string_lossy().to_ascii_lowercase();
        if !exe.is_empty() && lower.contains(&exe) && (destructive || write_shell) {
            return Some("commands cannot overwrite the running Jeeves executable");
        }
    }
    let raw_device = lower.contains("/dev/sd")
        || lower.contains("/dev/disk")
        || lower.contains("/dev/rdisk")
        || lower.contains("/dev/nvme")
        || lower.contains("/dev/hd");
    if raw_device && (destructive || write_shell) {
        return Some("commands cannot write raw block devices");
    }
    if lower.contains("--no-preserve-root")
        || (has_word(&words, &["rm"])
            && has_word(&words, &["-rf", "-fr", "-r", "-f"])
            && words.iter().any(|w| w == "/" || w == "/*"))
        || has_word(&words, &["mkfs", "mkfs.ext4", "wipefs"])
    {
        return Some("filesystem destruction requires manual recovery outside Jeeves");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_and_obfuscated_words_are_still_classified() {
        assert!(sensitive("r''m -rf build"));
        assert!(sensitive("x=rm; $x build"));
        assert!(sensitive("git reset --hard HEAD"));
        assert!(!sensitive("printf hello"));
        assert!(sensitive("echo 'unterminated"));
        assert!(sensitive("bash -c \"$CMD\""));
        assert!(sensitive("grep -n 'rm' src/main.rs || true"));
        assert!(!sensitive(
            "tmp=$(mktemp -d); python -c \"from django import x; print('$tmp')\""
        ));
        assert!(!sensitive(
            "$JEEVES_EXECUTABLE read-public URL | python -c \"print('$tag')\""
        ));
    }

    #[test]
    fn deny_rules_match_normalized_command_prefixes() {
        let deny = vec!["rm -rf".to_owned(), "curl --upload".to_owned()];
        assert!(denied("  rm   -rf   build ", &deny));
        assert!(denied("RM -rf build", &deny));
        assert!(denied("touch denied.txt", &["touch denied".to_owned()]));
        assert!(!denied("rm build", &deny));
        assert!(!denied("printf rm", &deny));
    }

    #[test]
    fn hardline_blocks_account_storage_and_raw_devices_but_allows_reads() {
        let home = Path::new("/tmp/jeeves-home");
        assert!(hardline("rm -rf /tmp/jeeves-home/general", home, None).is_some());
        assert!(
            hardline(
                ": > $JEEVES_HOME/general/sessions/x/session.json",
                home,
                None
            )
            .is_some()
        );
        assert!(hardline("dd if=/dev/zero of=/dev/sda", home, None).is_some());
        assert!(hardline("mkfs.ext4 /dev/sdb", home, None).is_some());
        assert!(hardline("rm -rf /", home, None).is_some());
        assert!(hardline("ln -s /tmp/jeeves-home", home, None).is_none());
        assert!(
            hardline(
                "grep -n fact /tmp/jeeves-home/general/sessions/x/archive/a.json",
                home,
                None
            )
            .is_none()
        );
        assert!(
            hardline(
                "sed -n '1,20p' $JEEVES_HOME/general/sessions/x/session.json",
                home,
                None
            )
            .is_none()
        );
        assert!(hardline("printf done", home, Some(Path::new("/tmp/bin/jeeves"))).is_none());
        assert!(
            hardline(
                "cp new /tmp/bin/jeeves",
                home,
                Some(Path::new("/tmp/bin/jeeves"))
            )
            .is_some()
        );
    }
}
