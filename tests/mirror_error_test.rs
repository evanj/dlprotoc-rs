#[test]
fn test_invalid_mirror_reports_dns_failure() {
    let tempdir = tempfile::tempdir().unwrap();
    // This executable contains only this test; set proxy settings before reqwest starts threads.
    unsafe {
        std::env::set_var("NO_PROXY", "*");
    }

    let error = dlprotoc::ProtocDownloader::new()
        .base_urls(["https://protoc-download.invalid"])
        .output_dir(tempdir.path())
        .download()
        .unwrap_err();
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
