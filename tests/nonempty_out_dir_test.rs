use std::{fs, path::PathBuf};

#[test]
fn test_downloader_preserves_existing_files_in_nonempty_out_dir() {
    const GENERATED_CONTENTS: &str = "// another build-script output\n";

    let tempdir = tempfile::tempdir().unwrap();
    let out_dir = tempdir.path().join("out");
    fs::create_dir(&out_dir).unwrap();

    // Cargo manual: "Cargo does not guarantee that this directory is empty".
    // https://doc.rust-lang.org/cargo/reference/environment-variables.html
    let generated_file = out_dir.join("already-generated.rs");
    fs::write(&generated_file, GENERATED_CONTENTS).unwrap();

    // This executable contains only this test; set OUT_DIR before reqwest starts threads.
    unsafe {
        std::env::set_var("OUT_DIR", &out_dir);
    }

    let result = dlprotoc::ProtocDownloader::new().download();
    assert!(
        result.is_ok(),
        "downloading into a non-empty fallback OUT_DIR should succeed: {result:?}"
    );
    assert_eq!(
        fs::read_to_string(&generated_file).unwrap(),
        GENERATED_CONTENTS
    );
    let protoc = PathBuf::from(std::env::var_os("PROTOC").unwrap());
    assert!(
        protoc.starts_with(&out_dir),
        "unexpected PROTOC: {protoc:?}"
    );
    assert!(protoc.is_file(), "missing protoc: {protoc:?}");
}
