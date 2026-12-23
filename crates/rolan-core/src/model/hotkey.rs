// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 热键模型。存储 Windows `vkCode` + `MOD_*` 修饰位（附录 B：Carbon 虚拟键码不可迁移）。

use std::fmt;

use serde::{Deserialize, Serialize};

/// `MOD_ALT`
pub const MOD_ALT: u32 = 0x0001;
/// `MOD_CONTROL`
pub const MOD_CONTROL: u32 = 0x0002;
/// `MOD_SHIFT`
pub const MOD_SHIFT: u32 = 0x0004;
/// `MOD_WIN`
pub const MOD_WIN: u32 = 0x0008;
/// `MOD_NOREPEAT`：避免按住时重复触发，注册时统一附加
pub const MOD_NOREPEAT: u32 = 0x4000;

/// 常用虚拟键码。
pub mod vk {
    pub const BACK: u32 = 0x08;
    pub const TAB: u32 = 0x09;
    pub const RETURN: u32 = 0x0D;
    pub const ESCAPE: u32 = 0x1B;
    pub const SPACE: u32 = 0x20;
    pub const PRIOR: u32 = 0x21;
    pub const NEXT: u32 = 0x22;
    pub const END: u32 = 0x23;
    pub const HOME: u32 = 0x24;
    pub const LEFT: u32 = 0x25;
    pub const UP: u32 = 0x26;
    pub const RIGHT: u32 = 0x27;
    pub const DOWN: u32 = 0x28;
    pub const INSERT: u32 = 0x2D;
    pub const DELETE: u32 = 0x2E;
    pub const KEY_0: u32 = 0x30;
    pub const KEY_1: u32 = 0x31;
    pub const KEY_9: u32 = 0x39;
    pub const KEY_A: u32 = 0x41;
    pub const KEY_Z: u32 = 0x5A;
    pub const F1: u32 = 0x70;
    pub const F4: u32 = 0x73;
    pub const F12: u32 = 0x7B;
    pub const F24: u32 = 0x87;
    /// `` ` `` / `~`
    pub const OEM_3: u32 = 0xC0;
    pub const OEM_MINUS: u32 = 0xBD;
    pub const OEM_PLUS: u32 = 0xBB;
    pub const OEM_COMMA: u32 = 0xBC;
    pub const OEM_PERIOD: u32 = 0xBE;
    pub const OEM_2: u32 = 0xBF;
}

/// 一个全局热键组合。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hotkey {
    /// Windows 虚拟键码
    pub vk_code: u32,
    /// `MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN` 组合（不含 `MOD_NOREPEAT`）
    pub modifiers: u32,
}

impl Hotkey {
    pub const fn new(modifiers: u32, vk_code: u32) -> Self {
        Hotkey { vk_code, modifiers }
    }

    /// PRD §5.3.1：默认呼出键 Alt+Space。
    pub const fn default_summon() -> Self {
        Hotkey::new(MOD_ALT, vk::SPACE)
    }

    /// PRD §7.4-5：Alt+Space 注册失败时的备选默认键 Ctrl+Alt+Space。
    pub const fn fallback_summon() -> Self {
        Hotkey::new(MOD_CONTROL | MOD_ALT, vk::SPACE)
    }

    /// 注册到 `RegisterHotKey` 时使用的修饰位（附加 `MOD_NOREPEAT`）。
    pub const fn register_modifiers(self) -> u32 {
        self.modifiers | MOD_NOREPEAT
    }

    /// PRD §5.3.1：禁止把 Ctrl+Space 作为默认值（中文输入法切换冲突）。
    pub fn conflicts_with_ime(self) -> bool {
        self.vk_code == vk::SPACE && self.modifiers == MOD_CONTROL
    }

    /// 基本语法检查；旧配置仍可读取和显示，不能据此注册全局键。
    pub fn is_valid(self) -> bool {
        if self.modifiers & (MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN) == 0 {
            return false;
        }
        // 0x10..=0x12 = SHIFT/CONTROL/MENU，0x5B..=0x5C = LWIN/RWIN
        !matches!(self.vk_code, 0x10..=0x12 | 0x5B..=0x5C | 0x00)
    }

