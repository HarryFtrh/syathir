use std::path::Path;

use super::*;

#[test]
fn validate_windows_mklink_path_rejects_cmd_metacharacters() {
    assert!(validate_windows_mklink_path(Path::new(r"C:\apps\syathir\public\storage")).is_ok());
    assert!(validate_windows_mklink_path(Path::new("/tmp/syathir/public/storage")).is_ok());

    for bad in [
        r"C:\app&whoami",
        r"C:\app|calc",
        r"C:\app<in",
        r"C:\app>out",
        r"C:\app^x",
        r"C:\app%PATH%",
        r"C:\app!VAR!",
        "C:\\app\"quoted",
        r"C:\app;dir",
        r"C:\Program Files (x86)\app",
        "C:\\app\nwhoami",
        "C:\\app\rwhoami",
    ] {
        assert!(
            validate_windows_mklink_path(Path::new(bad)).is_err(),
            "expected rejection for {bad:?}"
        );
    }
}
