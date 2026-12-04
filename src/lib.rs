/*!
Downloads protoc binaries for use in Cargo build scripts.

This crate is intended to be used in Cargo build scripts (`build.rs`) with
[`prost-build`](https://docs.rs/prost-build/latest/prost_build/) or
[`tonic-build`](https://docs.rs/tonic-build/latest/tonic_build/), so you don't need `protoc`
installed to build projects that use Protocol Buffers.

# Usage

Add the `dlprotoc` crate to `build-dependencies` in `Cargo.toml`:
```toml
[build-dependencies]
dlprotoc = "0"
```

In `build.rs`, call [`download_protoc`] before calling `compile_protos`:

```no_run
fn main() -> Result<(), Box<dyn std::error::Error>> {
    dlprotoc::download_protoc()?;
    prost_build::compile_protos(&["src/example.proto"], &["src/"])?;
    Ok(())
}
```

To download from a mirror, use [`download_protoc_from_base_url`].
*/

use std::{
    fmt::Write,
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

use sha2::{Digest, Sha256, digest::Output};

mod error;
mod versions;

pub use error::Error;

pub type CPUArch = versions::CPUArch;
pub type OS = versions::OS;
use versions::known_hash;

// Cargo's build output environment variable. See:
// https://doc.rust-lang.org/cargo/reference/environment-variables.html#environment-variables-cargo-sets-for-build-scripts
const CARGO_BUILD_OUT_ENV_VAR: &str = "OUT_DIR";

// Prost uses the PROTOC env var to find the protoc executable. See:
// https://docs.rs/prost-build/latest/prost_build/#sourcing-protoc
const PROST_PROTOC_ENV_VAR: &str = "PROTOC";

const PROTOC_EXE_ZIP_PATH: &str = "bin/protoc";
const DEFAULT_BASE_URL: &str = "https://github.com/";

/// Returns the path to the Cargo `target` directory that contains `out_dir`.
///
/// This directory is usually named `target` but can be configured e.g. with `--target-dir`.
/// To find it, we look for a [`CACHEDIR.TAG` file](https://bford.info/cachedir/) that contains
/// "created by cargo" at the beginning of the file.
fn find_target(out_dir: &Path) -> Option<&Path> {
    // From the specification: https://bford.info/cachedir/
    const CACHEDIR_FILE_NAME: &str = "CACHEDIR.TAG";
    const CACHEDIR_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    // look for CACHEDIR_CARGO_STRING in the first CACHEDIR_MAX_READ_BYTES of the file
    const CACHEDIR_CARGO_STRING: &str = "created by cargo";
    const CACHEDIR_MAX_READ_BYTES: u64 = 512;

    for directory in out_dir.ancestors() {
        // CACHEDIR.TAG must be a regular file with the signature
        let cachedir_file_path = directory.join(CACHEDIR_FILE_NAME);
        if !fs::symlink_metadata(&cachedir_file_path).is_ok_and(|metadata| metadata.is_file()) {
            continue;
        }
        let Ok(file) = File::open(cachedir_file_path) else {
            continue;
        };
        let mut contents = String::new();
        if file
            .take(CACHEDIR_MAX_READ_BYTES)
            .read_to_string(&mut contents)
            .is_ok()
            && contents.as_bytes().starts_with(CACHEDIR_SIGNATURE)
            && contents.contains(CACHEDIR_CARGO_STRING)
        {
            return Some(directory);
        }
    }
    None
}

fn protoc_distribution_path(out_dir: &Path) -> PathBuf {
    let cache_dir = find_target(out_dir).map_or_else(
        || out_dir.to_path_buf(),
        |target| target.join(".dlprotoc-cache"),
    );
    cache_dir.join(format!(
        "protoc-{}-{}-{}",
        versions::LATEST_VERSION,
        OS::current(),
        CPUArch::current()
    ))
}

/// Returns the URL to download the protoc release. The version is the format major.minor, such as "27.0".
fn make_url(base_url: &str, os: OS, cpu: CPUArch, version: &str) -> String {
    let base_url = base_url.trim_end_matches('/');
    format!(
        "{base_url}/protocolbuffers/protobuf/releases/download/v{version}/protoc-{version}-{os}-{cpu}.zip"
    )
}

fn download_current(base_url: &str) -> Result<Vec<u8>, Error> {
    let os = OS::current();
    let cpu = CPUArch::current();
    let version = versions::LATEST_VERSION;

    let expected_hash = known_hash(os, cpu, version)?;
    let url = make_url(base_url, os, cpu, version);
    download_verified(&url, &expected_hash)
}

/// Downloads `url` and verifies that its SHA-256 hash is `expected_hash`.
fn download_verified(url: &str, expected_hash: &Output<Sha256>) -> Result<Vec<u8>, Error> {
    const MAX_BODY_PREVIEW_BYTES: usize = 100;

    let response = reqwest::blocking::get(url)?.error_for_status()?;
    let status = response.status();
    let final_url = response.url().clone();
    let headers = response.headers().clone();
    let data = response.bytes()?;
    let actual_hash = protoc_hash(&data);
    if *expected_hash != actual_hash {
        // create a detailed error message to help debug the cause
        let expected_hex = hex_string(expected_hash);
        let actual_hex = hex_string(&actual_hash);
        let received_bytes = data.len();
        let preview_bytes = received_bytes.min(MAX_BODY_PREVIEW_BYTES);
        let preview = String::from_utf8_lossy(&data[..preview_bytes]);
        let redirect = if final_url.as_str() == url {
            String::new()
        } else {
            format!(" (redirected to {final_url})")
        };
        return Err(Error::from_string(format!(
            "protoc hash mismatch from url {url}{redirect}. Details:\n\
             HTTP status: {status}\n\
             response headers: {headers:?}\n\
             received bytes: {received_bytes}\n\
             expected SHA-256: {expected_hex}\n\
             actual SHA-256: {actual_hex}\n\
             body preview ({preview_bytes} of {received_bytes} bytes): {preview:?}"
        )));
    }
    Ok(data.to_vec())
}

fn hex_string(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").expect("writing to a string cannot fail");
    }
    output
}

