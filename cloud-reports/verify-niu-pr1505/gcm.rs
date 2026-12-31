// Diagnose the two Linux failures using the actual candidate generator.
mod niugit {
    use std::path::{Path, PathBuf};
    include!("candidates.rs");
}

fn main() {
    let candidates = niugit::host_gcm_candidates_from_env(
        Some(std::ffi::OsStr::new(r"C:\Program Files")),
        None,
        None,
        None,
    );
    for prefix in ["mingw64", "ucrt64"] {
        let name = format!(r"C:\Program Files\Git\{prefix}\bin\git-credential-manager.exe");
        let candidate = candidates
            .iter()
            .find(|p| p.ends_with(format!("{prefix}/bin/git-credential-manager.exe")))
            .unwrap();
        println!(
            "{} matches={}",
            candidate.display(),
            candidates.contains(&name.into())
        );
    }
}
