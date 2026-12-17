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

To configure mirrors or the output directory, use [`ProtocDownloader`].
*/

use std::{
    fmt::Write,
    fs::{self, File},
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

use sha2::{Digest, Sha256, digest::Output};

mod error;
mod versions;

pub use error::Error;

pub type CPUArch = versions::CPUArch;
pub type OS = versions::OS;

use crate::versions::KnownVersion;

// Cargo's build output environment variable. See:
// https://doc.rust-lang.org/cargo/reference/environment-variables.html#environment-variables-cargo-sets-for-build-scripts
const CARGO_BUILD_OUT_ENV_VAR: &str = "OUT_DIR";

// Prost uses the PROTOC env var to find the protoc executable. See:
// https://docs.rs/prost-build/latest/prost_build/#sourcing-protoc
const PROST_PROTOC_ENV_VAR: &str = "PROTOC";

const PROTOC_EXE_ZIP_PATH: &str = "bin/protoc";

/// The base URL to download from Github.
pub const GITHUB_BASE_URL: &str = "https://github.com/";

// The timeout before failing a connection attempt.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Downloads protoc for use by prost-build or tonic-build.
///
/// See [`Self::download`] for detailed documentation.
///
/// ```no_run
/// # fn main() -> Result<(), dlprotoc::Error> {
/// dlprotoc::ProtocDownloader::new()
///     .base_urls(["https://mirror.example.com", dlprotoc::GITHUB_BASE_URL])
///     .output_dir("target/custom-protoc")
///     .download()?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct ProtocDownloader {
    base_urls: Vec<String>,
    output_dir: Option<PathBuf>,
    version: String,
}

impl Default for ProtocDownloader {
    fn default() -> Self {
        Self::new()
    }
}

impl ProtocDownloader {
    /// Creates a downloader with the default configuration:
    /// * `base_urls` is set to [`GITHUB_BASE_URL`]
    /// * `output_dir` is unset ([`Self::download`] will try the `OUT_DIR` environment variable).
    /// * `version` is the latest known protoc release.
    #[must_use]
    pub fn new() -> Self {
        Self {
            base_urls: vec![GITHUB_BASE_URL.to_owned()],
            output_dir: None,
            version: versions::LATEST_VERSION.to_string(),
        }
    }

    /// Sets the base URLs pointing to Github Releases mirrors to try, in order.
    ///
    /// We create URLs in the following format: `{base_url}/protocolbuffers/protobuf/releases/download/v{version}/protoc-{version}-{os}-{cpu}.zip`.
    pub fn base_urls(&mut self, base_urls: impl IntoIterator<Item = impl AsRef<str>>) -> &mut Self {
        self.base_urls = base_urls
            .into_iter()
            .map(|url| url.as_ref().to_string())
            .collect();
        self
    }

    /// Sets the base directory to create the versioned protoc output directory.
    ///
    /// If the directory does not exist, the downloader will attempt to create it.
    pub fn output_dir(&mut self, output_dir: impl AsRef<Path>) -> &mut Self {
        self.output_dir = Some(output_dir.as_ref().to_path_buf());
        self
    }

    /// Sets the protoc version to download instead of the latest, eg `"36.2"`.
    ///
    /// [`Self::download`] returns an error if dlprotoc does not know the hash for the
    /// version/platform combination.
    pub fn version(&mut self, version: impl AsRef<str>) -> &mut Self {
        self.version = version.as_ref().to_string();
        self
    }

