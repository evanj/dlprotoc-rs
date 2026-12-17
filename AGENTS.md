* Don't edit README.md: make suggestions and ask for confirmation.
* Use `make` to execute all final tests and checks.

# Rust style

* `to_owned`: Prefer type-specific ownership methods. E.g. Use `.to_string` or `.to_path_buf` instead of `.to_owned`. This is easier to read because the result type is part of the name, instead of needing to know the receiver's type.  
    * Exceptions: generic code must use to_owned, and some types don't have specific versions.
* Use the least visibility possible. E.g. try `pub(crate)` before `pub`.
