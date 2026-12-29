#[cfg(windows)]
pub struct HkcuAssociationStore {
    classes_prefix: String,
    machine: bool,
}

#[cfg(windows)]
impl HkcuAssociationStore {
    pub fn user_classes() -> Self {
        Self {
            classes_prefix: "Software\\Classes".to_string(),
            machine: false,
        }
    }

    /// The machine-scope store: same `Software\Classes` layout rooted at
    /// `HKLM` (niubash#1144 §8.2).
    pub fn machine_classes() -> Self {
        Self {
            classes_prefix: "Software\\Classes".to_string(),
            machine: true,
        }
    }

    pub fn for_scope(scope: AssociationScope) -> Self {
        match scope {
            AssociationScope::User => Self::user_classes(),
            AssociationScope::Machine => Self::machine_classes(),
        }
    }

    fn root_key(&self) -> windows_sys::Win32::System::Registry::HKEY {
        if self.machine {
            windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE
        } else {
            windows_sys::Win32::System::Registry::HKEY_CURRENT_USER
        }
    }

    #[cfg(test)]
    pub fn with_prefix(classes_prefix: impl Into<String>) -> Self {
        Self {
            classes_prefix: classes_prefix.into(),
            machine: false,
        }
    }

    fn full_subkey(&self, subkey: &str) -> String {
        if subkey.is_empty() {
            self.classes_prefix.clone()
        } else {
            format!("{}\\{subkey}", self.classes_prefix)
        }
    }
}

