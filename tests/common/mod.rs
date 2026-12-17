use std::{fs, io, path::Path};

// Copied from find_target.
pub const CACHEDIR_FILE_NAME: &str = "CACHEDIR.TAG";
pub const CACHEDIR_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

pub fn create_fake_target_dir(target_dir: &Path) -> io::Result<()> {
    const CACHEDIR_COMMENT: &str = "# This file is a cache directory tag created by cargo.";

    fs::create_dir_all(target_dir)?;
    fs::write(
        target_dir.join(CACHEDIR_FILE_NAME),
        format!("{CACHEDIR_SIGNATURE}\n{CACHEDIR_COMMENT}\n"),
    )
}
