use jeeves_physical::{
    DEVICE,
    qualification::{Archive, Lockout, Review, Site, lockout},
};

#[test]
fn even_a_complete_device_record_cannot_enable_hardware() {
    let site = Site {
        device: "fixture".into(),
        device_version: "1".into(),
        site: "fixture-site".into(),
        scope: "review".into(),
        policy_version: "v1".into(),
        control_version: "v2".into(),
    };
    let mut record = Review {
        assessed: site.clone(),
        independent_stop: "stop-review".into(),
        takeover_owner: "owner".into(),
        site_authorization: "approval-reference".into(),
        field_evidence: "evidence-reference".into(),
    };
    assert_eq!(lockout(&site, None), Lockout::MissingReview);
    assert_eq!(lockout(&site, Some(&record)), Lockout::HardwareDisabled);
    let mut changed = site.clone();
    changed.control_version = "v3".into();
    assert_eq!(lockout(&changed, Some(&record)), Lockout::Reassess);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("reviews");
    let archive = Archive::open(&file).unwrap();
    assert_eq!(archive.status(&site).unwrap(), Lockout::MissingReview);
    assert_eq!(
        archive.record(&site, record.clone()).unwrap(),
        Lockout::HardwareDisabled
    );
    assert_eq!(
        Archive::open(&file).unwrap().status(&changed).unwrap(),
        Lockout::Reassess
    );
    let mut newer = record.clone();
    newer.assessed = changed.clone();
    assert!(archive.record(&changed, newer.clone()).is_err());
    newer.field_evidence = "new-record".into();
    assert_eq!(
        archive.record(&changed, newer).unwrap(),
        Lockout::HardwareDisabled
    );
    assert_eq!(
        archive.record(&site, record.clone()).unwrap(),
        Lockout::Reassess
    );
    let mut other = site.clone();
    other.device = "other".into();
    assert_eq!(archive.status(&other).unwrap(), Lockout::MissingReview);
    record.field_evidence = DEVICE.into();
    assert_eq!(
        archive.record(&site, record.clone()).unwrap(),
        Lockout::Simulation
    );
    assert_eq!(archive.status(&site).unwrap(), Lockout::Reassess);
    assert_eq!(lockout(&site, Some(&record)), Lockout::Simulation);
    record.site_authorization.clear();
    assert_eq!(lockout(&site, Some(&record)), Lockout::Incomplete);
}
