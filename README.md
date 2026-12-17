# dlprotoc: Download protoc for Cargo build scripts

[![Crates.io Version](https://img.shields.io/crates/v/dlprotoc)](https://crates.io/crates/dlprotoc)
[![Docs.rs Link](https://img.shields.io/docsrs/dlprotoc)](https://docs.rs/dlprotoc/latest/dlprotoc/)

This crate downloads the
[official binary releases of `protoc` from Google's protobuf Github repo](https://github.com/protocolbuffers/protobuf),
verifies a SHA256 hash, then extracts it. It is intended to be used in Cargo build scripts (`build.rs`) with Prost or Tonic, so you don't need to have `protoc` installed to build Rust projects that use Protocol Buffers.

This fixes Cargo errors like the following:

```
error: failed to run custom build command for `example v0.1.0 (/home/user/example)`

Caused by:
  process didn't exit successfully: `target/debug/build/example-3f5090329e3c4e4b/build-script-build` (exit status: 1)
  --- stderr
  Error: Custom { kind: NotFound, error: "Could not find `protoc`. If `protoc` is installed, try setting the `PROTOC` environment variable to the path of the `protoc` binary. To install it on Debian, run `apt-get install protobuf-compiler`. It is also available at https://github.com/protocolbuffers/protobuf/releases  For more information: https://docs.rs/prost-build/#sourcing-protoc" }
```

An alternative is the [protobuf-src crate](https://crates.io/crates/protobuf-src), which compiles protoc from source. Unfortunately, compiling protoc is quite slow (approximately 2 minutes on my 4 core Intel desktop from 2020), and requires `cmake` and a C++ compiler. This crate requires Rust and a C/C++ compiler for Rustls/AWS-LC.


## Quick Start

Add `dlprotoc` to `Cargo.toml` in the `[build-dependencies]` section:

```toml
[build-dependencies]
dlprotoc = "0"
```

In `build.rs`, call `dlprotoc::download_protoc()` before calling `compile_protos(...)`:

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    dlprotoc::download_protoc()?;
    prost_build::compile_protos(&["src/example.proto"], &["src/"])?;
    Ok(())
}
```

For a complete example, see [protoc-cargo-example-rs](https://github.com/evanj/protoc-cargo-example-rs).


## Cache Policy

This crate unpacks protoc releases into a directory matching the protoc version and host: `protoc-{version}-{os}-{arch}`. By default, looks for Cargo's `target` directory, and uses `target/.dlprotoc-cache` so protoc is downloaded once per repository, rather than once per build configuration. If dlprotoc cannot find Cargo's target directory, it creates the protoc directory in Cargo's `OUT_DIR` environment variable. Note: This is an intentional violation of Cargo's [policy for build scripts](https://doc.rust-lang.org/cargo/reference/build-scripts.html#outputs-of-the-build-script) ("scripts should not modify any files outside of that directory").


## Downloading from a mirror

Use `ProtocDownloader` to configure a list of base URLs to try. Each base URL replaces `https://github.com/` in the Github Releases URL. For example, calling `base_urls(["https://example.com/xyz/"])` will download from the URL: `https://example.com/xyz/protocolbuffers/protobuf/releases/download/v36.2/protoc-36.2-linux-aarch_64.zip`. To try Github, add `GITHUB_BASE_URL` to the `base_urls` list.


## Trust/Security

This downloads pre-compiled executables from Github, which is somewhat dangerous. I have tried to be somewhat paranoid, but you need to trust that the following are true:

* The Google Protobuf maintainers only upload safe/non-malicious protoc binaries to Github.
* The SHA256 hashes in the dlprotoc code correspond to the Protobuf releases.
* The dlprotoc crate only unpacks protoc binaries after verifying them.
* Crates.io must give you a non-malicious version of the dlprotoc crate.


## Updating to new protoc releases (for maintainers)

1. Run: `cargo run -- (version e.g 27.0)`
2. Append the printed struct definitions into the `KNOWN_VERSIONS` array in `versions.rs`.
3. Run `make` to execute all checks.
4. Update the version in `Cargo.toml` to include the version of protoc. E.g. `"0.1.0+27.0"`.
5. Send a pull request.


## Releasing the crate (for maintainers)

1. Test it: `make && cargo publish --dry-run`
2. Publish to crates.io: `cargo publish`
3. Tag the release: `(VERSION=$(cargo pkgid | sed 's/.*@//'); git tag -a "v$VERSION" -m "release version $VERSION")`
4. Push the tag: `git push --tags`
5. Create a release from the existing tag on Github: Go to [Tags](https://github.com/evanj/dlprotoc-rs/tags), click the "..." menu, choose Create Release.
