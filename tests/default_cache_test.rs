mod common;

use std::fs;

use common::create_fake_target_dir;

#[test]
fn test_downloader_reuses_the_documented_cargo_target_cache() {
    let tempdir = tempfile::tempdir().unwrap();
    let target = tempdir.path().join("target");
    create_fake_target_dir(&target).unwrap();
    let out_dir = target.join("debug/build/example/out");
    fs::create_dir_all(&out_dir).unwrap();

    let version = env!("CARGO_PKG_VERSION").split_once('+').unwrap().1;
    let protoc = target.join(".dlprotoc-cache").join(format!(
        "protoc-{version}-{}-{}/bin/protoc",
        dlprotoc::OS::current(),
        dlprotoc::CPUArch::current(),
    ));
    fs::create_dir_all(protoc.parent().unwrap()).unwrap();
    fs::write(&protoc, "cached protoc").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&protoc, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // This executable contains only this test; set the environment before starting clients.
    unsafe {
        std::env::set_var("OUT_DIR", &out_dir);
        std::env::set_var("NO_PROXY", "*");
    }
    let mut server = mockito::Server::new();
    let response = server
        .mock("GET", mockito::Matcher::Any)
        .with_status(503)
        .expect(0)
        .create();

    let result = dlprotoc::ProtocDownloader::new()
        .base_urls([server.url()])
        .download();

    assert!(
        result.is_ok(),
        "expected the existing cache at {} to be reused without downloading; got {result:?}",
        protoc.display()
    );
    response.assert();
    drop(server);
    assert_eq!(std::env::var_os("PROTOC").unwrap(), protoc.as_os_str());
}
