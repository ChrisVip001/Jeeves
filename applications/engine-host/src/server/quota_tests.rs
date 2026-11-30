use super::*;

#[test]
fn nested_files_are_counted_and_a_missing_directory_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), vec![0u8; 100]).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/b"), vec![0u8; 50]).unwrap();
    assert_eq!(dir_bytes(dir.path()), 150);
    assert_eq!(dir_bytes(&dir.path().join("absent")), 0);
}

#[tokio::test]
async fn the_cap_refuses_only_once_reached_and_zero_means_none() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("big"), vec![0u8; 1024 * 1024]).unwrap();
    let refused = check(dir.path().to_path_buf(), 1).await.unwrap_err();
    assert!(refused.contains("limit 1 MB"), "{refused}");
    assert!(check(dir.path().to_path_buf(), 2).await.is_ok());
    assert!(check(dir.path().to_path_buf(), 0).await.is_ok());
}
