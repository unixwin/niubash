/// Abstract registry surface rooted at `HKCU\Software\Classes`.
pub trait AssociationStore {
    fn read_default(&self, subkey: &str) -> Option<String>;
    fn write_default(&mut self, subkey: &str, value: &str) -> anyhow::Result<()>;
    fn delete_default(&mut self, subkey: &str) -> anyhow::Result<()>;
    fn read_string(&self, subkey: &str, name: &str) -> Option<String>;
    fn write_string(&mut self, subkey: &str, name: &str, value: &str) -> anyhow::Result<()>;
    fn write_none_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()>;
    fn delete_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()>;
    fn list_value_names(&self, subkey: &str) -> Vec<String>;
    fn delete_key_tree(&mut self, subkey: &str) -> anyhow::Result<()>;
    fn read_user_choice_prog_id(&self, ext: &str) -> Option<String>;
}

/// In-memory [`AssociationStore`] for unit tests and non-Windows verification.
#[derive(Debug, Default, Clone)]
pub struct InMemoryAssociationStore {
    defaults: BTreeMap<String, String>,
    strings: BTreeMap<(String, String), String>,
    none_values: BTreeSet<(String, String)>,
    user_choices: BTreeMap<String, String>,
}

impl InMemoryAssociationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_user_choice(&mut self, ext: &str, prog_id: &str) {
        self.user_choices
            .insert(ext.to_string(), prog_id.to_string());
    }
}

impl AssociationStore for InMemoryAssociationStore {
    fn read_default(&self, subkey: &str) -> Option<String> {
        self.defaults.get(subkey).cloned()
    }

    fn write_default(&mut self, subkey: &str, value: &str) -> anyhow::Result<()> {
        self.defaults.insert(subkey.to_string(), value.to_string());
        Ok(())
    }

    fn delete_default(&mut self, subkey: &str) -> anyhow::Result<()> {
        self.defaults.remove(subkey);
        Ok(())
    }

    fn read_string(&self, subkey: &str, name: &str) -> Option<String> {
        self.strings
            .get(&(subkey.to_string(), name.to_string()))
            .cloned()
    }

    fn write_string(&mut self, subkey: &str, name: &str, value: &str) -> anyhow::Result<()> {
        self.strings
            .insert((subkey.to_string(), name.to_string()), value.to_string());
        Ok(())
    }

    fn write_none_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
        self.none_values
            .insert((subkey.to_string(), name.to_string()));
        Ok(())
    }

    fn delete_value(&mut self, subkey: &str, name: &str) -> anyhow::Result<()> {
        let key = (subkey.to_string(), name.to_string());
        self.strings.remove(&key);
        self.none_values.remove(&key);
        Ok(())
    }

    fn list_value_names(&self, subkey: &str) -> Vec<String> {
        let mut names = BTreeSet::new();
        for (k, name) in self.strings.keys() {
            if k == subkey && !name.is_empty() {
                names.insert(name.clone());
            }
        }
        for (k, name) in &self.none_values {
            if k == subkey && !name.is_empty() {
                names.insert(name.clone());
            }
        }
        names.into_iter().collect()
    }

    fn delete_key_tree(&mut self, subkey: &str) -> anyhow::Result<()> {
        let prefix = format!("{subkey}\\");
        self.defaults
            .retain(|k, _| k != subkey && !k.starts_with(&prefix));
        self.strings
            .retain(|(k, _), _| k != subkey && !k.starts_with(&prefix));
        self.none_values
            .retain(|(k, _)| k != subkey && !k.starts_with(&prefix));
        Ok(())
    }

    fn read_user_choice_prog_id(&self, ext: &str) -> Option<String> {
        self.user_choices.get(ext).cloned()
    }
}
