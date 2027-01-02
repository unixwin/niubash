use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;

use super::{NIU_PROFILE_GUID, PROFILE_NAME};

pub(super) fn read_settings_or_default(settings_path: &Path) -> Result<Value> {
    if !settings_path.is_file() {
        return Ok(default_settings());
    }

    let raw = fs::read_to_string(settings_path)
        .with_context(|| format!("read {}", settings_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(default_settings());
    }

    let parsed: Value =
        serde_json::from_str(&raw).with_context(|| format!("parse {}", settings_path.display()))?;
    if parsed.is_object() {
        Ok(parsed)
    } else {
        Ok(default_settings())
    }
}

pub(super) fn default_settings() -> Value {
    json!({
        "$schema": "https://aka.ms/terminal-profiles-schema",
        "profiles": {
            "list": []
        }
    })
}

pub(super) fn upsert_profile(
    root: &mut Value,
    commandline: &Path,
    icon: Option<&Path>,
    set_default: bool,
    font_face: Option<&str>,
) {
    let profile = niubash_profile(commandline, icon, font_face);

    {
        let list = profiles_list_mut(root);
        if let Some(existing) = list.iter_mut().find(|candidate| {
            candidate
                .get("guid")
                .and_then(Value::as_str)
                .is_some_and(|guid| guid.eq_ignore_ascii_case(NIU_PROFILE_GUID))
                || candidate
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.eq_ignore_ascii_case(PROFILE_NAME))
        }) {
            merge_profile(existing, profile);
        } else {
            list.push(profile);
        }
    }

    if set_default || has_invalid_default_profile(root) {
        root.as_object_mut()
            .expect("settings root is an object")
            .insert("defaultProfile".to_string(), json!(NIU_PROFILE_GUID));
    }
}

pub(super) fn niubash_profile(
    commandline: &Path,
    icon: Option<&Path>,
    font_face: Option<&str>,
) -> Value {
    let mut profile = json!({
        "guid": NIU_PROFILE_GUID,
        "name": PROFILE_NAME,
        "commandline": commandline.to_string_lossy(),
        "startingDirectory": "%USERPROFILE%",
        "hidden": false
    });

    if let Some(icon) = icon {
        profile
            .as_object_mut()
            .expect("profile is an object")
            .insert("icon".to_string(), json!(icon.to_string_lossy()));
    }
    if let Some(face) = font_face {
        profile
            .as_object_mut()
            .expect("profile is an object")
            .insert("font".to_string(), json!({ "face": face }));
    }

    profile
}

pub(super) fn niubash_profile_exists(root: &Value) -> bool {
    profiles_list(root).into_iter().flatten().any(|profile| {
        profile
            .get("guid")
            .and_then(Value::as_str)
            .is_some_and(|guid| guid.eq_ignore_ascii_case(NIU_PROFILE_GUID))
            || profile
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(PROFILE_NAME))
    })
}

pub(super) fn set_profile_font(root: &mut Value, face: &str) {
    let list = profiles_list_mut(root);
    if let Some(existing) = list.iter_mut().find(|candidate| {
        candidate
            .get("guid")
            .and_then(Value::as_str)
            .is_some_and(|guid| guid.eq_ignore_ascii_case(NIU_PROFILE_GUID))
            || candidate
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(PROFILE_NAME))
    }) {
        let profile = ensure_object(existing);
        profile.insert("font".to_string(), json!({ "face": face }));
    }
}

pub(super) fn merge_profile(existing: &mut Value, updates: Value) {
    let existing = ensure_object(existing);
    let updates = updates
        .as_object()
        .expect("profile updates should be an object");
    for (key, value) in updates {
        existing.insert(key.clone(), value.clone());
    }
}

pub(super) fn profiles_list_mut(root: &mut Value) -> &mut Vec<Value> {
    let root_object = ensure_object(root);
    let profiles = root_object
        .entry("profiles".to_string())
        .or_insert_with(|| json!({ "list": [] }));

    if profiles.is_array() {
        return profiles.as_array_mut().expect("profiles is array");
    }

    let profiles_object = ensure_object(profiles);
    profiles_object
        .entry("list".to_string())
        .or_insert_with(|| json!([]));
    profiles_object
        .get_mut("list")
        .expect("profiles list exists")
        .as_array_mut()
        .expect("profiles list is array")
}

pub(super) fn has_invalid_default_profile(root: &Value) -> bool {
    let Some(default_profile) = root.get("defaultProfile").and_then(Value::as_str) else {
        return false;
    };
    let default_profile = default_profile.trim();
    !default_profile.is_empty() && !profile_guid_exists(root, default_profile)
}

pub(super) fn profile_guid_exists(root: &Value, guid: &str) -> bool {
    profiles_list(root).into_iter().flatten().any(|profile| {
        profile
            .get("guid")
            .and_then(Value::as_str)
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(guid))
    })
}

pub(super) fn profiles_list(root: &Value) -> Option<&Vec<Value>> {
    let profiles = root.get("profiles")?;
    if let Some(list) = profiles.as_array() {
        return Some(list);
    }
    profiles.get("list")?.as_array()
}

pub(super) fn ensure_object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut().expect("value is object")
}
