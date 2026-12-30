use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static SETTINGS_UPDATE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub beta_releases_enabled: bool,
    #[serde(default)]
    pub development_builds_enabled: bool,
    #[serde(default)]
    pub device_name: Option<String>,
}

pub fn effective_device_name() -> Option<String> {
    match load_settings().ok()?.device_name {
        Some(name) => validate_device_name(&name).ok().map(|()| name),
        None => crate::device_name::default_device_name(),
    }
}

pub fn validate_device_name(name: &str) -> Result<()> {
    if name.trim_matches(' ').chars().count() > 100
        || name.chars().any(crate::device_name::is_invalid_character)
    {
        return Err(anyhow!(
            "Device name must be at most 100 characters and contain no control characters."
        ));
    }
    Ok(())
}

pub fn load_settings() -> Result<AppSettings> {
    let path = settings_path()?;
    if !path.exists() {
        return Ok(AppSettings::default());
    }

    let raw =
        fs::read_to_string(&path).with_context(|| format!("Failed to read {}", path.display()))?;
    let settings: AppSettings =
        serde_json::from_str(&raw).context("Failed to parse settings JSON")?;
    Ok(settings)
}

pub fn update_settings(update: impl FnOnce(&mut AppSettings)) -> Result<()> {
    let _guard = SETTINGS_UPDATE
        .lock()
        .map_err(|_| anyhow!("Unable to lock Manager settings"))?;
    let mut settings = load_settings()?;
    update(&mut settings);
    let path = settings_path()?;
    let parent = path
        .parent()
        .context("Manager settings directory is missing")?;
    fs::create_dir_all(parent).with_context(|| format!("Failed to create {}", parent.display()))?;
    let mut temp =
        tempfile::NamedTempFile::new_in(parent).context("Failed to stage Manager settings")?;
    temp.write_all(&serde_json::to_vec_pretty(&settings)?)?;
    temp.as_file().sync_all()?;
    temp.persist(&path)
        .with_context(|| format!("Failed to write {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beta_and_development_preferences_are_independent() {
        let settings = AppSettings {
            beta_releases_enabled: false,
            development_builds_enabled: true,
            device_name: None,
        };
        let serialized = serde_json::to_string(&settings).unwrap();
        let restored: AppSettings = serde_json::from_str(&serialized).unwrap();

        assert!(!restored.beta_releases_enabled);
        assert!(restored.development_builds_enabled);
    }

    #[test]
    fn legacy_settings_migrate_with_development_disabled() {
        let settings: AppSettings =
            serde_json::from_str(r#"{"betaReleasesEnabled":true}"#).unwrap();

        assert!(settings.beta_releases_enabled);
        assert!(!settings.development_builds_enabled);
        assert_eq!(settings.device_name, None);
    }

    #[test]
    fn invitation_tokens_are_not_serialized_in_settings() {
        let raw = serde_json::to_string(&AppSettings {
            beta_releases_enabled: true,
            development_builds_enabled: true,
            device_name: None,
        })
        .unwrap();

        assert!(!raw.contains("mer_"));
        assert!(!raw.contains("invitation"));
    }

    #[test]
    fn device_name_validation_uses_unicode_scalars_and_rejects_controls() {
        assert!(validate_device_name(&"界".repeat(100)).is_ok());
        assert!(validate_device_name(&"界".repeat(101)).is_err());
        assert!(validate_device_name("bad\nname").is_err());
        assert!(validate_device_name("bad\u{2028}name").is_err());
    }
}

fn settings_path() -> Result<PathBuf> {
    let base = dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .ok_or_else(|| anyhow!("Unable to resolve local application data directory"))?;
    let new_path = base.join("Moaz Elgabry Plugins").join("settings.json");
    let legacy_path = base.join("MoazElgabryPluginManager").join("settings.json");

    if !new_path.exists() && legacy_path.exists() {
        if let Some(parent) = new_path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create {}", parent.display()))?;
        }
        fs::copy(&legacy_path, &new_path).with_context(|| {
            format!(
                "Failed to migrate settings from {} to {}",
                legacy_path.display(),
                new_path.display()
            )
        })?;
    }

    Ok(new_path)
}
