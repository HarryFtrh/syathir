use super::*;

#[tokio::test]
async fn test_local_disk_prevents_path_traversal() {
    let temp = tempfile::tempdir().unwrap();
    let disk = LocalDisk::new(temp.path());

    assert!(disk.put("documents/hello.txt", b"world").await.is_ok());
    assert!(disk.exists("documents/hello.txt").await.unwrap());
    let content = disk.get("documents/hello.txt").await.unwrap();
    assert_eq!(content, b"world");

    assert!(disk.get("../secret.txt").await.is_err());
    assert!(disk.put("../secret.txt", b"evil").await.is_err());
    assert!(disk.delete("../secret.txt").await.is_err());
    assert!(disk.get("docs/../../secret.txt").await.is_err());

    assert!(disk.get("file\0.txt").await.is_err());
    assert!(disk.put("dir/test\0file", b"bad").await.is_err());
}

#[test]
fn test_s3_config_builder() {
    let config = S3Config::new("my-bucket", "auto", "test-key", "test-secret")
        .endpoint("https://account-id.r2.cloudflarestorage.com")
        .path_style(true);

    assert_eq!(config.bucket, "my-bucket");
    assert_eq!(config.region, "auto");
    assert_eq!(config.access_key, "test-key");
    assert_eq!(config.secret_key, "test-secret");
    assert_eq!(
        config.endpoint.as_deref(),
        Some("https://account-id.r2.cloudflarestorage.com")
    );
    assert!(config.path_style);
}

#[tokio::test]
async fn test_spooled_uploaded_file_cleans_up_temp_file_on_drop() {
    let temp = tempfile::tempdir().unwrap();
    let spool_path = temp.path().join("spooled_upload.tmp");
    std::fs::write(&spool_path, b"spooled-payload").unwrap();
    assert!(spool_path.exists());

    {
        let file = UploadedFile::spooled(
            "document".into(),
            Some("C:\\Users\\admin\\..\\report.pdf".into()),
            Some("application/pdf".into()),
            15,
            spool_path.clone(),
        );
        assert_eq!(file.sanitized_filename(), "report.pdf");
        let cloned = file.clone();
        assert_eq!(cloned.bytes().await.unwrap(), b"spooled-payload");
        assert!(spool_path.exists());
    }

    assert!(
        !spool_path.exists(),
        "spooled temp file must be deleted on drop"
    );
}

#[tokio::test]
async fn test_memory_disk_validates_and_normalizes_paths() {
    let disk = MemoryDisk::default();
    assert!(disk.put("/avatars/user.png", b"img").await.is_err());
    assert!(disk.put("avatars/user.png", b"img").await.is_ok());
    assert!(disk.exists("avatars/user.png").await.unwrap());
    assert_eq!(disk.get("avatars/user.png").await.unwrap(), b"img");
    assert!(disk.put("../evil.txt", b"x").await.is_err());
    assert!(disk.get("../evil.txt").await.is_err());
}

#[tokio::test]
async fn test_uploaded_file_spooled_max_size_and_store_as_traversal_rejection() {
    let temp = tempfile::tempdir().unwrap();
    let spool_path = temp.path().join("oversized.tmp");
    std::fs::write(&spool_path, vec![b'a'; 128]).unwrap();

    let file = UploadedFile::spooled(
        "upload".into(),
        Some("payload.bin".into()),
        None,
        0,
        spool_path,
    );
    assert!(file.validate_max_size(64).is_err());
    assert!(file.validate_max_size(128).is_ok());

    let disk = Disk::new(Arc::new(MemoryDisk::default()));
    assert!(file
        .store_as_on_disk(&disk, "uploads", "../escape.bin")
        .await
        .is_err());
    assert!(file
        .store_as_on_disk(&disk, "../uploads", "ok.bin")
        .await
        .is_err());
    let saved = file
        .store_as_on_disk(&disk, "uploads", "safe.bin")
        .await
        .unwrap();
    assert_eq!(saved, "uploads/safe.bin");
}

