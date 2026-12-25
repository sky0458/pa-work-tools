//! Application-local settings. Never add a fifth module to the v1 host file.
use anyhow::{ensure, Result};
use rolan_core::model::Hotkey;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::{Path, PathBuf}};
use uuid::Uuid;

pub const ACTION: &str = "notes";
pub const OPACITY_MIN: u8 = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub id: Uuid,
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub monitor: String,
    // DPI-independent coordinates relative to the identified monitor's work area.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Prefs {
    pub version: u8,
    pub enabled: bool,
    pub login: bool,
    pub hotkey: String,
    pub opacity: u8,
    pub auto_collapse_bar: bool,
    pub delete_line_hotkey: bool,
    pub indent_spaces: u8,
    pub indent_tabs: bool,
    pub bar_manually_collapsed: bool,
    pub current: Option<Uuid>,
    pub workspaces: Vec<Location>,
    pub note_frames: BTreeMap<Uuid, BTreeMap<Uuid, Frame>>,
    pub bar_frames: BTreeMap<String, Frame>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            version: 1, enabled: false, login: false, hotkey: "Shift+F1".into(),
            opacity: 90, auto_collapse_bar: true, delete_line_hotkey: true, indent_spaces:2, indent_tabs:false, bar_manually_collapsed: false, current: None, workspaces: vec![],
            note_frames: BTreeMap::new(), bar_frames: BTreeMap::new(),
        }
    }
}

impl Prefs {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("notes-prefs.json");
        if !path.try_exists()? { return Ok(Self::default()); }
        let prefs: Self = serde_json::from_slice(&crate::store::read(&path)?)?;
        prefs.validate()?;
        Ok(prefs)
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        crate::store::atomic(&root.join("notes-prefs.json"), &serde_json::to_vec_pretty(self)?)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.version == 1 && (OPACITY_MIN..=100).contains(&self.opacity),
            "便签配置版本或透明度无效");
        ensure!((1..=8).contains(&self.indent_spaces), "缩进空格数必须为1至8");
        ensure!(!self.login || self.enabled, "先启用便签再开启登录自启");
        ensure!(self.workspaces.len() <= 64 && self.bar_frames.len() <= 32, "便签工作区或屏幕记录过多");
        let mut ids = std::collections::BTreeSet::new();
        for entry in &self.workspaces {
            ensure!(!entry.id.is_nil() && entry.path.is_absolute() && ids.insert(entry.id), "便签工作区记录无效");
        }
        ensure!(self.current.is_none_or(|id| ids.contains(&id)), "当前便签工作区未登记");
        ensure!(self.note_frames.iter().all(|(id, entries)| ids.contains(id) && entries.len() <= 512),
            "无效的便签位置记录");
        let _ = self.chord()?;
        Ok(())
    }
    pub fn chord(&self) -> Result<Option<Hotkey>> {
        if self.hotkey.trim().is_empty() { return Ok(None); }
        Ok(Some(crate::shortcuts::parse_notes(&self.hotkey)?))
    }
    pub fn active(&self, login_only: bool) -> bool {
        self.enabled && (!login_only || self.login)
    }
    pub fn logon(&self) -> bool { self.enabled && self.login }
    pub fn location(&self) -> Option<&Location> {
        let id = self.current?;
        self.workspaces.iter().find(|entry| entry.id == id)
    }

    pub fn add_binding(&self, bindings: &mut crate::shortcuts::Bindings, login_only: bool) -> Result<()> {
        if !self.enabled { return Ok(()); }
        let Some(key) = self.chord()? else { return Ok(()); };
        let id = key.modifiers << 16 | key.vk_code;
        ensure!(!bindings.contains_key(&id), "便签热键与工作台现有快捷键冲突");
        if self.active(login_only) {
            bindings.insert(id, (key, ACTION.into()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_preferences_keep_legacy_configuration_byte_identical() {
        let temp = tempfile::tempdir().unwrap();
        let old = crate::store::Settings::default();
        old.save(temp.path()).unwrap();
        let legacy = std::fs::read(temp.path().join("settings.json")).unwrap();
        let prefs = Prefs { enabled: true, ..Prefs::default() };
        prefs.save(temp.path()).unwrap();
        assert_eq!(Prefs::load(temp.path()).unwrap(), prefs);
        assert_eq!(crate::store::Settings::load(temp.path()).unwrap(), old);
        assert_eq!(std::fs::read(temp.path().join("settings.json")).unwrap(), legacy);
    }

    #[test]
    fn logical_line_delete_defaults_on_and_opt_out_survives_save() {
        let temp=tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("notes-prefs.json"),br#"{"version":1}"#).unwrap();
        let mut prefs=Prefs::load(temp.path()).unwrap();
        assert!(prefs.delete_line_hotkey);
        prefs.delete_line_hotkey=false;
        prefs.save(temp.path()).unwrap();
        assert!(!Prefs::load(temp.path()).unwrap().delete_line_hotkey);
    }

    #[test]
    fn indentation_migrates_to_two_spaces_and_persists_literal_tab(){
        let temp=tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("notes-prefs.json"),br#"{"version":1}"#).unwrap();
        let mut prefs=Prefs::load(temp.path()).unwrap();
        assert_eq!((prefs.indent_spaces,prefs.indent_tabs),(2,false));
        prefs.indent_spaces=4;prefs.indent_tabs=true;
        prefs.save(temp.path()).unwrap();
        let reloaded=Prefs::load(temp.path()).unwrap();
        assert_eq!((reloaded.indent_spaces,reloaded.indent_tabs),(4,true));
        prefs.indent_spaces=0;assert!(prefs.validate().is_err());
    }

    #[test]
    fn shift_function_keys_are_notes_only_without_reserving_typing() {
        let notes=crate::shortcuts::parse_notes(" shift + f1 ").unwrap();
        assert_eq!(notes.display(),"Shift+F1");
        assert!(crate::shortcuts::parse("Shift+F1").is_err());
        assert!(crate::shortcuts::parse_notes("Shift+A").is_err());
        assert!(crate::shortcuts::parse_notes("Shift+F12").is_err());
        assert!(crate::shortcuts::parse_notes("Win+F1").is_err());
    }

    #[test]
    fn disabled_and_login_excluded_bind_nothing_and_conflict_does_not_replace() {
        let mut base = crate::shortcuts::bindings(&crate::store::Settings::default(), false).unwrap();
        let saved = base.clone();
        Prefs::default().add_binding(&mut base, false).unwrap();
        assert_eq!(base, saved);
        let mut prefs = Prefs { enabled: true, ..Prefs::default() };
        prefs.add_binding(&mut base, true).unwrap();
        assert_eq!(base, saved);
        prefs.add_binding(&mut base, false).unwrap();
        assert!(base.values().any(|(_, action)| action == ACTION));
        prefs.hotkey = "Alt+Space".into();
        let saved = base.clone();
        assert!(prefs.add_binding(&mut base, false).is_err());
        assert_eq!(base, saved);
    }
}
