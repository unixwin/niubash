mod tests {
    use super::super::*;

    #[test]
    fn origin_tail_extraction() {
        assert_eq!(
            origin_tail("https://github.com/rcaloras/bash-preexec.git"),
            "bash-preexec"
        );
        assert_eq!(origin_tail("https://example.com/x/y/"), "y");
        assert_eq!(origin_tail("D:/tmp/my plugin"), "my plugin");
        assert_eq!(origin_tail(""), "");
    }

    #[test]
    fn install_id_derivation() {
        let omb = adapter_for("oh-my-bash").unwrap();
        let bpkg = adapter_for("bpkg").unwrap();
        let file = adapter_for("file").unwrap();
        // One-per-machine managers keep the manager id.
        assert_eq!(
            derive_install_id(omb, "https://x/y.git", None).unwrap(),
            "oh-my-bash"
        );
        assert!(!omb.per_install_id());
        // Per-install shapes (wild file sources, adopted bpkg trees) derive
        // from the origin tail — one source per package.
        assert!(bpkg.per_install_id());
        assert_eq!(
            derive_install_id(bpkg, "https://github.com/a/bpkg-pkg.git", None).unwrap(),
            "bpkg-pkg"
        );
        assert_eq!(
            derive_install_id(file, "https://github.com/a/b.git", None).unwrap(),
            "b"
        );
        // Explicit ids win and are sanitized.
        assert_eq!(
            derive_install_id(file, "https://x/y.git", Some("My Plugin!")).unwrap(),
            "My-Plugin"
        );
        assert!(derive_install_id(file, "", None).is_err());
    }

    #[test]
    fn manager_table_is_the_catalog_backbone() {
        let ids: Vec<&str> = MANAGER_DESCRIPTORS.iter().map(|d| d.id).collect();
        assert_eq!(ids, ["oh-my-bash", "bash-it", "bash-completion", "bpkg"]);
        // Every row is complete enough to describe itself.
        for descriptor in MANAGER_DESCRIPTORS {
            assert!(!descriptor.summary.is_empty());
            assert!(!descriptor.license.is_empty());
        }
        // The local-install manager carries the note and the per-package id
        // scope; catalog managers do not need either.
        let bpkg = &MANAGER_DESCRIPTORS[3];
        assert!(bpkg.origin.is_none());
        assert!(bpkg.install_note.unwrap().contains("bpkg install"));
        assert!(bpkg.per_install_id);
        assert!(MANAGER_DESCRIPTORS[..3].iter().all(|d| !d.per_install_id));
    }

    /// Fingerprint honesty against the REAL upstream layouts (1.3.1 F6):
    /// bash-it's vendored composure library moved from
    /// `lib/composure.bash` (2.x releases) out of the tree — upstream main
    /// carries `lib/utilities.bash` instead, and 1.3.0's fingerprint
    /// required BOTH old markers, so a plain `niu plugin sync` of the real
    /// repo failed "does not look like 'bash-it'" and the startup
    /// bootstrap retried the full clone on every terminal. The fixture
    /// trees below mirror the marker files of the actual checkouts
    /// (verified against fresh clones, 2026-10-02); both generations must
    /// detect, and an OMB tree must still NOT match bash-it.
    #[test]
    fn bash_it_fingerprint_accepts_both_real_upstream_generations() {
        let adapter = adapter_for("bash-it").unwrap();

        // Current upstream main: bash_it.sh + lib/utilities.bash + the
        // singular completion/ dir (not OMB's plural completions/).
        let temp = std::env::temp_dir().join(format!(
            "niu-desc-bashit-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let modern = temp.join("modern");
        fs::create_dir_all(modern.join("lib")).unwrap();
        fs::create_dir_all(modern.join("completion/available")).unwrap();
        fs::create_dir_all(modern.join("aliases/available")).unwrap();
        fs::create_dir_all(modern.join("themes/bakke")).unwrap();
        fs::write(modern.join("bash_it.sh"), "# loader\n").unwrap();
        fs::write(modern.join("lib/utilities.bash"), "# utilities\n").unwrap();
        fs::write(
            modern.join("completion/available/docker.completion.bash"),
            "# docker\n",
        )
        .unwrap();
        fs::write(modern.join("aliases/available/apt.aliases.bash"), "# apt\n").unwrap();
        fs::write(
            modern.join("themes/bakke/bakke.theme.bash"),
            "PS1='bakke> '\n",
        )
        .unwrap();
        assert!(adapter.detect(&modern), "real main layout must detect");
        let assets = adapter.list_assets(&modern);
        let names: Vec<&str> = assets.iter().map(|a| a.name.as_str()).collect();
        assert!(names.contains(&"docker"), "completion asset: {names:?}");
        assert!(names.contains(&"apt"), "alias asset: {names:?}");
        assert!(names.contains(&"bakke"), "theme asset: {names:?}");

        // 2.x releases: composure.bash instead of utilities.bash.
        let legacy = temp.join("legacy");
        fs::create_dir_all(legacy.join("lib")).unwrap();
        fs::write(legacy.join("bash_it.sh"), "# loader\n").unwrap();
        fs::write(legacy.join("lib/composure.bash"), "# composure\n").unwrap();
        assert!(adapter.detect(&legacy), "2.x layout must still detect");

        // The root loader alone (no lib marker of either generation) does
        // not match — and neither does a full oh-my-bash tree.
        let bare = temp.join("bare");
        fs::create_dir_all(&bare).unwrap();
        fs::write(bare.join("bash_it.sh"), "# loader\n").unwrap();
        assert!(!adapter.detect(&bare), "loader alone is not a fingerprint");
        let omb = temp.join("omb");
        fs::create_dir_all(&omb).unwrap();
        fs::write(omb.join("oh-my-bash.sh"), "# omb\n").unwrap();
        assert!(!adapter.detect(&omb), "an OMB tree is not bash-it");

        let _ = fs::remove_dir_all(&temp);
    }
}
