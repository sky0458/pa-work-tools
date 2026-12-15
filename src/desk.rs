use crate::{
    power::Power,
    shortcuts::{self, Bindings},
    store::{self, Settings},
};
#[cfg(windows)]
use anyhow::Context;
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Mutex};
use rolan_platform::{AutoStartMode, AutoStartService, HotkeyBinding, HotkeyManager};
use rolan_platform_windows::{startup::WindowsAutoStart,hotkey::WindowsHotkeyManager};

pub struct Desk {
    pub hotkeys: Mutex<WindowsHotkeyManager>,
    pub root: PathBuf,
    pub state: Mutex<Runtime>,
}

#[derive(Default)]
pub struct Runtime {
    pub prefs: Settings,
    pub login_only: bool,
    pub revision: u64,
    pub bound: Bindings,
    pub error: Option<String>,
    pub blocked: bool,
    pub tray: bool,
    pub power: Option<Power>,
    #[cfg(windows)]
    pub wheel: Option<crate::wheel::Wheel>,
}

fn rebind(manager: &mut dyn HotkeyManager, before: &Bindings, after: &Bindings) -> Result<()> {
    shortcuts::replace(before, after, |add, key| {
        let binding = HotkeyBinding::Item(rolan_core::model::Id::from_raw(key.display()));
        if add { manager.register(binding,key)?; } else { manager.unregister(&binding); }
        Ok(())
    })
}
pub fn login_enabled() -> bool {
    WindowsAutoStart.current_mode() == AutoStartMode::Registry
}
fn set_login(desired: bool) -> Result<()> {
    WindowsAutoStart.apply(AutoStartMode::from_settings(desired,false))
}

// Order matters: never leave a new login entry or key binding behind after a failed save.
fn commit(
    old_login: bool,
    new_login: bool,
    mut keys: impl FnMut(bool) -> Result<()>,
    mut login: impl FnMut(bool) -> Result<()>,
    store: impl FnOnce() -> Result<()>,
) -> Result<()> {
    keys(true)?;
    let changed = old_login != new_login;
    let operation = (|| {
        if changed {
            login(new_login)?;
        }
        store()
    })();
    if let Err(e) = operation {
        let mut issues = Vec::new();
        if changed {
            if let Err(e) = login(old_login) {
                issues.push(format!("登录项：{e}"));
            }
        }
        if let Err(e) = keys(false) {
            issues.push(format!("快捷键：{e}"));
        }
        if !issues.is_empty() {
            bail!("{e}；未能完整回滚：{}", issues.join("，"))
        }
        return Err(e);
    }
    Ok(())
}

