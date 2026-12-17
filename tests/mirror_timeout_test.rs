use std::{
    net::TcpListener,
    time::{Duration, Instant},
};

#[test]
fn test_mirror_connection_times_out_after_three_seconds() {
    let tempdir = tempfile::tempdir().unwrap();
    // This executable contains only this test; set proxy settings before reqwest starts threads.
    unsafe {
        std::env::set_var("NO_PROXY", "*");
    }

    // TCP connects, but TLS cannot complete because we never service the connection.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("https://{}", listener.local_addr().unwrap());
    let start = Instant::now();
    let error = dlprotoc::ProtocDownloader::new()
        .base_urls([&base_url])
        .output_dir(tempdir.path())
        .download()
        .unwrap_err();
    let elapsed = start.elapsed();
    drop(listener);

    let message = error.to_string();
    assert!(message.contains("TimedOut"), "{message}");
    // Allow scheduling overhead while distinguishing the 3-second connect timeout from the
    // default 30-second request timeout and an immediate connection failure.
    assert!(
        (Duration::from_millis(2500)..Duration::from_secs(6)).contains(&elapsed),
        "expected a connection timeout near 3 seconds, took {elapsed:?}: {message}"
    );
}