#[tokio::test]
async fn test_local_disk_not_found_and_streaming() {
    let temp = tempfile::tempdir().unwrap();
    let disk = LocalDisk::new(temp.path());

    let err = disk.get("missing.txt").await.unwrap_err();
    match err {
        SyathirError::NotFound(msg) => assert!(msg.contains("missing.txt")),
        other => panic!("Expected NotFound, got: {other:?}"),
    }

    disk.put("stream_test.txt", b"hello streaming world!")
        .await
        .unwrap();
    assert_eq!(disk.size("stream_test.txt").await.unwrap(), 22);

    let mut stream = disk.get_stream("stream_test.txt").await.unwrap();
    let mut buf = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut buf)
        .await
        .unwrap();
    assert_eq!(buf, b"hello streaming world!");

    let input_data = b"streaming upload directly to disk";
    let reader = Box::new(std::io::Cursor::new(input_data));
    disk.put_stream("uploaded_stream.txt", reader)
        .await
        .unwrap();
    assert_eq!(
        disk.size("uploaded_stream.txt").await.unwrap(),
        input_data.len() as u64
    );
    let readback = disk.get("uploaded_stream.txt").await.unwrap();
    assert_eq!(readback, input_data);

    let stream_res = disk.get_stream("missing_stream.txt").await;
    assert!(matches!(stream_res, Err(SyathirError::NotFound(_))));
    assert!(matches!(
        disk.size("missing_stream.txt").await,
        Err(SyathirError::NotFound(_))
    ));
}

#[test]
fn test_storage_url_and_mime_type_detection() {
    let mem = Disk::new(Arc::new(MemoryDisk::default()));

    assert_eq!(
        mem.url("avatars/user.png").unwrap(),
        "/storage/avatars/user.png"
    );

    assert!(mem.url("../secret.key").is_err());

    assert!(mem.url("env~1").is_err());
    assert!(mem.url("sub/git~1/config").is_err());

    let cdn_disk = mem.with_base_url("https://cdn.example.com/assets/");
    assert_eq!(
        cdn_disk.url("images/hero.webp").unwrap(),
        "https://cdn.example.com/assets/images/hero.webp"
    );

    assert_eq!(Disk::detect_mime_type("photo.jpg"), "image/jpeg");
    assert_eq!(Disk::detect_mime_type("doc.pdf"), "application/pdf");
    assert_eq!(Disk::detect_mime_type("data.json"), "application/json");
    assert_eq!(Disk::detect_mime_type("style.css"), "text/css");
    assert_eq!(
        Disk::detect_mime_type("archive.unknown"),
        "application/octet-stream"
    );
}

#[tokio::test]
async fn test_local_disk_url_and_temporary_url_roundtrip() {
    let tmp = tempfile::tempdir().unwrap();
    let disk = Disk::new(Arc::new(
        LocalDisk::new(tmp.path())
            .with_base_url("https://cdn.example.com/storage/")
            .with_secret("unit-test-secret"),
    ));

    assert_eq!(
        disk.url("avatars/u1.png").unwrap(),
        "https://cdn.example.com/storage/avatars/u1.png"
    );
    assert!(disk.url("../etc/passwd").is_err());

    let signed = disk
        .temporary_url("invoices/inv_1.pdf", std::time::Duration::from_secs(600))
        .await
        .unwrap();
    let query = signed.split_once('?').unwrap().1;
    let mut expires = 0u64;
    let mut sig = String::new();
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("expires", v)) => expires = v.parse().unwrap(),
            Some(("signature", v)) => sig = v.to_string(),
            _ => {}
        }
    }
    assert!(verify_temporary_url(
        "invoices/inv_1.pdf",
        expires,
        &sig,
        "unit-test-secret"
    ));
    assert!(!verify_temporary_url(
        "invoices/other.pdf",
        expires,
        &sig,
        "unit-test-secret"
    ));
    assert!(!verify_temporary_url(
        "invoices/inv_1.pdf",
        expires,
        &sig,
        "wrong-secret"
    ));
    assert!(!verify_temporary_url(
        "invoices/inv_1.pdf",
        1,
        &sig,
        "unit-test-secret"
    ));

    let upload_url = disk
        .temporary_upload_url("uploads/direct.bin", std::time::Duration::from_secs(300))
        .await
        .unwrap();
    assert!(upload_url.contains("/upload/uploads/direct.bin"));
    let up_query = upload_url.split_once('?').unwrap().1;
    let mut up_expires = 0u64;
    let mut up_sig = String::new();
    for pair in up_query.split('&') {
        match pair.split_once('=') {
            Some(("expires", v)) => up_expires = v.parse().unwrap(),
            Some(("signature", v)) => up_sig = v.to_string(),
            _ => {}
        }
    }
    assert!(verify_temporary_upload_url(
        "uploads/direct.bin",
        up_expires,
        &up_sig,
        "unit-test-secret"
    ));
    assert!(!verify_temporary_upload_url(
        "uploads/tampered.bin",
        up_expires,
        &up_sig,
        "unit-test-secret"
    ));
    assert!(!verify_temporary_url(
        "uploads/direct.bin",
        up_expires,
        &up_sig,
        "unit-test-secret"
    ));
}

