use std::{path::PathBuf, process::Command};

fn selected_protoc_version() -> String {
    let protoc = std::env::var_os("PROTOC").unwrap();
    let output = Command::new(protoc).arg("--version").output().unwrap();
    assert!(output.status.success(), "protoc failed: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn test_downloader_updates_protoc_when_explicit_output_version_changes() {
    let tempdir = tempfile::tempdir().unwrap();
    let output_dir = tempdir.path().join("custom-protoc");
    let mut downloader = dlprotoc::ProtocDownloader::new();
    downloader.output_dir(&output_dir).version("36.2");

    downloader.download().unwrap();
    assert_eq!(selected_protoc_version(), "libprotoc 36.2");
    let old_protoc = PathBuf::from(std::env::var_os("PROTOC").unwrap());
    assert_eq!(
        old_protoc,
        output_dir.join(format!(
            "protoc-36.2-{}-{}/bin/protoc",
            dlprotoc::OS::current(),
            dlprotoc::CPUArch::current(),
        ))
    );

    downloader.version("37.0").download().unwrap();
    assert_eq!(
        selected_protoc_version(),
        "libprotoc 37.0",
        "changing the requested version must not reuse the previous compiler"
    );
    let new_protoc = PathBuf::from(std::env::var_os("PROTOC").unwrap());
    assert_eq!(
        new_protoc,
        output_dir.join(format!(
            "protoc-37.0-{}-{}/bin/protoc",
            dlprotoc::OS::current(),
            dlprotoc::CPUArch::current(),
        ))
    );
    assert!(
        old_protoc.is_file(),
        "the previous release should be preserved"
    );

    downloader
        .base_urls(["https://protoc-download.invalid"])
        .version("36.2")
        .download()
        .unwrap();
    assert_eq!(selected_protoc_version(), "libprotoc 36.2");
    assert_eq!(std::env::var_os("PROTOC").unwrap(), old_protoc.as_os_str());
    assert!(
        new_protoc.is_file(),
        "the newer release should be preserved"
    );
}
