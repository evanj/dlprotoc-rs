use std::fs;

#[test]
fn test_explicit_output_directory_works_without_cargo_and_reuses_cached_protoc() {
    let tempdir = tempfile::tempdir().unwrap();
    // This executable contains only this test; configure the environment before starting clients.
    unsafe {
        std::env::remove_var("OUT_DIR");
        std::env::set_var("NO_PROXY", "*");
    }

    let output_dir = tempdir.path().join("custom-protoc");
    let version = env!("CARGO_PKG_VERSION").split_once('+').unwrap().1;
    let protoc_path = output_dir.join(format!(
        "protoc-{version}-{}-{}/bin/protoc",
        dlprotoc::OS::current(),
        dlprotoc::CPUArch::current(),
    ));
    fs::create_dir_all(protoc_path.parent().unwrap()).unwrap();
    fs::write(&protoc_path, "cached protoc").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&protoc_path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut downloader = dlprotoc::ProtocDownloader::new();
    downloader
        .base_urls(["https://protoc-download.invalid"])
        .output_dir(&output_dir);
    downloader.download().unwrap();
    assert_eq!(std::env::var_os("PROTOC").unwrap(), protoc_path.as_os_str());
    assert_eq!(fs::read_to_string(&protoc_path).unwrap(), "cached protoc");

    // An existing directory without protoc must still attempt a download.
    let empty_dir = tempdir.path().join("empty");
    fs::create_dir(&empty_dir).unwrap();
    let mut server = mockito::Server::new();
    let response = server
        .mock("GET", mockito::Matcher::Any)
        .with_status(503)
        .create();
    let error = downloader
        .base_urls([server.url()])
        .output_dir(&empty_dir)
        .download()
        .unwrap_err();
    response.assert();
    drop(server);
    assert!(error.to_string().contains("503"), "{error}");
    assert_eq!(std::env::var_os("PROTOC").unwrap(), protoc_path.as_os_str());
}