/// Hashes data using the algorithm used to verify protoc binaries (currently SHA-256). This should
/// only be used by the `protochashes` tool.
#[must_use]
pub fn protoc_hash(data: &[u8]) -> Output<Sha256> {
    Sha256::digest(data)
}

fn write_protoc(destination_dir: &Path, base_url: &str) -> Result<(), Error> {
    // downloads protoc for the current platform, checking the hashes
    let protoc_zip_bytes = download_current(base_url)?;

    write_protoc_zip_data(destination_dir, &protoc_zip_bytes)
}

/// Downloads protoc into a cache and sets `PROTOC` so prost-build or tonic-build can find it.
///
/// Intended to be called from a Cargo build script (`build.rs`). To download from a mirror instead
/// of Github, see [`download_protoc_from_base_url`].
///
/// # Errors
///
/// Returns an [`Error`] if it fails to fetch protoc over the Internet, fails to verify it, or
/// fails to unzip it.
pub fn download_protoc() -> Result<(), Error> {
    download_protoc_from_base_url(DEFAULT_BASE_URL)
}

/// Downloads protoc from a custom base URL into a cache and sets `PROTOC`.
///
/// This is the same as [`download_protoc`], downloads from a mirror instead of Github.
/// The default base URL is `https://github.com/`. The URLs created by this crate look like:
/// `{base_url}/protocolbuffers/protobuf/releases/download/v{version}/protoc-{version}-{os}-{arch}.zip`.
///
/// # Errors
///
/// See [`download_protoc`].
pub fn download_protoc_from_base_url(base_url: &str) -> Result<(), Error> {
    let out_dir = std::env::var(CARGO_BUILD_OUT_ENV_VAR)
        .map_err(|e| Error::with_prefix(format!("env var {CARGO_BUILD_OUT_ENV_VAR}"), e))?;
    let protoc_distribution_path = protoc_distribution_path(Path::new(&out_dir));
    if protoc_distribution_path.exists() {
        println!(
            "dlprotoc: warning: not downloading; protoc already exists at {}",
            protoc_distribution_path.display()
        );
    } else {
        write_protoc(&protoc_distribution_path, base_url)?;
    }

    let protoc_path = protoc_distribution_path.join(PROTOC_EXE_ZIP_PATH);
    unsafe {
        std::env::set_var(PROST_PROTOC_ENV_VAR, protoc_path);
    }

    Ok(())
}