    /// Shared by the workbench, Rolan editor and the final OS registration boundary.
    /// Keep decoding separate so an invalid legacy entry can be inspected and corrected.
    pub fn registration_error(self) -> Option<&'static str> {
        // https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-registerhotkey
        if self.vk_code == vk::F12 {
            return Some("F12 由系统调试器保留，即使加修饰键也不可用");
        }
        if self.modifiers & MOD_WIN != 0 {
            return Some("含 Win 的组合由 Windows 保留，请改用 Ctrl 或 Alt");
        }
        if self.modifiers & (MOD_CONTROL | MOD_ALT) == 0 {
            return Some("全局快捷键必须包含 Ctrl 或 Alt，不能只用 Shift");
        }
        if !self.is_valid()
            || self.modifiers & !(MOD_CONTROL | MOD_ALT | MOD_SHIFT) != 0
            || matches!(self.vk_code, 0xA0..=0xA5 | 0xFF..)
        {
            return Some("请使用有效的主键和修饰键");
        }
        if self.conflicts_with_ime() {
            return Some("Ctrl+Space 由中文输入法保留");
        }
        if self.modifiers == MOD_ALT && self.vk_code == vk::F4 {
            return Some("Alt+F4 用于关闭窗口，请换一组");
        }
        None
    }

    /// Explicit Notes entry policy. Never grab Shift+letters, navigation or a
    /// debugger-reserved key merely to support the Sticky Notes default.
    pub fn notes_registration_error(self) -> Option<&'static str> {
        if self.modifiers == MOD_SHIFT && (vk::F1..vk::F12).contains(&self.vk_code) { None }
        else { self.registration_error() }
    }

    /// 人类可读表示，如 `Alt+Space`、`Ctrl+Shift+F1`。
    pub fn display(self) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(5);
        if self.modifiers & MOD_CONTROL != 0 {
            parts.push("Ctrl");
        }
        if self.modifiers & MOD_ALT != 0 {
            parts.push("Alt");
        }
        if self.modifiers & MOD_SHIFT != 0 {
            parts.push("Shift");
        }
        if self.modifiers & MOD_WIN != 0 {
            parts.push("Win");
        }
        let key = key_name(self.vk_code);
        let mut out = String::with_capacity(24);
        for part in parts {
            out.push_str(part);
            out.push('+');
        }
        out.push_str(&key);
        out
    }

    /// 解析 `Alt+Space` 形式的字符串。用于设置文件的人读回退与测试。
    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut modifiers = 0u32;
        let mut key: Option<u32> = None;
        for raw in text.split('+') {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => modifiers |= MOD_CONTROL,
                "alt" | "option" => modifiers |= MOD_ALT,
                "shift" => modifiers |= MOD_SHIFT,
                "win" | "super" | "cmd" | "meta" => modifiers |= MOD_WIN,
                _ => key = Some(parse_key_name(token)?),
            }
        }
        Some(Hotkey::new(modifiers, key?))
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

/// 虚拟键码 → 显示名。
pub fn key_name(vk_code: u32) -> String {
    match vk_code {
        vk::BACK => "Backspace".into(),
        vk::TAB => "Tab".into(),
        vk::RETURN => "Enter".into(),
        vk::ESCAPE => "Esc".into(),
        vk::SPACE => "Space".into(),
        vk::PRIOR => "PageUp".into(),
        vk::NEXT => "PageDown".into(),
        vk::END => "End".into(),
        vk::HOME => "Home".into(),
        vk::LEFT => "Left".into(),
        vk::UP => "Up".into(),
        vk::RIGHT => "Right".into(),
        vk::DOWN => "Down".into(),
        vk::INSERT => "Insert".into(),
        vk::DELETE => "Delete".into(),
        vk::OEM_3 => "`".into(),
        vk::OEM_MINUS => "-".into(),
        vk::OEM_PLUS => "=".into(),
        vk::OEM_COMMA => ",".into(),
        vk::OEM_PERIOD => ".".into(),
        vk::OEM_2 => "/".into(),
        c @ vk::KEY_0..=vk::KEY_9 => ((b'0' + (c - vk::KEY_0) as u8) as char).to_string(),
        c @ vk::KEY_A..=vk::KEY_Z => ((b'A' + (c - vk::KEY_A) as u8) as char).to_string(),
        c @ vk::F1..=vk::F24 => format!("F{}", c - vk::F1 + 1),
        other => format!("VK_{other:#04X}"),
    }
}

