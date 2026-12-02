use super::*;

#[test]
fn fetched_classifies_only_complete_bound_page_receipts_as_read() {
    let requested = "https://request.example/original".to_string();
    let effective = "https://source.example/final".to_string();
    assert_eq!(SourceRead::fetched(None), SourceRead::Unbound);
    assert_eq!(
        SourceRead::fetched(Some(&WebReceipt::SearchLeads)),
        SourceRead::Unbound
    );
    assert_eq!(
        SourceRead::fetched(Some(&WebReceipt::Page {
            requested: requested.clone(),
            effective: None,
            complete: true,
        })),
        SourceRead::Unbound
    );
    assert_eq!(
        SourceRead::fetched(Some(&WebReceipt::Page {
            requested: requested.clone(),
            effective: Some(effective.clone()),
            complete: false,
        })),
        SourceRead::Incomplete
    );
    assert_eq!(
        SourceRead::fetched(Some(&WebReceipt::Page {
            requested: requested.clone(),
            effective: Some(effective.clone()),
            complete: true,
        })),
        SourceRead::Read {
            requested: requested.as_str(),
            effective: effective.as_str(),
        }
    );
}