    /// Downloads and verifies protoc, extracts it, and sets `PROTOC` to the protoc exe path.
    ///
    /// If `output_dir` is not set, the downloader uses the `OUT_DIR` environment variable to find
    /// the `target` directory used by Cargo. It searches upward for the first `CACHEDIR.TAG` file
    /// that contains "created by cargo". If found, it creates and uses a subdirectory called
    /// `.dlprotoc-cache`. This allows the protoc binary to be reused across different build
    /// configurations. If the downloader cannot find the Cargo target directory, it will use
    /// `OUT_DIR`.
    ///
    /// In all cases, download will create versioned directories named `protoc-{version}-{os}-{arch}`.
    /// This allows it to support protoc version upgrades.
    ///
    /// The downloader tries the base URLs in order. If there are more URLs to try, it logs failures
    /// to stderr and tries the next URL. If it fails with the last URL, it returns the error
    /// without logging.
    ///
    /// # Errors
    ///
    /// * If no URLs are configurred.
    /// * The protoc version/platform/cpu architecture is not known
    /// * `output_dir` is set but is a file or cannot be created.
    /// * `output_dir` and `OUT_DIR` are both not set.
    /// * all downloads fail.
    pub fn download(&self) -> Result<(), Error> {
        if self.base_urls.is_empty() {
            return Err(Error::from_string(
                "no base URLs provided for downloading protoc".into(),
            ));
        }

        let os = OS::current();
        let cpu = CPUArch::current();
        let protoc_version = KnownVersion::get(&self.version, os, cpu).ok_or_else(|| {
            Error::from_string(format!(
                "unknown protoc release version={} os={os} cpu={cpu}",
                self.version,
            ))
        })?;
        let output_dir = if let Some(output_dir) = &self.output_dir {
            output_dir.clone()
        } else {
            // Find the cache path using CARGO_BUILD_OUT_ENV_VAR
            let out_dir = std::env::var(CARGO_BUILD_OUT_ENV_VAR)
                .map_err(|e| Error::with_prefix(format!("env var {CARGO_BUILD_OUT_ENV_VAR}"), e))?;

            // Use Cargo's shared cache directory, or OUT_DIR when it cannot be located.
            if let Some(target_dir) = find_target(Path::new(&out_dir)) {
                target_dir.join(".dlprotoc-cache")
            } else {
                PathBuf::from(out_dir)
            }
        };
        let unpack_dir_path = output_dir.join(format!(
            "protoc-{}-{}-{}",
            protoc_version.version, protoc_version.os, protoc_version.cpu
        ));

        // validate/create unpack_dir_path
        match fs::metadata(&unpack_dir_path) {
            Ok(stat) => {
                if stat.is_file() {
                    return Err(Error::from_string(format!(
                        "unpack directory {unpack_dir_path:?} is a file, not a directory"
                    )));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir_all(&unpack_dir_path)?;
            }
            Err(e) => {
                return Err(Error::with_prefix(
                    format!("unpack directory {}: {e}", unpack_dir_path.display()),
                    e,
                ));
            }
        }

        if has_executable_protoc(&unpack_dir_path) {
            println!(
                "dlprotoc: warning: not downloading; protoc already exists at {}",
                unpack_dir_path.display()
            );
        } else {
            let bytes = self.download_archive(&protoc_version.hash.into())?;
            write_protoc_zip_data(&unpack_dir_path, &bytes)?;
        }

        unsafe {
            std::env::set_var(
                PROST_PROTOC_ENV_VAR,
                unpack_dir_path.join(PROTOC_EXE_ZIP_PATH),
            );
        }
        Ok(())
    }

    /// Returns the protoc zip data from the first URL in `base_urls` that succeeds.
    fn download_archive(&self, expected_hash: &Output<Sha256>) -> Result<Vec<u8>, Error> {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()?;
        let mut last_error =
            Error::from_string("no base URLs provided for downloading protoc".into());
        for (index, base_url) in self.base_urls.iter().enumerate() {
            let url = make_url(base_url, OS::current(), CPUArch::current(), &self.version);
            match download_verified(&client, &url, expected_hash) {
                Ok(data) => return Ok(data),
                Err(error) => {
                    if index + 1 < self.base_urls.len() {
                        eprintln!("dlprotoc: failed downloading from {url}: {error}");
                    }
                    last_error = error;
                }
            }
        }
        Err(last_error)
    }
}

/// Returns the path to the Cargo `target` directory that contains `out_dir`.
///
/// This directory is usually named `target` but can be configured e.g. with `--target-dir`.
/// To find it, we look for a [`CACHEDIR.TAG` file](https://bford.info/cachedir/) that contains
/// "created by cargo" in the first `CACHEDIR_MAX_READ_BYTES` bytes of the file.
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

/// Returns the URL to download the protoc release. The version is the format major.minor, such as "27.0".
fn make_url(base_url: &str, os: OS, cpu: CPUArch, version: &str) -> String {
    let base_url = base_url.trim_end_matches('/');
    format!(
        "{base_url}/protocolbuffers/protobuf/releases/download/v{version}/protoc-{version}-{os}-{cpu}.zip"
    )
}

/// Downloads protoc archive bytes from the first base URL that passes hash verification.
///
/// To use Github as a base URL, pass [`GITHUB_BASE_URL`] in `base_urls`.
///
/// # Errors
///
/// Returns the last download or hash verification error if all URLs fail, or an error if the
/// list is empty or the HTTP client cannot be initialized.
pub fn download_from_base_urls(
    base_urls: &[&str],
    expected_hash: &Output<Sha256>,
) -> Result<Vec<u8>, Error> {
    ProtocDownloader::new()
        .base_urls(base_urls)
        .download_archive(expected_hash)
}

/// Downloads `url` and verifies that its SHA-256 hash is `expected_hash`.
fn download_verified(
    client: &reqwest::blocking::Client,
    url: &str,
    expected_hash: &Output<Sha256>,
) -> Result<Vec<u8>, Error> {
    const MAX_BODY_PREVIEW_BYTES: usize = 100;

    let response = client.get(url).send()?.error_for_status()?;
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

/// Hashes data using the algorithm used to verify protoc binaries (currently SHA-256). External
/// callers should not use this. It is only exported to be used by the `protochashes` tool in the
/// dlprotoc crate.
#[must_use]
pub fn protoc_hash(data: &[u8]) -> Output<Sha256> {
    Sha256::digest(data)
}

/// Downloads protoc into a cache and sets `PROTOC` so prost-build or tonic-build can find it.
///
/// Intended to be called from a Cargo build script (`build.rs`). To configure the downloader, see
/// [`ProtocDownloader`].
///
/// # Errors
///
/// See [`ProtocDownloader::download`].
pub fn download_protoc() -> Result<(), Error> {
    ProtocDownloader::new().download()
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
#[path = "../tests/common/mod.rs"]
mod test_support;

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsStr,
        io::Write,
        process::Command,
        sync::{Arc, Mutex},
    };

    use mockito::Server;
    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;
    use crate::test_support::{CACHEDIR_FILE_NAME, CACHEDIR_SIGNATURE, create_fake_target_dir};
    use versions::LATEST_VERSION;

    #[test]
    fn test_find_target() {
        const CACHEDIR_CARGO_STRING: &str = "created by cargo";
        const CACHEDIR_MAX_READ_BYTES: usize = 512;

        let tempdir = tempfile::tempdir().unwrap();
        let target = tempdir.path().join("cargo-output");
        create_fake_target_dir(&target).unwrap();
        let nested_target = target.join("debug/target");
        let out_dir = nested_target.join("build/test/out");
        fs::create_dir_all(&out_dir).unwrap();
        let cachedir_file_path = target.join(CACHEDIR_FILE_NAME);
        let nested_cachedir_file_path = nested_target.join(CACHEDIR_FILE_NAME);
        let saved_cachedir_file_path = tempdir.path().join("saved-cache-tag");
        let cargo_tag = fs::read_to_string(&cachedir_file_path).unwrap();

        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        assert_eq!(find_target(&target), Some(target.as_path()));

        fs::rename(&cachedir_file_path, &saved_cachedir_file_path).unwrap();
        assert_eq!(find_target(&out_dir), None);
        fs::write(&nested_cachedir_file_path, CACHEDIR_SIGNATURE).unwrap();
        assert_eq!(find_target(&out_dir), None);
        fs::write(
            &nested_cachedir_file_path,
            format!("not a cache directory tag\n{CACHEDIR_CARGO_STRING}\n"),
        )
        .unwrap();
        assert_eq!(find_target(&out_dir), None);

        fs::rename(&saved_cachedir_file_path, &cachedir_file_path).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        fs::write(&nested_cachedir_file_path, CACHEDIR_SIGNATURE).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        fs::copy(&cachedir_file_path, &nested_cachedir_file_path).unwrap();
        assert_eq!(find_target(&out_dir), Some(nested_target.as_path()));
        assert_eq!(find_target(&nested_target), Some(nested_target.as_path()));

        let padding = " ".repeat(
            CACHEDIR_MAX_READ_BYTES - CACHEDIR_SIGNATURE.len() - CACHEDIR_CARGO_STRING.len(),
        );
        fs::write(
            &nested_cachedir_file_path,
            format!("{CACHEDIR_SIGNATURE}{padding}{CACHEDIR_CARGO_STRING}"),
        )
        .unwrap();
        assert_eq!(find_target(&out_dir), Some(nested_target.as_path()));
        fs::write(
            &nested_cachedir_file_path,
            format!("{CACHEDIR_SIGNATURE} {padding}{CACHEDIR_CARGO_STRING}"),
        )
        .unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));

