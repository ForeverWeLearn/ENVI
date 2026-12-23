use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegSetValueExW,
};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Spacing {
    Compact,
    #[default]
    Comfortable,
    Spacious,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub hotkey: String,
    pub font_size: f32,
    pub start_with_windows: bool,
    pub pronunciation: bool,
    pub examples: bool,
    pub spacing: Spacing,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Q".to_string(),
            font_size: 16.0,
            start_with_windows: true,
            pronunciation: false,
            examples: false,
            spacing: Spacing::Comfortable,
        }
    }
}

impl AppConfig {
    pub fn clamped_font_size(&self) -> f32 {
        self.font_size.clamp(10.0, 24.0)
    }
}

pub fn appdata_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("APPDATA") {
        PathBuf::from(dir).join("ENVI")
    } else {
        exe_dir()
    }
}

pub fn localappdata_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        PathBuf::from(dir).join("ENVI")
    } else {
        exe_dir()
    }
}

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn config_path() -> PathBuf {
    appdata_dir().join("config.toml")
}

pub fn log_path() -> PathBuf {
    localappdata_dir().join("envi.log")
}

pub fn load_or_create_config(path: &Path) -> AppConfig {
    if let Ok(content) = fs::read_to_string(path)
        && let Ok(cfg) = toml::from_str::<AppConfig>(&content)
    {
        return cfg;
    }
    let default_cfg = AppConfig::default();
    let _ = save_config(path, &default_cfg);
    default_cfg
}

pub fn save_config(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
    }
    let text = toml::to_string_pretty(cfg).map_err(|e| format!("serialize config: {e}"))?;
    fs::write(path, text).map_err(|e| format!("write config: {e}"))
}

pub fn append_log(msg: &str) {
    let path = log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "{msg}");
    }
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Sync the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` entry for Start with Windows.
pub fn set_start_with_windows(enabled: bool) -> Result<(), String> {
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = to_wide_null("ENVI");
    let mut hkey = HKEY::default();

    unsafe {
        let status = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if status.is_err() {
            return Err(format!("RegOpenKeyExW failed: {:?}", status));
        }

        let res = if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
            let quoted = format!("\"{}\"", exe.display());
            let wide = to_wide_null(&quoted);
            let byte_len = wide.len() * 2;
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, byte_len);
            RegSetValueExW(hkey, PCWSTR(value_name.as_ptr()), 0, REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()))
        };
        let _ = RegCloseKey(hkey);

        if enabled && res.is_err() {
            return Err(format!("RegSetValueExW failed: {:?}", res));
        }
    }
    Ok(())
}

/// Read Windows system light/dark app theme preference.
pub fn system_uses_dark_theme() -> bool {
    use windows::Win32::System::Registry::{KEY_READ, REG_VALUE_TYPE, RegQueryValueExW};
    let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let val_name = to_wide_null("AppsUseLightTheme");
    let mut hkey = HKEY::default();
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut data: u32 = 1;
        let mut size: u32 = 4;
        let mut ty = REG_VALUE_TYPE::default();
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut ty),
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && data == 0
    }
}

/// Find a resource file relative to the executable directory first, then current working directory.
pub fn resolve_asset_path(relative: &str) -> PathBuf {
    let near_exe = exe_dir().join(relative);
    if near_exe.exists() {
        return near_exe;
    }
    PathBuf::from(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_defaults_and_options() {
        let cfg: AppConfig = toml::from_str("").unwrap();
        assert_eq!(cfg.hotkey, "Alt+Q");
        assert!(cfg.pronunciation);
        assert!(cfg.examples);
        assert_eq!(cfg.spacing, Spacing::Comfortable);

        let custom: AppConfig = toml::from_str(
            r#"
backend = "opencl"
pronunciation = false
examples = false
spacing = "compact"
"#,
        )
        .unwrap();
        assert!(!custom.pronunciation);
        assert!(!custom.examples);
        assert_eq!(custom.spacing, Spacing::Compact);

        let spacious: AppConfig = toml::from_str(r#"spacing = "spacious""#).unwrap();
        assert_eq!(spacious.spacing, Spacing::Spacious);
    }
}
