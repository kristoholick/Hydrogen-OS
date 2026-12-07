//! Paths: `/` alone, or `/name/name/...`. No empty names (`//`), no `.` or `..`, no trailing
//! `/`, no control characters. Kept strict on purpose: one spelling per file.

use alloc::vec::Vec;

/// Longest name of one file or folder, in bytes.
pub const NAME_MAX: usize = 255;
/// Most folders a path may go down.
pub const DEPTH_MAX: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PathError {
    /// Does not start with `/`.
    NotAbsolute,
    /// An empty, `.`, `..`, too long or otherwise forbidden name.
    BadName,
    TooDeep,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && name != "."
        && name != ".."
        && !name.chars().any(|c| c == '/' || c.is_control())
}

/// The names in an absolute path, in order (`/` gives none).
pub fn split(path: &str) -> Result<Vec<&str>, PathError> {
    let rest = path.strip_prefix('/').ok_or(PathError::NotAbsolute)?;
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    relative(rest)
}

/// The names in a relative path such as `apps/hello`.
pub fn relative(path: &str) -> Result<Vec<&str>, PathError> {
    let names: Vec<&str> = path.split('/').collect();
    if names.len() > DEPTH_MAX {
        return Err(PathError::TooDeep);
    }
    if !names.iter().all(|n| valid_name(n)) {
        return Err(PathError::BadName);
    }
    Ok(names)
}
