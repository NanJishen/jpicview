//! Scratch files for tests.

use std::path::PathBuf;

/// A path unique to this test run and `name`.
pub fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("jpicview-test-{}-{name}", std::process::id()))
}