        fs::write(&nested_cachedir_file_path, format!(" {cargo_tag}")).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
        fs::remove_file(&nested_cachedir_file_path).unwrap();
        fs::create_dir(&nested_cachedir_file_path).unwrap();
        assert_eq!(find_target(&out_dir), Some(target.as_path()));
    }

    #[test]
    fn test_make_url() {
        let url = make_url(GITHUB_BASE_URL, OS::Linux, CPUArch::X86_64, "27.0");
        assert_eq!(
            url,
            "https://github.com/protocolbuffers/protobuf/releases/download/v27.0/protoc-27.0-linux-x86_64.zip"
        );

        let url = make_url(GITHUB_BASE_URL, OS::OSX, CPUArch::AArch64, "26.1");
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
    fn test_downloader_uses_base_url_and_verifies_hash() {
        const BODY: &str = "unexpected mirror content";
        let os = OS::current();
        let cpu = CPUArch::current();
        let path = format!(
            "/internal/mirror/github-releases/protocolbuffers/protobuf/releases/download/v{LATEST_VERSION}/protoc-{LATEST_VERSION}-{os}-{cpu}.zip"
        );
        let expected_hash = hex_string(&KnownVersion::get(LATEST_VERSION, os, cpu).unwrap().hash);
        let tempdir = tempfile::tempdir().unwrap();
        let mut server = Server::new();
        for suffix in ["", "/"] {
            let response = server
                .mock("GET", path.as_str())
                .with_status(200)
                .with_body(BODY)
                .expect(1)
                .create();
            let base_url = format!("{}/internal/mirror/github-releases{suffix}", server.url());

            let error = ProtocDownloader::new()
                .base_urls([&base_url])
                .output_dir(tempdir.path().join("protoc"))
                .download()
                .unwrap_err()
                .to_string();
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
    fn test_mirrors_are_tried_in_order_until_hash_verification_succeeds() {
        const BODY: &[u8] = b"expected archive";
        let mut server = Server::new();
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let base_urls: Vec<_> = (0..4)
            .map(|index| format!("{}/{index}", server.url()))
            .collect();
        let mocks: Vec<_> = (0..4)
            .map(|index| {
                let path = make_url(
                    &format!("/{index}"),
                    OS::current(),
                    CPUArch::current(),
                    LATEST_VERSION,
                );
                let attempts = Arc::clone(&attempts);
                server
                    .mock("GET", path.as_str())
                    .with_status(if index == 0 { 503 } else { 200 })
                    .with_body_from_request(move |_| {
                        attempts.lock().unwrap().push(index);
                        if index == 1 {
                            b"tampered archive".to_vec()
                        } else {
                            BODY.to_vec()
                        }
                    })
                    .expect(usize::from(index != 3))
                    .create()
            })
            .collect();
        let data = ProtocDownloader::new()
            .base_urls(base_urls)
            .download_archive(&protoc_hash(BODY))
            .unwrap();

        assert_eq!(data, BODY);
        assert_eq!(*attempts.lock().unwrap(), [0, 1, 2]);
        for response in mocks {
            response.assert();
        }
    }

    #[test]
    fn test_all_mirrors_failing_returns_the_last_error() {
        let mut server = Server::new();
        let first_path = make_url("/first", OS::current(), CPUArch::current(), LATEST_VERSION);
        let last_path = make_url("/last", OS::current(), CPUArch::current(), LATEST_VERSION);
        let first = server
            .mock("GET", first_path.as_str())
            .with_status(503)
            .create();
        let last = server
            .mock("GET", last_path.as_str())
            .with_status(404)
            .create();
        let first_url = format!("{}/first", server.url());
        let last_url = format!("{}/last", server.url());

        let error = ProtocDownloader::new()
            .base_urls([&first_url, &last_url])
            .download_archive(&protoc_hash(b"archive"))
            .unwrap_err()
            .to_string();

        first.assert();
        last.assert();
        drop(server);
        assert!(error.contains(&last_url), "{error}");
        assert!(error.contains("404"), "{error}");
        assert!(!error.contains(&first_url), "{error}");
    }

    #[test]
    fn test_empty_mirror_list_is_rejected() {
        let base_urls: &[&str] = &[];
        let error = ProtocDownloader::new()
            .base_urls(base_urls)
            .download()
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "no base URLs provided for downloading protoc"
        );
    }

    #[test]
    fn test_unknown_protoc_version_is_rejected() {
        let error = ProtocDownloader::new()
            .version("unknown-version")
            .download()
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "unknown protoc release version=unknown-version os={} cpu={}",
                OS::current(),
                CPUArch::current()
            )
        );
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

        let client = reqwest::blocking::Client::new();
        let data = download_verified(&client, &url, &protoc_hash(BODY)).unwrap();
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
        let client = reqwest::blocking::Client::new();
        let error = download_verified(&client, &url, &expected_hash)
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

        let client = reqwest::blocking::Client::new();
        let error = download_verified(&client, &url, &protoc_hash(EXPECTED_BODY)).unwrap_err();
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
        let output_dir = tempdir.path().join("custom-protoc");
        ProtocDownloader::new()
            .base_urls(["https://protoc-download.invalid", GITHUB_BASE_URL])
            .output_dir(&output_dir)
            .download()?;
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
        assert_eq!(
            Path::new(&protoc_path),
            output_dir
                .join(format!(
                    "protoc-{LATEST_VERSION}-{}-{}",
                    OS::current(),
                    CPUArch::current()
                ))
                .join(PROTOC_EXE_ZIP_PATH)
        );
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