fn parse_key_name(token: &str) -> Option<u32> {
    let upper = token.to_ascii_uppercase();
    match upper.as_str() {
        "BACKSPACE" => return Some(vk::BACK),
        "TAB" => return Some(vk::TAB),
        "ENTER" | "RETURN" => return Some(vk::RETURN),
        "ESC" | "ESCAPE" => return Some(vk::ESCAPE),
        "SPACE" => return Some(vk::SPACE),
        "PAGEUP" => return Some(vk::PRIOR),
        "PAGEDOWN" => return Some(vk::NEXT),
        "END" => return Some(vk::END),
        "HOME" => return Some(vk::HOME),
        "LEFT" => return Some(vk::LEFT),
        "UP" => return Some(vk::UP),
        "RIGHT" => return Some(vk::RIGHT),
        "DOWN" => return Some(vk::DOWN),
        "INSERT" => return Some(vk::INSERT),
        "DELETE" | "DEL" => return Some(vk::DELETE),
        "`" => return Some(vk::OEM_3),
        "-" => return Some(vk::OEM_MINUS),
        "=" => return Some(vk::OEM_PLUS),
        "," => return Some(vk::OEM_COMMA),
        "." => return Some(vk::OEM_PERIOD),
        "/" => return Some(vk::OEM_2),
        _ => {}
    }
    let bytes = upper.as_bytes();
    if bytes.len() == 1 {
        let b = bytes[0];
        if b.is_ascii_digit() {
            return Some(vk::KEY_0 + u32::from(b - b'0'));
        }
        if b.is_ascii_uppercase() {
            return Some(vk::KEY_A + u32::from(b - b'A'));
        }
    }
    if let Some(rest) = upper.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(vk::F1 + n - 1);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_policy_applies_to_legacy_values_not_just_typed_text() {
        let legacy: Hotkey = serde_json::from_str(r#"{"vkCode":65,"modifiers":4}"#).unwrap();
        assert_eq!(legacy.display(), "Shift+A");
        assert!(legacy.registration_error().is_some());
        for mods in 0..=15 {
            let hk = Hotkey::new(mods, vk::F12);
            assert!(hk.registration_error().unwrap().contains("F12"), "{hk}");
        }
        for raw in ["Win+E", "Win+Shift+S", "Ctrl+Win+Z", "Ctrl+Space", "Alt+F4"] {
            assert!(Hotkey::parse(raw).unwrap().registration_error().is_some(), "{raw}");
        }
        for hk in [
            Hotkey::new(MOD_CONTROL | MOD_NOREPEAT, vk::SPACE),
            Hotkey::new(MOD_ALT, 0xA0),
            Hotkey::new(MOD_CONTROL, 0x100),
        ] {
            assert!(hk.registration_error().is_some(), "{hk}");
        }
        for raw in ["Ctrl+A", "Alt+1", "Ctrl+Alt+Shift+F19", "Alt+Space", "Ctrl+Alt+Space"] {
            assert_eq!(Hotkey::parse(raw).unwrap().registration_error(), None, "{raw}");
        }
    }

    #[test]
    fn default_summon_is_alt_space() {
        let hk = Hotkey::default_summon();
        assert_eq!(hk.display(), "Alt+Space");
        assert!(hk.is_valid());
        assert!(!hk.conflicts_with_ime());
    }

    #[test]
    fn ctrl_space_is_flagged_as_ime_conflict() {
        // PRD §5.3.1：中文输入法切换占用，是致命冲突
        assert!(Hotkey::new(MOD_CONTROL, vk::SPACE).conflicts_with_ime());
        assert!(!Hotkey::new(MOD_CONTROL | MOD_SHIFT, vk::SPACE).conflicts_with_ime());
    }

    #[test]
    fn register_modifiers_add_norepeat() {
        assert_eq!(
            Hotkey::default_summon().register_modifiers(),
            MOD_ALT | MOD_NOREPEAT
        );
    }

    #[test]
    fn round_trip_display_parse() {
        let cases = [
            Hotkey::new(MOD_ALT, vk::SPACE),
            Hotkey::new(MOD_CONTROL | MOD_SHIFT, vk::F1),
            Hotkey::new(MOD_WIN, vk::KEY_A),
            Hotkey::new(MOD_ALT, vk::KEY_1),
            Hotkey::new(MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN, vk::OEM_3),
            Hotkey::new(MOD_CONTROL, vk::OEM_COMMA),
        ];
        for hk in cases {
            let text = hk.display();
            assert_eq!(Hotkey::parse(&text), Some(hk), "round-trip failed: {text}");
        }
    }

    #[test]
    fn display_order_is_ctrl_alt_shift_win() {
        let hk = Hotkey::new(
            MOD_WIN | MOD_SHIFT | MOD_ALT | MOD_CONTROL,
            vk::KEY_A + 10, // K
        );
        assert_eq!(hk.display(), "Ctrl+Alt+Shift+Win+K");
    }

    #[test]
    fn modifier_only_combo_is_invalid() {
        assert!(!Hotkey::new(0, vk::SPACE).is_valid());
        assert!(!Hotkey::new(MOD_ALT, 0x12).is_valid()); // Alt+Alt
        assert!(!Hotkey::new(MOD_CONTROL, 0x5B).is_valid()); // Ctrl+LWin
    }

    #[test]
    fn per_item_hotkey_alt_1_matches_prd_example() {
        // PRD S5：Alt+1 直接起微信
        let hk = Hotkey::parse("Alt+1").unwrap();
        assert_eq!(hk.modifiers, MOD_ALT);
        assert_eq!(hk.vk_code, vk::KEY_1);
    }
}
