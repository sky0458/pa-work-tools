use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

use crate::{launcher::Library, power::Plan, shortcuts};

pub const MODULES: [&str; 4] = ["launcher", "power", "remote", "wheel"];

pub fn supported(key: &str) -> bool {
    matches!(key, "launcher" | "power") || (cfg!(windows) && matches!(key, "remote" | "wheel"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub enabled: bool,
    pub login: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayLeftClick {
    #[default]
    Workbench,
    QuickLauncher,
}
impl TrayLeftClick {
    // A stale or malformed value is local to this preference: never block
    // startup or discard the rest of an otherwise valid settings file.
    fn deserialize<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(input)?.as_str() {
            Some("quick_launcher") => Self::QuickLauncher,
            _ => Self::Workbench,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub version: u8,
    pub modules: BTreeMap<String, Module>,
    pub keys: BTreeMap<String, String>,
    pub glass: bool,
    pub plan: Plan,
    pub library: Library,
    pub floating: bool,
    #[serde(default)]
    pub controller: crate::floating::Options,
    #[serde(default, deserialize_with = "TrayLeftClick::deserialize")]
    pub tray_left_click: TrayLeftClick,
    #[serde(default)]
    pub login_visible: bool,
    #[serde(default)]
    pub remember_page: bool,
    #[serde(default)]
    pub last_page: String,
}

fn default_keys() -> BTreeMap<String,String> {
    let mut keys = BTreeMap::from([
        ("launcher".into(),"Alt+Space".into()),
        ("previous".into(), "Ctrl+Alt+Shift+ArrowLeft".into()),
        ("next".into(), "Ctrl+Alt+Shift+ArrowRight".into()),
    ]);
    for n in 1..=9 { keys.insert(format!("slot:{n}"), format!("Alt+Shift+{n}")); }
    keys
}

impl Default for Settings {
    fn default() -> Self {
        let modules = MODULES
            .into_iter()
            .map(|key| {
                (
                    key.to_owned(),
                    Module {
                        enabled: key == "launcher",
                        login: false,
                    },
                )
            })
            .collect();
        Self {
            version: 1,
            modules,
            keys: default_keys(),
            glass: false,
            plan: Plan::default(),
            library: Library::default(),
            floating: true,
            controller: Default::default(),
            tray_left_click: TrayLeftClick::default(),
            login_visible: false,
            remember_page: false,
            last_page: String::new(),
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 || self.modules.len() != MODULES.len() {
            bail!("不支持此配置版本或模块数量")
        }
        for k in MODULES {
            let m = self.modules.get(k).context("配置缺少模块")?;
            if (m.login && !m.enabled) || (!supported(k) && m.enabled) {
                bail!("该模块未开启或当前平台不支持：{k}")
            }
        }
        self.plan.validate()?;
        self.controller.validate()?;
        self.library.validate()?;
        shortcuts::bindings(self, false)?;
        Ok(())
    }
    pub fn active(&self, key: &str, login_only: bool) -> bool {
        supported(key)
            && self
                .modules
                .get(key)
                .is_some_and(|m| m.enabled && (!login_only || m.login))
    }
    pub fn login(&self) -> bool {
        MODULES.iter().any(|key| self.active(key, true))
    }
    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        let current_error = match serde_json::from_slice(bytes) {
            Ok(settings) => return Ok(settings),
            Err(e) => e,
        };
        // #40 used a different gesture. Only the old preference is migrated
        // here, only if the new key is absent, and never by writing on load.
        let mut json: serde_json::Value = serde_json::from_slice(bytes)?;
        if let Some(object) = json.as_object_mut() {
            if let Some(legacy) = object.remove("tray_double_click") {
                object.entry("tray_left_click").or_insert(legacy);
                return Ok(serde_json::from_value(json)?);
            }
        }
        Err(current_error.into())
    }
    pub fn load(root: &Path) -> Result<Self> {
        let p = root.join("settings.json");
        if !p.try_exists()? {
            return Ok(Self::default());
        }
        let s = Self::decode(&read(&p)?)?;
        s.validate()?;
        Ok(s)
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let path = root.join("settings.json");
        if path.try_exists()? {
            let old = read(&path)?;
            // Keep a bounded last-good copy, never silently replace a corrupt backup.
            let prior = Self::decode(&old)?;
            prior.validate()?;
            atomic(&root.join("previous.json"), &old)?;
        }
        atomic(&path, &serde_json::to_vec_pretty(self)?)
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    let f = fs::File::open(path)?;
    if !f.metadata()?.is_file() {
        bail!("需要普通文件")
    }
    let mut bytes = Vec::new();
    f.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 4 * 1024 * 1024 {
        bail!("文件不能超过 4 MB")
    }
    Ok(bytes)
}

pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write(path, bytes, true)
}
pub fn atomic_new(path: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write(path, bytes, false)
}
fn atomic_write(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    if bytes.len() > 4 * 1024 * 1024 {
        bail!("配置过大")
    }
    let dir = path.parent().context("没有父目录")?;
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    if replace { file.persist(path)?; }
    else { file.persist_noclobber(path).context("导出目标已存在或不可写，请选择新文件")?; }
    #[cfg(unix)]
    // Once persist succeeded the new state is authoritative. A filesystem that
    // does not support directory fsync must not trigger an inconsistent OS rollback.
    let _ = fs::File::open(dir).and_then(|directory| directory.sync_all());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_login_never_activates_other_modules() {
        let mut s = Settings::default();
        assert!(!s.login());
        for k in MODULES {
            s.modules.insert(
                k.into(),
                Module {
                    enabled: true,
                    login: true,
                },
            );
            assert_eq!(s.validate().is_ok(), supported(k));
            for other in MODULES {
                assert_eq!(s.active(other, true), supported(k) && other == k);
            }
            s = Settings::default();
        }
        s.modules.get_mut("power").unwrap().login = true;
        assert!(s.validate().is_err());
    }

    #[test]
    fn tray_left_click_migrates_only_the_preference_and_only_on_save() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let default = Settings { glass: true, ..Settings::default() };
        let launcher = Settings { tray_left_click: TrayLeftClick::QuickLauncher, ..default.clone() };
        let mut pre_40 = serde_json::to_value(&default).unwrap();
        pre_40.as_object_mut().unwrap().remove("tray_left_click");
        let path = root.join("settings.json");
        let cases = [
            (None, None, &default),
            (Some(serde_json::json!("quick_launcher")), None, &launcher),
            (Some(serde_json::json!("workbench")), None, &default),
            (Some(serde_json::json!("obsolete")), None, &default),
            (Some(serde_json::json!({"invalid": 1})), None, &default),
            (Some(serde_json::json!("quick_launcher")), Some(serde_json::json!("workbench")), &default),
            (Some(serde_json::json!("workbench")), Some(serde_json::json!("quick_launcher")), &launcher),
            (Some(serde_json::json!("quick_launcher")), Some(serde_json::Value::Null), &default),
            (None, Some(serde_json::json!(3)), &default),
        ];
        for (legacy, current, expected) in cases {
            let mut config = pre_40.clone();
            if let Some(value) = legacy { config["tray_double_click"] = value; }
            if let Some(value) = current { config["tray_left_click"] = value; }
            let bytes = serde_json::to_vec(&config).unwrap();
            fs::write(&path, &bytes).unwrap();
            let loaded = Settings::load(root).unwrap();
            assert_eq!(&loaded, expected);
            assert_eq!(fs::read(&path).unwrap(), bytes, "loading is read-only");
            loaded.save(root).unwrap();
            assert_eq!(Settings::load(root).unwrap(), loaded);
            let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved, serde_json::to_value(expected).unwrap());
            assert!(!saved.as_object().unwrap().contains_key("tray_double_click"));
            assert!(saved.as_object().unwrap().contains_key("tray_left_click"));
        }
        // Compatibility with the one old tray key is not blanket tolerance
        // for all unknown fields in a settings file.
        pre_40["tray_double_click"] = serde_json::json!("quick_launcher");
        pre_40["unrelated_unknown_key"] = serde_json::json!(true);
        assert!(Settings::decode(&serde_json::to_vec(&pre_40).unwrap()).is_err());
    }

    #[test]
    fn atomic_store_keeps_prior_and_rejects_corrupt_input() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let mut s = Settings::default();
        s.save(root).unwrap();
        s.glass = true;
        s.save(root).unwrap();
        assert_eq!(s, Settings::load(root).unwrap());
        let before: Settings =
            serde_json::from_slice(&read(&root.join("previous.json")).unwrap()).unwrap();
        assert!(!before.glass);
        fs::write(root.join("settings.json"), b"not json").unwrap();
        assert!(s.save(root).is_err());
        assert!(Settings::load(root).is_err());
        assert_eq!(read(&root.join("settings.json")).unwrap(), b"not json");
    }
}
