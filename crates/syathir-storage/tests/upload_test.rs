use syathir_storage::{Storage, UploadedFile};
use tempfile::tempdir;

#[tokio::test]
async fn test_uploaded_file_validation_and_storage() {
    let tmp = tempdir().unwrap();
    let storage = Storage::with_local(tmp.path());

    let file = UploadedFile::new(
        "avatar",
        "profile.PNG",
        Some("image/png".to_string()),
        b"dummy image bytes".to_vec(),
    );

    assert_eq!(file.field_name(), "avatar");
    assert_eq!(file.original_name(), "profile.PNG");
    assert_eq!(file.extension(), Some("png".to_string()));
    assert_eq!(file.size(), 17);

    // Validation
    assert!(file.validate_max_size(100).is_ok());
    assert!(file.validate_max_size(10).is_err());

    assert!(file.validate_extensions(&["jpg", "png", "webp"]).is_ok());
    assert!(file.validate_extensions(&["pdf", "docx"]).is_err());

    assert!(file.validate_mime_types(&["image/png"]).is_ok());
    assert!(file.validate_mime_types(&["application/pdf"]).is_err());

    // Storage
    let saved_path = file
        .store("local", "uploads/avatars", &storage)
        .await
        .unwrap();
    assert!(saved_path.starts_with("uploads/avatars/"));
    assert!(saved_path.ends_with(".png"));

    let disk = storage.disk("local").unwrap();
    assert!(disk.exists(&saved_path).await.unwrap());
    let retrieved = disk.get(&saved_path).await.unwrap();
    assert_eq!(retrieved, b"dummy image bytes");
}
