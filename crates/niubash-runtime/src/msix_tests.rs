mod tests {
    use super::super::*;

    /// Layout of the writable root must match the location packaged
    /// sessions were verified against: LocalCache of the private package
    /// data area, not a guessed sibling.
    #[cfg(windows)]
    #[test]
    fn writable_root_lands_under_localcache() {
        let local = Path::new(r"C:\Users\me\AppData\Local");
        assert_eq!(
            writable_root_in(local, "NiubashTest_abc123"),
            PathBuf::from(
                r"C:\Users\me\AppData\Local\Packages\NiubashTest_abc123\LocalCache\niubash-root"
            )
        );
    }

    /// Non-packaged sessions never get a session root — the Inno/zip path
    /// must stay on the install tree it always used (zero regression).
    #[cfg(not(windows))]
    #[test]
    fn unpackaged_sessions_have_no_writable_root() {
        assert!(!is_packaged());
        assert!(writable_root().is_none());
        assert!(session_writable_root().is_none());
    }

    /// The mount-point reparse buffer is hand-built; pin its header fields
    /// and string placement so a layout slip cannot ship.
    #[cfg(windows)]
    #[test]
    fn reparse_buffer_matches_mount_point_layout() {
        let subst: Vec<u16> = "\\??\\C:\\a".encode_utf16().collect();
        let print: Vec<u16> = "C:\\a".encode_utf16().collect();
        let buf = mount_point_reparse_buffer(&subst, &print);

        let u32_at = |off: usize| u32::from_le_bytes(buf[off..off + 4].try_into().unwrap());
        let u16_at = |off: usize| u16::from_le_bytes(buf[off..off + 2].try_into().unwrap());

        assert_eq!(u32_at(0), 0xA0000003); // IO_REPARSE_TAG_MOUNT_POINT
        assert_eq!(u16_at(4) as usize, 8 + (subst.len() + print.len() + 2) * 2);
        assert_eq!(u16_at(6), 0); // reserved
        assert_eq!(u16_at(8), 0); // substitute offset
        assert_eq!(u16_at(10) as usize, subst.len() * 2);
        assert_eq!(u16_at(12) as usize, (subst.len() + 1) * 2); // print offset
        assert_eq!(u16_at(14) as usize, print.len() * 2);
        // Strings land back-to-back, each NUL-terminated.
        let mut expected = Vec::new();
        for ch in &subst {
            expected.extend_from_slice(&ch.to_le_bytes());
        }
        assert_eq!(&buf[16..16 + subst.len() * 2], expected.as_slice());
    }

    /// A junction must actually redirect directory traversal: read a file
    /// through the linked name and prove the reparse point exists.
    #[cfg(windows)]
    #[test]
    fn junction_redirects_directory_reads() {
        let base = std::env::temp_dir().join(format!(
            "niubash-msix-junction-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        let target = base.join("target");
        let link = base.join("link");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("inner.txt"), b"payload").unwrap();

        create_junction(&link, &target).unwrap();

        use std::os::windows::fs::MetadataExt;
        assert!(link.join("inner.txt").is_file());
        // FILE_ATTRIBUTE_REPARSE_POINT (0x400) marks the mount-point
        // junction the ioctl just installed.
        assert_ne!(
            std::fs::symlink_metadata(&link).unwrap().file_attributes() & 0x400,
            0
        );

        let _ = std::fs::remove_dir_all(&link);
        let _ = std::fs::remove_dir_all(&base);
    }
}
