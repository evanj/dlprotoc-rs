#[test]
fn test_invalid_mirror_reports_dns_failure() {
    let tempdir = tempfile::tempdir().unwrap();
    // This executable contains only this test; set the environment before reqwest starts threads.
    unsafe {
        std::env::set_var("OUT_DIR", tempdir.path());
        std::env::set_var("NO_PROXY", "*");
    }

    let error =
        dlprotoc::download_protoc_from_base_url("https://protoc-download.invalid").unwrap_err();
    let message = error.to_string();
    assert!(
        message.contains(
            "https://protoc-download.invalid/protocolbuffers/protobuf/releases/download/"
        ),
        "request did not reach the mirror download path: {message}"
    );
    assert!(
        message.to_ascii_lowercase().contains("dns"),
        "missing DNS failure details: {message}"
    );
}
