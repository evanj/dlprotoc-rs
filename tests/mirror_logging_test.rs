use std::process::Command;

#[test]
fn test_final_mirror_failure_is_returned_without_being_logged() {
    const CHILD_BASE_URL: &str = "DLPROTOC_LOGGING_TEST_BASE_URL";

    // Run the downloader in a subprocess so its actual stderr can be inspected.
    if let Ok(base_url) = std::env::var(CHILD_BASE_URL) {
        let tempdir = tempfile::tempdir().unwrap();
        let first_url = format!("{base_url}/first");
        let last_url = format!("{base_url}/last");
        let error = dlprotoc::ProtocDownloader::new()
            .base_urls([&first_url, &last_url])
            .output_dir(tempdir.path())
            .download()
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains(&last_url), "{message}");
        assert!(message.contains("404"), "{message}");
        return;
    }

    let mut server = mockito::Server::new();
    let first = server
        .mock("GET", mockito::Matcher::Regex("^/first/".to_string()))
        .with_status(503)
        .create();
    let last = server
        .mock("GET", mockito::Matcher::Regex("^/last/".to_string()))
        .with_status(404)
        .create();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "test_final_mirror_failure_is_returned_without_being_logged",
            "--nocapture",
        ])
        .env(CHILD_BASE_URL, server.url())
        .env("NO_PROXY", "*")
        .output()
        .unwrap();
    first.assert();
    last.assert();
    drop(server);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "downloader subprocess failed: {stderr}"
    );
    assert!(
        stderr.contains("/first/protocolbuffers/"),
        "the first failure should be logged before trying the next mirror: {stderr}"
    );
    assert!(
        !stderr.contains("/last/protocolbuffers/"),
        "the final mirror error should be returned without being logged: {stderr}"
    );
}
