use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_F1, VK_F12, VK_SPACE,
};

pub const HOTKEY_LOOKUP_ID: i32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    pub modifiers: u32,
    pub vk: u32,
}

pub fn parse_hotkey(spec: &str) -> Result<HotkeySpec, String> {
    let mut mods: u32 = MOD_NOREPEAT.0;
    let mut key_part: Option<&str> = None;

    for raw in spec.split(['+', '-']) {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "alt" => mods |= MOD_ALT.0,
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "shift" => mods |= MOD_SHIFT.0,
            "win" | "super" => mods |= MOD_WIN.0,
            _ => {
                if key_part.is_some() {
                    return Err(format!("multiple keys in hotkey: {spec}"));
                }
                key_part = Some(part);
            }
        }
    }

    let key = key_part.ok_or_else(|| format!("missing key in hotkey: {spec}"))?;
    let vk = parse_vk(key).ok_or_else(|| format!("unsupported key '{key}' in hotkey '{spec}'"))?;
    Ok(HotkeySpec {
        modifiers: mods,
        vk,
    })
}

fn parse_vk(key: &str) -> Option<u32> {
    let upper = key.to_ascii_uppercase();
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Some(b as u32);
        }
    }
    if upper == "SPACE" {
        return Some(VK_SPACE.0 as u32);
    }
    if let Some(num_str) = upper.strip_prefix('F') {
        if let Ok(n) = num_str.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some(VK_F1.0 as u32 + (n - 1));
            }
        }
    }
    let f12 = VK_F12.0 as u32;
    let _ = f12;
    None
}

pub fn register_lookup_hotkey(hwnd: HWND, spec: HotkeySpec) -> Result<(), String> {
    unsafe {
        RegisterHotKey(
            hwnd,
            HOTKEY_LOOKUP_ID,
            HOT_KEY_MODIFIERS(spec.modifiers),
            spec.vk,
        )
        .map_err(|e| format!("RegisterHotKey failed: {e}"))
    }
}

pub fn unregister_lookup_hotkey(hwnd: HWND) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HOTKEY_LOOKUP_ID);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hotkey() {
        let spec = parse_hotkey("Alt+Q").unwrap();
        assert_eq!(spec.vk, b'Q' as u32);
        assert_ne!(spec.modifiers & MOD_ALT.0, 0);
        assert_ne!(spec.modifiers & MOD_NOREPEAT.0, 0);

        let spec2 = parse_hotkey("Ctrl-Shift-F9").unwrap();
        assert_eq!(spec2.vk, VK_F1.0 as u32 + 8);
        assert_ne!(spec2.modifiers & MOD_CONTROL.0, 0);
        assert_ne!(spec2.modifiers & MOD_SHIFT.0, 0);
    }
}