/// Extracts and checks a protoc archive, then renames it to `destination_dir`.
/// The temporary directory has the same parent as `destination_dir`.
fn write_protoc_zip_data(destination_dir: &Path, protoc_zip_bytes: &[u8]) -> Result<(), Error> {
    let mut zip = zip::ZipArchive::new(Cursor::new(&protoc_zip_bytes))?;
    let parent = destination_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary_dir = parent.join(format!(".dlprotoc-{}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(&temporary_dir)?;

    let result = (|| {
        zip.extract(&temporary_dir)?;
        if !has_executable_protoc(&temporary_dir) {
            return Err(Error::from_string(format!(
                "protoc executable is missing or not executable: {}",
                temporary_dir.join(PROTOC_EXE_ZIP_PATH).display()
            )));
        }
        // Another build can publish the same distribution before this rename.
        match fs::rename(&temporary_dir, destination_dir) {
            Err(error) if !has_executable_protoc(destination_dir) => Err(error.into()),
            _ => Ok(()),
        }
    })();
    let _cleanup = fs::remove_dir_all(&temporary_dir);
    result
}

fn has_executable_protoc(directory: &Path) -> bool {
    let Ok(metadata) = fs::metadata(directory.join(PROTOC_EXE_ZIP_PATH)) else {
        return false;
    };
    #[cfg(unix)]
    if metadata.permissions().mode() & 0o111 == 0 {
        return false;
    }
    metadata.is_file()
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, io::Write, process::Command};

    use mockito::Server;
    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;
    use versions::LATEST_VERSION;

    #[test]
    fn test_find_target() {
        const SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";
        const TAG: &str = "CACHEDIR.TAG";
        const CARGO_COMMENT: &str = "# This file is a cache directory tag created by cargo.";
        const INVALID: &str = "not a cache directory tag";
        const CARGO_MARKER: &str = "created by cargo";
        const READ_LIMIT: usize = 512;

        let tempdir = tempfile::tempdir().unwrap();
        let target = tempdir.path().join("cargo-output");
        let nested_target = target.join("debug/target");
        let out_dir = nested_target.join("build/test/out");
        fs::create_dir_all(&out_dir).unwrap();

        assert_eq!(find_target(&out_dir), None);
        fs::write(nested_target.join(TAG), SIGNATURE).unwrap();
        assert_eq!(find_target(&out_dir), None);
        fs::write(
            nested_target.join(TAG),
            format!("{INVALID}\n{CARGO_COMMENT}\n"),
        )
        .unwrap();
        assert_eq!(find_target(&out_dir), None);

        let cargo_tag = format!("{SIGNATURE}\n{CARGO_COMMENT}\n");
        fs::write(target.join(TAG), &cargo_tag).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        assert_eq!(find_target(&target), Some(target.as_path()));

        fs::write(nested_target.join(TAG), SIGNATURE).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        fs::write(nested_target.join(TAG), &cargo_tag).unwrap();
        assert_eq!(find_target(&out_dir), Some(nested_target.as_path()));
        assert_eq!(find_target(&nested_target), Some(nested_target.as_path()));

        let padding = " ".repeat(READ_LIMIT - SIGNATURE.len() - CARGO_MARKER.len());
        fs::write(
            nested_target.join(TAG),
            format!("{SIGNATURE}{padding}{CARGO_MARKER}"),
        )
        .unwrap();
        assert_eq!(find_target(&out_dir), Some(nested_target.as_path()));
        fs::write(
            nested_target.join(TAG),
            format!("{SIGNATURE} {padding}{CARGO_MARKER}"),
        )
        .unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));

        fs::write(nested_target.join(TAG), format!(" {cargo_tag}")).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        fs::remove_file(nested_target.join(TAG)).unwrap();
        fs::create_dir(nested_target.join(TAG)).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
    }

    #[test]
    fn test_protoc_distribution_path() {
        const CARGO_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# created by cargo\n";
        let tempdir = tempfile::tempdir().unwrap();
        let target = tempdir.path().join("cargo-output");
        let debug_out = target.join("debug/build/example/out");
        let release_out = target.join("release/build/example/out");
        fs::create_dir_all(&debug_out).unwrap();
        fs::create_dir_all(&release_out).unwrap();
        let distribution = format!(
            "protoc-{}-{}-{}",
            LATEST_VERSION,
            OS::current(),
            CPUArch::current()
        );

        assert_eq!(
            protoc_distribution_path(&debug_out),
            debug_out.join(&distribution)
        );
        assert_eq!(
            protoc_distribution_path(&release_out),
            release_out.join(&distribution)
        );

        fs::write(target.join("CACHEDIR.TAG"), CARGO_TAG).unwrap();
        let shared = target.join(".dlprotoc-cache").join(&distribution);
        assert_eq!(protoc_distribution_path(&debug_out), shared);
        assert_eq!(protoc_distribution_path(&release_out), shared);
    }

    #[test]
    fn test_make_url() {
        let url = make_url(DEFAULT_BASE_URL, OS::Linux, CPUArch::X86_64, "27.0");
        assert_eq!(
            url,
            "https://github.com/protocolbuffers/protobuf/releases/download/v27.0/protoc-27.0-linux-x86_64.zip"
        );

        let url = make_url(DEFAULT_BASE_URL, OS::OSX, CPUArch::AArch64, "26.1");
        assert_eq!(
            url,
            "https://github.com/protocolbuffers/protobuf/releases/download/v26.1/protoc-26.1-osx-aarch_64.zip"
        );
    }

    #[test]
    fn test_make_url_accepts_base_url_with_or_without_trailing_slash() {
        for base_url in [
            "https://github.com",
            "https://depot-read-api-github-releases.us1.ddbuild.io/internal/mirror/github-releases",
        ] {
            let expected = format!(
                "{base_url}/protocolbuffers/protobuf/releases/download/v27.0/protoc-27.0-linux-x86_64.zip"
            );
            for suffix in ["", "/"] {
                assert_eq!(
                    make_url(
                        &format!("{base_url}{suffix}"),
                        OS::Linux,
                        CPUArch::X86_64,
                        "27.0"
                    ),
                    expected
                );
            }
        }
    }

    #[test]
    fn test_download_current_uses_base_url_and_verifies_hash() {
        const BODY: &str = "unexpected mirror content";
        let os = OS::current();
        let cpu = CPUArch::current();
        let path = format!(
            "/internal/mirror/github-releases/protocolbuffers/protobuf/releases/download/v{LATEST_VERSION}/protoc-{LATEST_VERSION}-{os}-{cpu}.zip"
        );
        let expected_hash = hex_string(&known_hash(os, cpu, LATEST_VERSION).unwrap());
        let mut server = Server::new();
        for suffix in ["", "/"] {
            let response = server
                .mock("GET", path.as_str())
                .with_status(200)
                .with_body(BODY)
                .expect(1)
                .create();
            let base_url = format!("{}/internal/mirror/github-releases{suffix}", server.url());

            let error = download_current(&base_url).unwrap_err().to_string();
            response.assert();
            assert!(
                error.contains(&format!(
                    "protoc hash mismatch from url {}{path}",
                    server.url()
                )),
                "{error}"
            );
            assert!(
                error.contains(&format!("expected SHA-256: {expected_hash}")),
                "{error}"
            );
        }
        drop(server);
    }

    #[test]
    fn test_download_verified_accepts_matching_content() {
        const PATH: &str = "/protoc.zip";
        const BODY: &[u8] = b"expected archive";

        let mut server = Server::new();
        let response = server
            .mock("GET", PATH)
            .with_status(200)
            .with_body(BODY)
            .create();
        let url = format!("{}{PATH}", server.url());

        let data = download_verified(&url, &protoc_hash(BODY)).unwrap();
        response.assert();
        drop(server);
        assert_eq!(data, BODY);
    }

    #[test]
    fn test_hash_mismatch_reports_unexpected_response() {
        check_hash_mismatch_response(false);
    }

    #[test]
    fn test_hash_mismatch_reports_unexpected_response_after_redirect() {
        check_hash_mismatch_response(true);
    }

    fn check_hash_mismatch_response(redirect: bool) {
        const EXPECTED_BODY: &[u8] = b"expected archive";
        const PATH: &str = "/protoc.zip";
        const REDIRECT_PATH: &str = "/redirect";
        const CONTENT_TYPE: &str = "text/html";
        const BODY: &str = "<html><body>Unexpected download response</body></html>";
        const EXPECTED_SHA256: &str =
            "0508331db15079d51530033334552a1385fe894acb5307091fdeb8744adbdc9f";
        const ACTUAL_SHA256: &str =
            "d5c31f9154f530f5d9caa1666392e918d8952db727b92e4b46f4adcd26058eb6";

        let mut server = Server::new();
        let response = server
            .mock("GET", PATH)
            .with_status(200)
            .with_header("content-type", CONTENT_TYPE)
            .with_body(BODY)
            .create();
        let redirect_response = redirect.then(|| {
            server
                .mock("GET", REDIRECT_PATH)
                .with_status(302)
                .with_header("location", PATH)
                .create()
        });
        let request_path = if redirect { REDIRECT_PATH } else { PATH };
        let url = format!("{}{request_path}", server.url());
        let final_url = format!("{}{PATH}", server.url());

        let expected_hash = protoc_hash(EXPECTED_BODY);
        let error = download_verified(&url, &expected_hash)
            .expect_err("an unexpected response must fail hash verification");
        response.assert();
        if let Some(response) = redirect_response {
            response.assert();
        }
        drop(server);
        let expected_heading = if redirect {
            format!("protoc hash mismatch from url {url} (redirected to {final_url}). Details:")
        } else {
            format!("protoc hash mismatch from url {url}. Details:")
        };
        let received_length = format!("received bytes: {}", BODY.len());
        let expected_hash = format!("expected SHA-256: {EXPECTED_SHA256}");
        let actual_hash = format!("actual SHA-256: {ACTUAL_SHA256}");
        let required_details = [
            ("heading", expected_heading.as_str()),
            ("HTTP status", "HTTP status: 200 OK"),
            ("content type", CONTENT_TYPE),
            ("received byte count", received_length.as_str()),
            ("expected SHA-256", expected_hash.as_str()),
            ("actual SHA-256", actual_hash.as_str()),
            ("response body preview", BODY),
        ];
        for (format_name, message) in [
            ("Display", error.to_string()),
            ("Debug", format!("{error:?}")),
        ] {
            println!("{format_name} (redirect={redirect}):\n{message}");
            assert!(
                message.contains("hash mismatch"),
                "{format_name} reports the wrong error: {message}"
            );
            assert_eq!(
                message.contains("(redirected to "),
                redirect,
                "{format_name} must include redirect details only after a redirect: {message}"
            );
            for (name, value) in required_details {
                assert!(
                    message.contains(value),
                    "{format_name} is missing {name}: {message}"
                );
            }
        }
    }

    #[test]
    fn test_hash_mismatch_limits_body_preview() {
        const PATH: &str = "/protoc.zip";
        const PREVIEW_BYTES: usize = 100;
        const OMITTED: &str = "omitted response text";
        const EXPECTED_BODY: &[u8] = b"expected archive";

        let preview = "x".repeat(PREVIEW_BYTES);
        let body = format!("{preview}{OMITTED}");
        let mut server = Server::new();
        let response = server
            .mock("GET", PATH)
            .with_status(200)
            .with_body(&body)
            .create();
        let url = format!("{}{PATH}", server.url());

        let error = download_verified(&url, &protoc_hash(EXPECTED_BODY)).unwrap_err();
        response.assert();
        drop(server);
        let expected_preview = format!(
            "body preview ({PREVIEW_BYTES} of {} bytes): {preview:?}",
            body.len()
        );
        let message = error.to_string();
        assert!(
            message.contains(&expected_preview),
            "wrong preview: {message}"
        );
        assert!(
            !message.contains(OMITTED),
            "preview exceeds its limit: {message}"
        );
    }

    struct SetEnvForTest<'a> {
        name: &'a str,
        previous: Option<String>,
    }

    impl<'a> SetEnvForTest<'a> {
        fn set(name: &'a str, value: impl AsRef<OsStr>) -> Result<Self, std::env::VarError> {
            let previous = match std::env::var(name) {
                Ok(value) => Some(value),
                Err(std::env::VarError::NotPresent) => None,
                Err(e) => return Err(e),
            };
            unsafe {
                std::env::set_var(name, value);
            }
            Ok(Self { name, previous })
        }
    }

    impl Drop for SetEnvForTest<'_> {
        fn drop(&mut self) {
            unsafe {
                match &self.previous {
                    Some(value) => std::env::set_var(self.name, value),
                    None => std::env::remove_var(self.name),
                }
            }
        }
    }

    // this tests actually downloads protoc and sets environment variables
    // just like build scripts will. It is slow, so it is ignored by default.
    #[test]
    #[ignore = "requires network access"]
    fn test_write_protoc_real_network_access() -> Result<(), Box<dyn std::error::Error>> {
        // actually downloads from the real URL
        let tempdir = tempfile::tempdir()?;
        // set the PROTOC env var to "" so it gets reset when the test ends
        let reset_protoc_env_var = SetEnvForTest::set(PROST_PROTOC_ENV_VAR, "");
        let reset_out_dir_env_var = SetEnvForTest::set(CARGO_BUILD_OUT_ENV_VAR, tempdir.path());
        download_protoc()?;
        drop(reset_out_dir_env_var);

        let example_proto_path = tempdir.path().join("foo.proto");
        std::fs::write(
            &example_proto_path,
            br#"syntax = "proto3";
package examplepb;
import "google/protobuf/duration.proto";
message M {
    google.protobuf.Duration example_duration = 1;
}
"#,
        )?;

        // run protoc to compile the test proto file
        let protoc_path = std::env::var(PROST_PROTOC_ENV_VAR)?;
        let output = Command::new(protoc_path)
            .arg(&example_proto_path)
            .arg(format!("--proto_path={}", tempdir.path().display()))
            .arg("--descriptor_set_out=/dev/null")
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.is_empty() && stderr.is_empty(),
            "expected no output from protoc\nstdout: {stdout}\n stderr: {stderr}\n"
        );

        drop(reset_protoc_env_var);

        Ok(())
    }

    /// Returns a helpful message when env vars not set.
    #[test]
    fn test_download_protoc_not_build_script() {
        let err = download_protoc().expect_err("must return an error");
        assert!(
            err.to_string().contains("env var OUT_DIR"),
            "download_protoc unexpected error message: {err}"
        );
    }

    /// Tests most of the code without downloading anything.
    #[test]
    fn test_unpack_download_fake() {
        let mut zip_data = Vec::new();
        let mut zip_w = ZipWriter::new(Cursor::new(&mut zip_data));
        let exe_options = SimpleFileOptions::default().unix_permissions(0o755);
        zip_w.start_file(PROTOC_EXE_ZIP_PATH, exe_options).unwrap();
        let script_contents = format!("#!/bin/sh\necho protoc fake version {LATEST_VERSION}\n");
        zip_w.write_all(script_contents.as_bytes()).unwrap();

        zip_w
            .start_file(
                "include/google/protobuf/duration.proto",
                SimpleFileOptions::default(),
            )
            .unwrap();
        let fake_duration_proto = br#"syntax = "proto3";"#;
        zip_w.write_all(fake_duration_proto).unwrap();
        zip_w.finish().unwrap();

        check_write_protoc(|destination| write_protoc_zip_data(destination, &zip_data));
    }

    fn test_zip(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, mode, contents) in entries {
            writer
                .start_file(name, SimpleFileOptions::default().unix_permissions(mode))
                .unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn test_unpack_rejects_missing_or_non_executable_protoc() {
        const CONTENTS: &[u8] = b"not executable";
        const READ_ONLY_MODE: u32 = 0o644;
        for name in ["README.txt", PROTOC_EXE_ZIP_PATH] {
            let tempdir = tempfile::tempdir().unwrap();
            let destination = tempdir.path().join("protoc");
            let zip = test_zip(&[(name, READ_ONLY_MODE, CONTENTS)]);

            let error = write_protoc_zip_data(&destination, &zip).unwrap_err();
            assert!(error.to_string().contains("protoc"), "{error}");
            assert!(!destination.exists());
            assert_eq!(fs::read_dir(tempdir.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn test_unpack_failure_does_not_publish_destination() {
        const EXECUTABLE_MODE: u32 = 0o755;
        const FILE_MODE: u32 = 0o644;
        const CONTENTS: &[u8] = b"contents";
        let zip = test_zip(&[
            (PROTOC_EXE_ZIP_PATH, EXECUTABLE_MODE, CONTENTS),
            ("include", FILE_MODE, CONTENTS),
            ("include/invalid.proto", FILE_MODE, CONTENTS),
        ]);
        let tempdir = tempfile::tempdir().unwrap();
        let destination = tempdir.path().join("protoc");

        assert!(write_protoc_zip_data(&destination, &zip).is_err());
        assert!(!destination.exists());
        assert_eq!(fs::read_dir(tempdir.path()).unwrap().count(), 0);
    }

    #[test]
    fn test_unpack_accepts_another_completed_download() {
        const EXECUTABLE_MODE: u32 = 0o755;
        const CONTENTS: &[u8] = b"executable";
        let zip = test_zip(&[(PROTOC_EXE_ZIP_PATH, EXECUTABLE_MODE, CONTENTS)]);
        let tempdir = tempfile::tempdir().unwrap();
        let destination = tempdir.path().join("protoc");

        write_protoc_zip_data(&destination, &zip).unwrap();
        write_protoc_zip_data(&destination, &zip).unwrap();
        assert_eq!(
            fs::read(destination.join(PROTOC_EXE_ZIP_PATH)).unwrap(),
            CONTENTS
        );
        assert_eq!(fs::read_dir(tempdir.path()).unwrap().count(), 1);
    }

    fn check_write_protoc(write_protoc_fn: impl Fn(&Path) -> Result<(), Error>) {
        let tempdir = tempfile::tempdir().unwrap();
        let protoc_zip_dir_path = tempdir.path().join("protoc_zip");

        write_protoc_fn(&protoc_zip_dir_path).unwrap();

        // check that the include dir exists
        assert!(protoc_zip_dir_path.join("include").is_dir());

        // run protoc and make sure it "works"
        let protoc_path = protoc_zip_dir_path.join(PROTOC_EXE_ZIP_PATH);
        let output = Command::new(protoc_path).arg("--version").output().unwrap();
        let version_output = String::from_utf8_lossy(&output.stdout);
        let expected_end = format!("{LATEST_VERSION}\n");
        assert!(
            version_output.ends_with(&expected_end),
            "unexpected version output: {version_output}"
        );
    }

    #[test]
    fn test_error_implements_std_error() {
        // ensures we can use this error as a std Error
        let err: Box<dyn std::error::Error> = Box::new(Error::from_string(String::from("test")));
        assert_eq!("test", err.to_string());
    }
}
