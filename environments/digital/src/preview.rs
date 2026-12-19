//! Provider overflow recovery for complete, retrievable stdout previews.
/// For a provider-confirmed overflow only. Never rewrite effects, failures,
/// opaque results, or the evidence reference used to retrieve the full log.
pub fn overflow_preview(output: &str) -> Option<String> {
    let (header, body) = output.split_once('\n').unwrap_or((output, ""));
    let n = header
        .strip_prefix("exit 0 $JEEVES_OUTPUTS/")?
        .strip_suffix("/{stdout,stderr}")?;
    if n.parse::<usize>().ok()? == 0
        || (!body.is_empty() && !body.starts_with("stdout\n") && !body.starts_with("stdout ("))
        || body.contains("\nstderr")
    {
        return None;
    }
    if output.len() <= 512 {
        return Some(output.to_owned());
    }
    Some(format!(
        "{header}\n[{} bytes of preview omitted]",
        body.len()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_only_shortens_complete_retrievable_stdout() {
        let header = "exit 0 $JEEVES_OUTPUTS/3/{stdout,stderr}";
        let output = format!("{header}\nstdout\n{}", "data".repeat(160));
        let reduced = overflow_preview(&output).unwrap();
        assert!(reduced.starts_with(header) && reduced.len() < output.len());
        for item in [
            output.replace("exit 0", "exit 1"),
            format!("{header}\nChanged: M x\nstdout\nabc"),
            format!("{output}\nstderr\nerror"),
            "unconfirmed".into(),
            output.replace("/3/", "/../"),
        ] {
            assert_eq!(overflow_preview(&item), None);
        }
    }
}
