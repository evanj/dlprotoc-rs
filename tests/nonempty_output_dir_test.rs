use std::{fs, path::PathBuf, process::Command};

#[test]
fn test_downloader_preserves_existing_files_in_nonempty_explicit_output_dir() {
    const EXISTING_CONTENTS: &str = "keep this file\n";
    let tempdir = tempfile::tempdir().unwrap();
    let output_dir = tempdir.path().join("custom-protoc");
    fs::create_dir(&output_dir).unwrap();
    let existing_file = output_dir.join("existing.txt");
    fs::write(&existing_file, EXISTING_CONTENTS).unwrap();

    let result = dlprotoc::ProtocDownloader::new()
        .output_dir(&output_dir)
        .download();

    assert_eq!(
        fs::read_to_string(&existing_file).unwrap(),
        EXISTING_CONTENTS
    );
    assert!(
        result.is_ok(),
        "downloading into a non-empty explicit output directory should succeed: {result:?}"
    );
    let protoc = PathBuf::from(std::env::var_os("PROTOC").unwrap());
    let version = env!("CARGO_PKG_VERSION").split_once('+').unwrap().1;
    assert_eq!(
        protoc,
        output_dir.join(format!(
            "protoc-{version}-{}-{}/bin/protoc",
            dlprotoc::OS::current(),
            dlprotoc::CPUArch::current(),
        ))
    );
    let output = Command::new(protoc).arg("--version").output().unwrap();
    assert!(output.status.success(), "protoc failed: {output:?}");
}
