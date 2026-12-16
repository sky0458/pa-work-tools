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
pub enum TrayDoubleClick {
    #[default]
    Workbench,
    QuickLauncher,
}
impl TrayDoubleClick {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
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
    #[serde(default, deserialize_with = "TrayDoubleClick::deserialize", skip_serializing_if = "TrayDoubleClick::is_default")]
    pub tray_double_click: TrayDoubleClick,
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
            tray_double_click: TrayDoubleClick::default(),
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
    pub fn load(root: &Path) -> Result<Self> {
        let p = root.join("settings.json");
        if !p.try_exists()? {
            return Ok(Self::default());
        }
        let s: Self = serde_json::from_slice(&read(&p)?)?;
        s.validate()?;
        Ok(s)
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let path = root.join("settings.json");
        if path.try_exists()? {
            let old = read(&path)?;
            // Keep a bounded last-good copy, never silently replace a corrupt backup.
            let prior: Settings = serde_json::from_slice(&old)?;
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
    fn tray_double_click_defaults_without_touching_existing_preferences() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let original = Settings { glass: true, ..Settings::default() };
        let legacy = serde_json::to_value(&original).unwrap();
        assert!(!legacy.as_object().unwrap().contains_key("tray_double_click"));
        let settings = root.join("settings.json");
        let mut cases = vec![legacy.clone()];
        for value in [
            serde_json::json!("obsoleted"),
            serde_json::Value::Null,
            serde_json::json!(3),
            serde_json::json!({"action": "quick_launcher"}),
            serde_json::json!("workbench"),
        ] {
            let mut config = legacy.clone();
            config["tray_double_click"] = value;
            cases.push(config);
        }
        for config in cases {
            let bytes = serde_json::to_vec(&config).unwrap();
            fs::write(&settings, &bytes).unwrap();
            assert_eq!(Settings::load(root).unwrap(), original);
            assert_eq!(fs::read(&settings).unwrap(), bytes, "loading is read-only");
        }
        let changed = Settings { tray_double_click: TrayDoubleClick::QuickLauncher, ..original.clone() };
        changed.save(root).unwrap();
        assert_eq!(Settings::load(root).unwrap(), changed);
        original.save(root).unwrap();
        assert_eq!(Settings::load(root).unwrap(), original);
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
