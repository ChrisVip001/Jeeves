use crate::delivery_format::DeliveryFormat;
use std::fs;

#[test]
fn named_outputs_keep_their_own_templates() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("alpha.txt"), "Site: east\n").unwrap();
    fs::write(root.path().join("beta.txt"), "Count: two\n").unwrap();
    let contract = DeliveryFormat::from_request("Create `alpha.txt` and `beta.txt`.\n\nIn alpha include a line `Site: ID TIME`. In beta include a line `Count: N`.").unwrap();
    let issues = contract.inspect(root.path()).unwrap();
    assert_eq!(issues.len(), 1);
    assert!(issues["alpha.txt"][0].contains("Site: ID TIME"));
    fs::write(root.path().join("alpha.txt"), "Site: east 14:32\n").unwrap();
    assert!(contract.inspect(root.path()).unwrap().is_empty());
}

#[test]
fn examples_inputs_and_ambiguous_targets_do_not_bind() {
    for request in [
        "Read `notes.txt` with a line `When: ID TIME`.",
        "Write `doc.md`. For example, one line could be `When: ID TIME`.",
        "Write `a.md` and `b.md` with a line `When: ID TIME`.",
        "Write `doc.md`. Read `input.dat` with a line `When: ID TIME`.",
        "Write `doc.md`.\n```\nInclude a line `When: ID TIME`.\n```",
        "Write `../elsewhere.txt` with a line `When: ID TIME`.",
    ] {
        assert!(DeliveryFormat::from_request(request).is_none(), "{request}");
    }
}

#[test]
fn required_json_keys_allow_other_data_and_null_values() {
    let root = tempfile::tempdir().unwrap();
    let contract =
        DeliveryFormat::from_request("Save `out.json` with required keys `name` and `total`.")
            .unwrap();
    assert!(contract.inspect(root.path()).unwrap()["out.json"][0].contains("missing"));
    fs::write(root.path().join("out.json"), r#"{"name":null}"#).unwrap();
    assert_eq!(
        contract.inspect(root.path()).unwrap()["out.json"],
        ["expected JSON object key `total`"]
    );
    fs::write(
        root.path().join("out.json"),
        r#"{"name":null,"total":0,"extra":true}"#,
    )
    .unwrap();
    assert!(contract.inspect(root.path()).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn an_outside_symlink_is_ineligible_for_repair() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.path().join("brief.txt")).unwrap();
    let contract =
        DeliveryFormat::from_request("Write `brief.txt` with a line `Site: ID TIME`.").unwrap();
    assert!(contract.inspect(root.path()).is_err());
}
