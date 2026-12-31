// Isolate the session order on Linux. Only the package-root query is simulated.
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

mod msix {
    pub fn session_writable_root() -> Option<std::path::PathBuf> {
        Some("links".into())
    }
}

include!(env!("PATH_ENV_SOURCE"));
include!(env!("INJECTION_SOURCE"));

fn main() {
    let exe = Path::new("pkg/usr/bin/winuxcmd.exe");
    prepend_root_dirs_to_path(Path::new("pkg"), exe).unwrap();
    prepend_session_link_dirs(exe);
    println!("{}", std::env::var("PATH").unwrap());
}