#[cfg(windows)]
mod win_reg {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW, HKEY, KEY_READ, KEY_WRITE,
        REG_EXPAND_SZ, REG_NONE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: HKEY,
            lpsubkey: *const u16,
            reserved: u32,
            lpclass: *const u16,
            dwoptions: u32,
            samdesired: u32,
            lpsecurityattributes: *const core::ffi::c_void,
            phkresult: *mut HKEY,
            lpdwdisposition: *mut u32,
        ) -> u32;
        fn RegSetValueExW(
            hkey: HKEY,
            lpvaluename: *const u16,
            reserved: u32,
            dwtype: u32,
            lpdata: *const u8,
            cbdata: u32,
        ) -> u32;
        fn RegDeleteValueW(hkey: HKEY, lpvaluename: *const u16) -> u32;
        fn RegDeleteKeyW(hkey: HKEY, lpsubkey: *const u16) -> u32;
    }

    fn to_wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn read_string_value(
        root: HKEY,
        full_subkey: &str,
        value_name: Option<&str>,
    ) -> Option<String> {
        let mut key: HKEY = std::ptr::null_mut();
        let opened =
            unsafe { RegOpenKeyExW(root, to_wide(full_subkey).as_ptr(), 0, KEY_READ, &mut key) };
        if opened != ERROR_SUCCESS {
            return None;
        }
        let name_wide = value_name.map(to_wide);
        let name_ptr = name_wide
            .as_ref()
            .map(|v| v.as_ptr())
            .unwrap_or(std::ptr::null());
        let mut buf = vec![0u16; 1024];
        let mut len = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let mut ty = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_ptr,
                std::ptr::null(),
                &mut ty,
                buf.as_mut_ptr() as *mut u8,
                &mut len,
            )
        };
        unsafe {
            RegCloseKey(key);
        }
        if status != ERROR_SUCCESS || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
            return None;
        }
        let chars = (len as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..chars]);
        Some(text.trim_end_matches('\0').to_string())
    }

    pub(super) fn write_string_value(
        root: HKEY,
        full_subkey: &str,
        value_name: Option<&str>,
        value: &str,
    ) -> anyhow::Result<()> {
        let mut key: HKEY = std::ptr::null_mut();
        let created = unsafe {
            RegCreateKeyExW(
                root,
                to_wide(full_subkey).as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if created != ERROR_SUCCESS {
            anyhow::bail!("RegCreateKeyExW({full_subkey}) failed with code {created}");
        }
        let name_wide = value_name.map(to_wide);
        let name_ptr = name_wide
            .as_ref()
            .map(|v| v.as_ptr())
            .unwrap_or(std::ptr::null());
        let data_wide = to_wide(value);
        let byte_len = (data_wide.len() * std::mem::size_of::<u16>()) as u32;
        let status = unsafe {
            RegSetValueExW(
                key,
                name_ptr,
                0,
                REG_SZ,
                data_wide.as_ptr() as *const u8,
                byte_len,
            )
        };
        unsafe {
            RegCloseKey(key);
        }
        if status != ERROR_SUCCESS {
            anyhow::bail!("RegSetValueExW({full_subkey}) failed with code {status}");
        }
        Ok(())
    }

    pub(super) fn write_none_value(
        root: HKEY,
        full_subkey: &str,
        value_name: &str,
    ) -> anyhow::Result<()> {
        let mut key: HKEY = std::ptr::null_mut();
        let created = unsafe {
            RegCreateKeyExW(
                root,
                to_wide(full_subkey).as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut key,
                std::ptr::null_mut(),
            )
        };
        if created != ERROR_SUCCESS {
            anyhow::bail!("RegCreateKeyExW({full_subkey}) failed with code {created}");
        }
        let name_wide = to_wide(value_name);
        let status =
            unsafe { RegSetValueExW(key, name_wide.as_ptr(), 0, REG_NONE, std::ptr::null(), 0) };
        unsafe {
            RegCloseKey(key);
        }
        if status != ERROR_SUCCESS {
            anyhow::bail!("RegSetValueExW({full_subkey}\\{value_name}) failed with code {status}");
        }
        Ok(())
    }

    pub(super) fn delete_value(
        root: HKEY,
        full_subkey: &str,
        value_name: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut key: HKEY = std::ptr::null_mut();
        let opened =
            unsafe { RegOpenKeyExW(root, to_wide(full_subkey).as_ptr(), 0, KEY_WRITE, &mut key) };
        if opened == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if opened != ERROR_SUCCESS {
            anyhow::bail!("RegOpenKeyExW({full_subkey}) failed with code {opened}");
        }
        let name_wide = value_name.map(to_wide);
        let name_ptr = name_wide
            .as_ref()
            .map(|v| v.as_ptr())
            .unwrap_or(std::ptr::null());
        let status = unsafe { RegDeleteValueW(key, name_ptr) };
        unsafe {
            RegCloseKey(key);
        }
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            anyhow::bail!("RegDeleteValueW({full_subkey}) failed with code {status}");
        }
        Ok(())
    }

    pub(super) fn list_value_names(root: HKEY, full_subkey: &str) -> Vec<String> {
        let mut key: HKEY = std::ptr::null_mut();
        let opened =
            unsafe { RegOpenKeyExW(root, to_wide(full_subkey).as_ptr(), 0, KEY_READ, &mut key) };
        if opened != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut index = 0u32;
        loop {
            let mut buf = vec![0u16; 256];
            let mut len = buf.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    key,
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            let name = String::from_utf16_lossy(&buf[..len as usize]);
            if !name.is_empty() {
                names.push(name);
            }
            index += 1;
        }
        unsafe {
            RegCloseKey(key);
        }
        names
    }

    pub(super) fn delete_known_tree(root: HKEY, full_subkey: &str) -> anyhow::Result<()> {
        let leaves = [
            format!("{full_subkey}\\shell\\open\\command"),
            format!("{full_subkey}\\shell\\open"),
            format!("{full_subkey}\\shell"),
            format!("{full_subkey}\\DefaultIcon"),
            full_subkey.to_string(),
        ];
        for key_path in leaves {
            let status = unsafe { RegDeleteKeyW(root, to_wide(&key_path).as_ptr()) };
            if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
                // Keep sweeping upward best-effort; if the root still fails for
                // another reason, surface it on the root key.
                if key_path == full_subkey {
                    anyhow::bail!("RegDeleteKeyW({key_path}) failed with code {status}");
                }
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
impl AssociationStore for HkcuAssociationStore {
    fn read_default(&self, subkey: &str) -> Option<String> {
        win_reg::read_string_value(self.root_key(), &self.full_subkey(subkey), None)
    }

    fn write_default(&mut self, subkey: &str, value: &str) -> anyhow::Result<()> {
        win_reg::write_string_value(self.root_key(), &self.full_subkey(subkey), None, value)
    }

    fn delete_default(&mut self, subkey: &str) -> anyhow::Result<()> {
        win_reg::delete_value(self.root_key(), &self.full_subkey(subkey), None)
    }

    fn read_string(&self, subkey: &str, name: &str) -> Option<String> {
        win_reg::read_string_value(self.root_key(), &self.full_subkey(subkey), Some(name))
    }

    fn write_string(&mut self, subkey: &str, name: &str, value: &str) -> anyhow::Result<()> {
        win_reg::write_string_value(
            self.root_key(),
            &self.full_subkey(subkey),
            Some(name),
            value,
        )
    }

    fn write_none_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
        win_reg::write_none_value(self.root_key(), &self.full_subkey(subkey), name)
    }

    fn delete_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
        win_reg::delete_value(self.root_key(), &self.full_subkey(subkey), Some(name))
    }

    fn list_value_names(&self, subkey: &str) -> Vec<String> {
        win_reg::list_value_names(self.root_key(), &self.full_subkey(subkey))
    }

    fn delete_key_tree(&mut self, subkey: &str) -> anyhow::Result<()> {
        win_reg::delete_known_tree(self.root_key(), &self.full_subkey(subkey))
    }

    fn read_user_choice_prog_id(&self, ext: &str) -> Option<String> {
        let key = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\{ext}\\UserChoice"
        );
        win_reg::read_string_value(
            windows_sys::Win32::System::Registry::HKEY_CURRENT_USER,
            &key,
            Some("ProgId"),
        )
    }
}

/// Tell the shell its file-association cache is stale. Microsoft's
/// association guidance requires `SHChangeNotify(SHCNE_ASSOCCHANGED)`
/// after any association write; without it Explorer can keep serving the
/// previous Open-with list and `.sh` default until it restarts. (Inno only
/// does this itself for `ChangesAssociations=yes` [Registry] writes; the
/// installer routes through this CLI instead.)
#[cfg(windows)]
fn notify_association_change() {
    use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    // SAFETY: SHCNE_ASSOCCHANGED takes no items; both item pointers are
    // documented to be NULL for this event.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}
