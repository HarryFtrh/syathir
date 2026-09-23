//! High-level multipart file upload handling with disk-spooling OOM prevention.

pub mod file;
pub mod form;

pub use file::{FileStorage, UploadedFile};
pub use form::{MultipartForm, UploadConfig};

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_uploaded_file_properties_memory() {
        let file = UploadedFile::memory(
            "avatar".into(),
            Some("photo.PNG".into()),
            Some("image/png".into()),
            b"fake-png-bytes".to_vec(),
        );

        assert_eq!(file.size(), 14);
        assert!(!file.is_empty());
        assert!(!file.is_spooled());
        assert_eq!(file.extension().as_deref(), Some("png"));
        assert_eq!(file.sanitized_filename(), "photo.PNG");
        let hashed = file.hash_filename();
        assert!(hashed.ends_with(".png"));

        let temp_dir = tempfile::tempdir().unwrap();
        let target = temp_dir.path().join("sub/test.png");
        file.write_to(&target).await.unwrap();
        assert!(tokio::fs::try_exists(&target).await.unwrap());
    }

    #[tokio::test]
    async fn test_uploaded_file_spooled() {
        let temp_dir = tempfile::tempdir().unwrap();
        let spool_path = temp_dir.path().join("test_spool.tmp");
        tokio::fs::write(&spool_path, b"large-file-spooled-on-disk")
            .await
            .unwrap();

        let file = UploadedFile::spooled(
            "document".into(),
            Some("report.pdf".into()),
            Some("application/pdf".into()),
            26,
            spool_path.clone(),
        );

        assert_eq!(file.size(), 26);
        assert!(file.is_spooled());
        assert_eq!(file.extension().as_deref(), Some("pdf"));
        let bytes = file.bytes().await.unwrap();
        assert_eq!(bytes, b"large-file-spooled-on-disk");

        let dest = temp_dir.path().join("copied_report.pdf");
        file.write_to(&dest).await.unwrap();
        assert!(tokio::fs::try_exists(&dest).await.unwrap());
    }
}
