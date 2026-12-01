//! downloads a version of protoc and prints hashes for all OSes and CPU architectures.

use std::fmt::Write;

use dlprotoc::{CPUArch, Error, OS, protoc_hash};

/// Downloads a protoc release without hash verification.
fn download_unverified(os: OS, cpu: CPUArch, version: &str) -> Result<Vec<u8>, Error> {
    let url = format!(
        "https://github.com/protocolbuffers/protobuf/releases/download/v{version}/protoc-{version}-{os}-{cpu}.zip"
    );
    let response = reqwest::blocking::get(url)?.error_for_status()?;
    let bytes = response.bytes()?;
    Ok(bytes.to_vec())
}

fn hex_string(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(output, "{byte:02x}").expect("writing to a string cannot fail");
    }
    output
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().collect::<Vec<String>>();
    if args.len() != 2 {
        eprintln!("Usage: protochashes (protoc version e.g 27.0)");
        std::process::exit(1);
    }
    let version = args[1].as_str();

    for os in OS::all() {
        for cpu in CPUArch::all() {
            let bytes = download_unverified(*os, *cpu, version)?;
            let hash = protoc_hash(&bytes);

            println!("KnownVersion {{");
            println!("    os: OS::{},", os.rust_identifier());
            println!("    cpu: CPUArch::{},", cpu.code_label());
            println!("    version: {version:#?},");
            println!("    hash: hex!(\"{}\"),", hex_string(&hash));
            println!("}},");
        }
    }

    Ok(())
}