#[tokio::test]
async fn test_storage_copy_move_and_list_local_and_memory() {
    let dir = tempfile::tempdir().unwrap();
    let local = Storage::with_local(dir.path());
    local.put("docs/a.txt", b"alpha").await.unwrap();
    local.copy("docs/a.txt", "docs/b.txt").await.unwrap();
    assert_eq!(local.get("docs/b.txt").await.unwrap(), b"alpha");
    local
        .move_file("docs/b.txt", "archive/b.txt")
        .await
        .unwrap();
    assert!(!local.exists("docs/b.txt").await.unwrap());
    assert_eq!(local.get("archive/b.txt").await.unwrap(), b"alpha");
    assert_eq!(local.list("docs").await.unwrap(), vec!["docs/a.txt"]);
    assert_eq!(
        local.list("").await.unwrap(),
        vec!["archive/b.txt", "docs/a.txt"]
    );

    let mut mem = Storage::new();
    mem.register(
        DEFAULT_STORAGE_DISK,
        Disk::new(Arc::new(MemoryDisk::default())),
    );
    mem.put("a/1.txt", b"one").await.unwrap();
    mem.copy("a/1.txt", "a/2.txt").await.unwrap();
    mem.move_file("a/2.txt", "b/2.txt").await.unwrap();
    assert_eq!(mem.list("a").await.unwrap(), vec!["a/1.txt"]);
    assert_eq!(mem.list("").await.unwrap(), vec!["a/1.txt", "b/2.txt"]);
}

#[tokio::test]
async fn test_local_disk_put_stream_enforces_max_bytes_and_cleans_temp() {
    let dir = tempfile::tempdir().unwrap();
    let disk = LocalDisk::new(dir.path());

    // Exact limit succeeds.
    let exact = vec![0x42u8; 1024];
    disk.put_stream_with_limit(
        "ok/exact.bin",
        Box::new(std::io::Cursor::new(exact.clone())),
        1024,
    )
    .await
    .unwrap();
    assert_eq!(disk.get("ok/exact.bin").await.unwrap(), exact);

    // Oversized stream fails with Validation, leaves target absent, and removes temp files.
    let oversized = vec![0x99u8; 1025];
    let err = disk
        .put_stream_with_limit(
            "bad/over.bin",
            Box::new(std::io::Cursor::new(oversized)),
            1024,
        )
        .await
        .unwrap_err();
    assert!(matches!(err, SyathirError::Validation(_)));
    assert!(!disk.exists("bad/over.bin").await.unwrap());

    let bad_dir = dir.path().join("bad");
    if bad_dir.exists() {
        let leftovers: Vec<_> = std::fs::read_dir(&bad_dir)
            .unwrap()
            .filter_map(std::result::Result::ok)
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp stream files must be cleaned up on limit error, found: {leftovers:?}"
        );
    }
}
