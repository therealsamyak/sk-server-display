use super::*;

#[test]
fn verifies_exact_update_bytes_before_use() {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(target_os = "windows")]
    let content = b"MZ\0\0test update bytes";
    #[cfg(target_os = "linux")]
    let content = b"\x7fELFtest update bytes";
    #[cfg(target_os = "macos")]
    let content = b"\xfe\xed\xfa\xcftest update bytes";
    let destination = directory.path().join("verified");
    let sha256 = format!("{:x}", Sha256::digest(content));
    copy_verified_build(
        content.as_slice(),
        &destination,
        &sha256,
        content.len() as u64,
    )
    .unwrap();
    assert_eq!(fs::read(&destination).unwrap(), content);
    let incorrect = directory.path().join("incorrect");
    assert!(
        copy_verified_build(
            content.as_slice(),
            &incorrect,
            &"0".repeat(64),
            content.len() as u64
        )
        .is_err()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn systemd_services_are_told_apart_from_desktop_scopes() {
    for (groups, service) in [
        ("0::/system.slice/example.service", true),
        ("0::/system.slice/example.service/worker", true),
        (
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/display.service",
            true,
        ),
        (
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-display.scope",
            false,
        ),
        ("0::/user.slice/user-1000.slice/session-2.scope", false),
        (
            r"0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-server\x2dstatus\x2ddisplay@autostart.service",
            false,
        ),
        (
            "1:name=systemd:/user.slice/user-1000.slice/user@1000.service/app.slice/app-display@autostart.service",
            false,
        ),
        // Only the autostart units of a user manager may update.
        ("0::/system.slice/app-display@autostart.service", true),
        (
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-display@other.service",
            true,
        ),
        (
            "0::/user.slice/user-1000.slice/user@1000.service/app.slice/display@autostart.service",
            true,
        ),
        (
            "4:memory:/other.service\n1:name=systemd:/system.slice/example.service",
            true,
        ),
        (
            "4:memory:/other.service\n1:name=systemd:/user.slice/session-2.scope",
            false,
        ),
        ("0::/", false),
    ] {
        assert_eq!(runs_as_systemd_service(groups), service, "{groups}");
    }
}

#[test]
fn scopes_cleanup_to_an_update_folder_beside_the_executable() {
    let directory = tempfile::tempdir().unwrap();
    let executable = directory.path().join("app");
    assert!(is_update_staging(
        &directory.path().join(".server-status-update-test123"),
        &executable
    ));
    assert!(!is_update_staging(
        &directory.path().join("profile"),
        &executable
    ));
    assert!(!is_update_staging(
        &directory.path().join("profile/.server-status-update-test"),
        &executable
    ));
}