impl Desk {
    pub fn locked(&self) -> std::sync::MutexGuard<'_, Runtime> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn start(root: PathBuf, login_only: bool) -> Self {
        let mut state = Runtime {
            login_only,
            ..Default::default()
        };
        match Settings::load(&root) {
            Ok(prefs) => state.prefs = prefs,
            Err(e) => {
                state.blocked = true;
                state.error = Some(format!(
                    "配置异常，旧文件已保留。请先还原上一份配置。原因：{e}"
                ));
            }
        }
        Self {
            hotkeys: Mutex::new(WindowsHotkeyManager::new()),
            root,
            state: Mutex::new(state),
        }
    }
    pub fn activate(&self, manual: bool) {
        let mut s = self.locked();
        if s.blocked {
            return;
        }
        if manual && !s.login_only {
            return;
        }
        if manual {
            s.login_only = false;
        }
        let login = s.login_only;
        let mut problems = Vec::new();
        match shortcuts::bindings(&s.prefs, login) {
            Ok(next) => {
                // Startup is best-effort per shortcut: one global conflict must not hide others.
                for (id, (key, action)) in next {
                    if s.bound.contains_key(&id) {
                        continue;
                    }
                    if let Err(e) = self.hotkeys.lock().unwrap().register(HotkeyBinding::Item(rolan_core::model::Id::from_raw(key.display())),key) {
                        problems.push(format!("{action} 快捷键未注册：{e}"));
                    } else {
                        s.bound.insert(id, (key, action));
                    }
                }
            }
            Err(e) => problems.push(e.to_string()),
        }
        if s.prefs.active("power", login) && s.power.is_none() {
            match Power::start(s.prefs.plan.clone()) {
                Ok(p) => s.power = Some(p),
                Err(e) => problems.push(e.to_string()),
            }
        }
        #[cfg(windows)]
        if s.prefs.active("wheel", login) && s.wheel.is_none() {
            match crate::wheel::Wheel::start(&self.root) {
                Ok(w) => s.wheel = Some(w),
                Err(e) => problems.push(e.to_string()),
            }
        }
        if !problems.is_empty() {
            s.error = Some(problems.join("；"));
        }
    }
    pub fn save(
        &self,
        next: Settings,
        revision: u64,
        sync_login: bool,
    ) -> Result<()> {
        let mut s = self.locked();
        ensure!(revision == s.revision, "设置已改变，请刷新后重试");
        ensure!(!s.blocked, "当前配置不可写，请先还原");
        if s.prefs.library.locked {
            let mut allowed = s.prefs.library.clone();
            allowed.locked = next.library.locked;
            ensure!(allowed == next.library, "请先解锁启动台");
        }
        next.validate()?;
        let keys = shortcuts::bindings(&next, s.login_only)?;
        let start_power = next.active("power", s.login_only)
            && (!s.prefs.active("power", s.login_only) || next.plan != s.prefs.plan);
        let start_wheel = next.active("wheel", s.login_only);
        #[cfg(windows)]
        let wheel = if start_wheel && s.wheel.is_none() {
            // Acquire the legacy mutex before committing a new activation.
            Some(crate::wheel::Wheel::prepare(&self.root)?)
        } else {
            None
        };
        #[cfg(not(windows))]
        let _ = start_wheel;
        let power = if start_power {
            Some(Power::prepare(next.plan.clone())?)
        } else {
            None
        };
        let touch_login = sync_login || s.prefs.login() != next.login();
        let old_login = if touch_login {
            login_enabled()
        } else {
            next.login()
        };
        commit(
            old_login,
            next.login(),
            |apply| {
                if apply {
                    rebind(&mut *self.hotkeys.lock().unwrap(), &s.bound, &keys)
                } else {
                    rebind(&mut *self.hotkeys.lock().unwrap(), &keys, &s.bound)
                }
            },
            set_login,
            || next.save(&self.root),
        )?;
        // Activation is gated on the successful OS + persistence transaction.
        if let Some(p) = &power {
            p.activate();
        }
        #[cfg(windows)]
        if let Some(w) = &wheel {
            w.activate();
        }
        s.bound = keys;
        if !next.active("power", s.login_only) {
            s.power = None;
        } else if power.is_some() {
            s.power = power;
        }
        #[cfg(windows)]
        if !start_wheel {
            s.wheel = None;
        } else if wheel.is_some() {
            s.wheel = wheel;
        }
        s.prefs = next;
        s.revision += 1;
        s.error = None;
        Ok(())
    }
    pub fn restore(&self, revision: u64) -> Result<()> {
        let prior = self.root.join("previous.json");
        let target = self.root.join("settings.json");
        let (blocked, locked) = {
            let s = self.locked();
            ensure!(s.revision == revision, "配置已变更，重新打开设置后再试");
            (s.blocked, s.prefs.library.locked)
        };
        let mut prev = if prior.try_exists()? {
            serde_json::from_slice::<Settings>(&store::read(&prior)?)?
        } else {
            ensure!(blocked, "没有可还原的配置");
            Settings::default()
        };
        prev.validate()?;
        if !blocked {
            ensure!(!locked, "请先解锁启动台");
            return self.save(prev, revision, true);
        }
        // A damaged file is quarantined, never overwritten or uploaded.
        for module in prev.modules.values_mut() {
            module.login = false;
            module.enabled = false;
        }
        prev.keys.clear();
        let kept = self
            .root
            .join(format!("invalid-{}.json", uuid::Uuid::new_v4()));
        std::fs::rename(&target, &kept)?;
        self.locked().blocked = false;
        if let Err(e) = self.save(prev, revision, true) {
            self.locked().blocked = true;
            if !target.try_exists()? {
                std::fs::rename(kept, target)?;
            }
            return Err(e);
        }
        Ok(())
    }
    pub fn toggle_power(&self) -> Result<()> {
        let mut s = self.locked();
        ensure!(s.prefs.active("power", s.login_only), "请先启用保持唤醒");
        s.power = if s.power.is_some() {
            None
        } else {
            Some(Power::start(s.prefs.plan.clone())?)
        };
        Ok(())
    }
    pub fn wheel_op(&self, kind: &str, data: Value) -> Result<()> {
        #[cfg(windows)]
        return self
            .locked()
            .wheel
            .as_ref()
            .context("请先启用滚轮模块")?
            .send(kind, data);
        #[cfg(not(windows))]
        {
            let _ = (kind, data);
            bail!("滚轮恢复仅支持 Windows")
        }
    }
    pub fn events(&self) -> Vec<String> {
        let events = self.hotkeys.lock().unwrap().poll_events();
        if events.is_empty() {return Vec::new()}
        let s = self.locked();
        events.into_iter().filter_map(|e|s.bound.values().find(|(key,_)| *key==e.hotkey).map(|(_,v)|v.clone())).collect()
    }
    pub fn monitor(&self, page: &str) -> Result<Value> {
        let s = self.locked();
        let power = s
            .power
            .as_ref()
            .map(|p| p.status.lock().unwrap_or_else(|e| e.into_inner()).clone());
        let mut result = json!({"power":power, "revision":s.revision});
        #[cfg(windows)]
        {
            if page == "wheel" || page == "home" {
                result["wheel"] = s.wheel.as_ref().map(|w| w.view()).unwrap_or(Value::Null);
            }
            if matches!(page, "remote" | "switcher") && s.prefs.active("remote", s.login_only) {
                result["sessions"] = json!(crate::remote::native::sessions()?);
            }
        }
        #[cfg(not(windows))]
        let _ = (&mut result, page);
        Ok(result)
    }
    #[cfg(windows)]
    pub fn remote(&self, action: &str, data: Value) -> Result<Value> {
        use crate::remote::{native, Profiles};
        {let s = self.locked(); ensure!(s.prefs.active("remote", s.login_only), "请先启用远程桌面");}
        let path = self.root.join("sessions.dat");
        let load = || -> Result<Profiles> {
            if path.try_exists()? {
                native::load(&path)
            } else {
                Ok(Profiles::default())
            }
        };
        match action {
            "list" => return Ok(json!(load()?)),
            "save" => {
                let old = load()?;
                ensure!(json!(old) == data["previous"], "连接已改变，请刷新后重试");
                let p = serde_json::from_value(data["profiles"].clone())?;
                native::save(&path, &p)?;
            }
            "connect" => {
                let p = load()?;
                let name = data.as_str().context("缺少连接名称")?;
                let item = p
                    .connections
                    .iter()
                    .find(|p| p.name == name)
                    .context("连接已更新")?;
                native::launch(&self.root, item)?;
            }
            _ => {
                native::activate(action)?;
            }
        }
        Ok(Value::Null)
    }
    #[cfg(not(windows))]
    pub fn remote(&self, _: &str, _: Value) -> Result<Value> {
        Err(anyhow::anyhow!("MSTSC 仅支持 Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_write_rolls_back_os_mutations_in_reverse_order() {
        let seen = std::cell::RefCell::new(Vec::new());
        assert!(commit(
            false,
            true,
            |enable| {
                seen.borrow_mut().push(("keys", enable));
                Ok(())
            },
            |enable| {
                seen.borrow_mut().push(("login", enable));
                Ok(())
            },
            || Err(anyhow::anyhow!("disk full"))
        )
        .is_err());
        assert_eq!(
            seen.into_inner(),
            vec![
                ("keys", true),
                ("login", true),
                ("login", false),
                ("keys", false)
            ]
        );
    }
    #[test]
    fn a_global_conflict_does_not_change_settings_or_login() {
        assert!(commit(
            true,
            false,
            |_| Err(anyhow::anyhow!("busy")),
            |_| panic!("login should be untouched"),
            || panic!("store should be untouched")
        )
        .is_err());
    }
}
