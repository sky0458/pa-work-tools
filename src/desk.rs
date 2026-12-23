use crate::{
    power::Power,
    shortcuts::{self, Bindings},
    store::{self, Settings, TrayLeftClick},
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
    vault_io: Mutex<()>,
}

#[derive(Default)]
pub struct Runtime {
    pub prefs: Settings,
    pub notes_prefs: crate::notes::prefs::Prefs,
    pub notes_settings_error: Option<String>,
    pub notes_opened_manually: bool,
    pub login_only: bool,
    pub revision: u64,
    pub bound: Bindings,
    capturing: bool,
    pub error: Option<String>,
    pub blocked: bool,
    pub tray: bool,
    pub power: Option<Power>,
    #[cfg(windows)]
    pub wheel: Option<crate::wheel::Wheel>,
}

fn register_for(manager:&mut WindowsHotkeyManager,binding:HotkeyBinding,key:rolan_core::model::Hotkey,
    action:&str)->Result<(),rolan_platform::HotkeyError>{
    if action==crate::notes::prefs::ACTION {manager.register_notes(binding,key)}
    else{manager.register(binding,key)}
}

fn rebind(manager: &mut WindowsHotkeyManager, before: &Bindings, after: &Bindings) -> Result<()> {
    shortcuts::replace(before, after, |add, key| {
        let binding=HotkeyBinding::Item(rolan_core::model::Id::from_raw(key.display()));
        let id=key.modifiers<<16|key.vk_code;
        // A rollback acquire is also validated in its original action's scope.
        let action=after.get(&id).or_else(||before.get(&id)).map_or("",|(_,action)|action.as_str());
        if add{register_for(manager,binding,key,action)?;}else{manager.unregister(&binding);}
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

fn configured_keys(host: &Settings, notes: &crate::notes::prefs::Prefs, login_only: bool, notes_manual: bool) -> Result<Bindings> {
    let mut keys = shortcuts::bindings(host, login_only)?;
    notes.add_binding(&mut keys, login_only && !notes_manual)?;
    Ok(keys)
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
        match crate::notes::prefs::Prefs::load(&root) {
            Ok(prefs) => state.notes_prefs = prefs,
            Err(_) => state.notes_settings_error = Some("便签偏好文件不可读，已保留原文件".into()),
        }
        Self {
            hotkeys: Mutex::new(WindowsHotkeyManager::new()),
            root,
            state: Mutex::new(state),
            vault_io: Mutex::new(()),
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
        if !s.capturing { match shortcuts::bindings(&s.prefs, login) {
            Ok(mut next) => {
                if let Err(error) = s.notes_prefs.add_binding(&mut next, login && !s.notes_opened_manually) {
                    problems.push(error.to_string());
                }
                // Startup is best-effort per shortcut: one global conflict must not hide others.
                for (id, (key, action)) in next {
                    if s.bound.contains_key(&id) {
                        continue;
                    }
                    if let Err(e) = register_for(&mut *self.hotkeys.lock().unwrap(),HotkeyBinding::Item(rolan_core::model::Id::from_raw(key.display())),key,&action) {
                        problems.push(format!("{action} 快捷键未注册：{e}"));
                    } else {
                        s.bound.insert(id, (key, action));
                    }
                }
            }
            Err(e) => problems.push(e.to_string()),
        } }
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
    pub fn begin_capture(&self) -> Result<()> {
        let mut state = self.locked();
        ensure!(!state.capturing, "另一个录制框正在使用，请先结束它");
        state.capturing = true;
        let result = self.hotkeys.lock().unwrap().release_for_capture();
        drop(state);
        if let Err(e) = result {
            // FIFO thread commands: in case the release was queued but late,
            // request restoration behind it before letting the user record.
            let restore = self.end_capture();
            return Err(anyhow::anyhow!("不能安全开始录制：{e}{}",restore.err().map_or(String::new(),|e|format!("；{e}"))));
        }
        Ok(())
    }

    pub fn end_capture(&self) -> Result<()> {
        let mut state = self.locked();
        if !std::mem::take(&mut state.capturing) { return Ok(()); }
        let mut manager = self.hotkeys.lock().unwrap();
        let desired=configured_keys(&state.prefs,&state.notes_prefs,state.login_only,state.notes_opened_manually)
            .unwrap_or_else(|_| shortcuts::bindings(&state.prefs,state.login_only).unwrap_or_default());
        let keep=std::mem::take(&mut state.bound);
        let mut errors=Vec::new();
        for (id,(key,action)) in keep {
            if desired.get(&id)!=Some(&(key,action.clone())) {continue;}
            let binding=HotkeyBinding::Item(rolan_core::model::Id::from_raw(key.display()));
            if let Err(e)=register_for(&mut *manager,binding,key,&action){errors.push(format!("{action}：{e}"));}
            else{state.bound.insert(id,(key,action));}
        }
        ensure!(errors.is_empty(),"部分原快捷键被占用，未改配置：{}",errors.join("；"));
        Ok(())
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
        ensure!(!s.capturing, "请先结束快捷键录制");
        if s.prefs.library.locked {
            let mut allowed = s.prefs.library.clone();
            allowed.locked = next.library.locked;
            ensure!(allowed == next.library, "请先解锁启动台");
        }
        next.validate()?;
        let keys = configured_keys(&next, &s.notes_prefs, s.login_only, s.notes_opened_manually)?;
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
        let next_login = next.login() || s.notes_prefs.logon();
        let touch_login = sync_login || (s.prefs.login() || s.notes_prefs.logon()) != next_login;
        let old_login = if touch_login { login_enabled() } else { next_login };
        commit(
            old_login,
            next_login,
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
    /// A notes-only update cannot reconfigure remote, power, wheel, or the host's settings file.
    pub fn set_notes_prefs(&self, next: crate::notes::prefs::Prefs, manual: bool) -> Result<()> {
        let mut s = self.locked();
        ensure!(s.notes_settings_error.is_none(), "便签偏好文件不可写，请先保留并还原");
        ensure!(!s.capturing, "请先结束当前快捷键录制");
        next.validate()?;
        let opened_manually = s.notes_opened_manually || manual;
        let binding_changed = (next.enabled, next.login, &next.hotkey)
            != (s.notes_prefs.enabled, s.notes_prefs.login, &s.notes_prefs.hotkey)
            || s.login_only && opened_manually != s.notes_opened_manually;
        if !binding_changed {
            if next != s.notes_prefs { next.save(&self.root)?; }
            s.notes_prefs = next;
            s.notes_opened_manually = opened_manually;
            return Ok(());
        }
        let mut keys = s.bound.clone();
        keys.retain(|_, (_, action)| action != crate::notes::prefs::ACTION);
        // Validate against every configured module, including those not started at login.
        configured_keys(&s.prefs, &next, false, true)?;
        next.add_binding(&mut keys, s.login_only && !opened_manually)?;
        let next_login = s.prefs.login() || next.logon();
        let before_login = s.prefs.login() || s.notes_prefs.logon();
        let old_login = if next_login != before_login { login_enabled() } else { next_login };
        let before = s.bound.clone();
        let write = next != s.notes_prefs;
        commit(
            old_login, next_login,
            |apply| if apply { rebind(&mut *self.hotkeys.lock().unwrap(), &before, &keys) }
                      else { rebind(&mut *self.hotkeys.lock().unwrap(), &keys, &before) },
            set_login,
            || if write { next.save(&self.root) } else { Ok(()) },
        )?;
        s.bound = keys;
        s.notes_opened_manually = opened_manually;
        s.notes_prefs = next;
        Ok(())
    }

    pub fn set_tray_left_click(&self, choice: TrayLeftClick, revision: u64) -> Result<()> {
        let mut state = self.locked();
        ensure!(revision == state.revision, "设置已改变，请刷新后重试");
        ensure!(!state.blocked, "当前配置不可写，请先还原");
        if state.prefs.tray_left_click == choice {
            return Ok(());
        }
        let mut next = state.prefs.clone();
        next.tray_left_click = choice;
        // This preference never changes global keys, modules or registry
        // startup. Publish it only after the existing atomic save commits.
        next.save(&self.root)?;
        state.prefs = next;
        state.revision += 1;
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
            Settings::decode(&store::read(&prior)?)?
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
        if s.capturing { return Vec::new(); }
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
        }
        #[cfg(not(windows))]
        let _ = (&mut result, page);
        Ok(result)
    }
    fn require_remote(&self) -> Result<()> {
        let s = self.locked();
        ensure!(!s.blocked && s.prefs.active("remote", s.login_only), "请先启用远程桌面");
        Ok(())
    }

    pub fn vault(&self) -> Result<crate::remote::Snapshot> {
        self.require_remote()?;
        let _io = self.vault_io.lock().map_err(|_| anyhow::anyhow!("Vault 当前不可用"))?;
        Ok(crate::remote::Vault::load_local(&self.root.join("sessions.dat"))?.snapshot())
    }

    pub fn check_account_edit(&self, book: Option<&crate::remote::Book>, old: Option<&crate::remote::Account>,
                              name: &str, username: &str) -> Result<()> {
        self.require_remote()?;
        let _io = self.vault_io.lock().map_err(|_| anyhow::anyhow!("Vault 当前不可用"))?;
        crate::remote::Vault::load_local(&self.root.join("sessions.dat"))?
            .check_account_destination(book, old, name, username)
    }

    pub fn change_vault<T>(&self, edit: impl FnOnce(&mut crate::remote::Vault) -> Result<T>) -> Result<T> {
        self.require_remote()?;
        let _io = self.vault_io.lock().map_err(|_| anyhow::anyhow!("Vault 当前不可用"))?;
        let path = self.root.join("sessions.dat");
        // Never replace an invalid/unreadable source with an empty vault.
        let mut local = crate::remote::Vault::load_local(&path)?;
        let result = edit(&mut local)?;
        local.save(&path)?;
        Ok(result)
    }

    pub fn export_vault(&self, target: &std::path::Path) -> Result<()> {
        self.require_remote()?;
        let _io = self.vault_io.lock().map_err(|_| anyhow::anyhow!("Vault 当前不可用"))?;
        crate::remote::Vault::load_local(&self.root.join("sessions.dat"))?.export_metadata(target)
    }

    pub fn connect(&self, profile: &crate::remote::Profile, use_vault: bool, expected: Option<&crate::remote::Account>) -> Result<()> {
        self.require_remote()?;
        let _io = self.vault_io.lock().map_err(|_| anyhow::anyhow!("Vault 当前不可用"))?;
        crate::remote::Vault::load_local(&self.root.join("sessions.dat"))?.launch(&self.root, profile, use_vault, expected)
    }

    pub fn connect_manually(&self, profile: &crate::remote::Profile) -> Result<()> {
        self.require_remote()?;
        let _io = self.vault_io.lock().map_err(|_| anyhow::anyhow!("Vault 当前不可用"))?;
        crate::remote::Vault::load_local(&self.root.join("sessions.dat"))?.launch_manually(&self.root, profile)
    }

    pub fn remote(&self, action: &str) -> Result<()> {
        self.require_remote()?;
        crate::remote::native::activate(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_capture_releases_our_binding_then_cancels_and_preserves_it_on_conflict() {
        let dir=tempfile::tempdir().unwrap();
        let d=Desk::start(dir.path().to_owned(),false);
        let mut first=Settings::default();
        first.keys.clear();
        first.keys.insert("home".into(),"Ctrl+Alt+Shift+F10".into());
        first.save(dir.path()).unwrap();
        d.locked().prefs=first.clone();
        d.activate(false);
        let original=shortcuts::parse("Ctrl+Alt+Shift+F10").unwrap();
        assert_eq!(d.hotkeys.lock().unwrap().active_bindings()[0].1,original);
        d.begin_capture().unwrap();
        assert!(d.hotkeys.lock().unwrap().active_bindings().is_empty());
        assert!(d.events().is_empty());
        // A separate HWND stands in for another consumer: Win32 confirms
        // our old chord was genuinely released, without any injected input.
        let item=HotkeyBinding::Item(rolan_core::model::Id::from_raw("ci"));
        let mut other=WindowsHotkeyManager::new();
        other.register(item.clone(),original).unwrap();
        other.release_for_capture().unwrap();
        d.end_capture().unwrap();
        assert_eq!(d.hotkeys.lock().unwrap().active_bindings()[0].1,original);
        assert_eq!(Settings::load(dir.path()).unwrap(),first);

        let reserved=shortcuts::parse("Ctrl+Alt+Shift+F11").unwrap();
        other.register(item,reserved).unwrap();
        let mut changed=first.clone();
        changed.keys.insert("home".into(),reserved.display());
        assert!(d.save(changed,0,false).is_err(),"real RegisterHotKey conflict must reject save");
        assert_eq!(d.hotkeys.lock().unwrap().active_bindings()[0].1,original);
        assert_eq!(Settings::load(dir.path()).unwrap(),first);
    }

    #[test]
    fn notes_can_rebind_and_restart_without_changing_host_settings() {
        use crate::notes::prefs::Prefs;
        let fixture=tempfile::tempdir().unwrap();
        let mut host=Settings::default();
        host.keys.clear();
        host.save(fixture.path()).unwrap();
        let host_bytes=std::fs::read(fixture.path().join("settings.json")).unwrap();
        let first=shortcuts::parse("Ctrl+Alt+Shift+F6").unwrap();
        let second=shortcuts::parse("Ctrl+Alt+Shift+F7").unwrap();
        let mut peer=WindowsHotkeyManager::new();
        let peer_id=HotkeyBinding::Item(rolan_core::model::Id::from_raw("owned-notes-test"));
        {
            let desk=Desk::start(fixture.path().to_owned(),false);
            let mut pref=Prefs{enabled:true,hotkey:first.display(),..Prefs::default()};
            desk.set_notes_prefs(pref.clone(),true).unwrap();
            assert!(desk.hotkeys.lock().unwrap().active_bindings().iter().any(|(_,key)|*key==first));
            peer.register(peer_id.clone(),second).unwrap();
            let saved=Prefs::load(fixture.path()).unwrap();
            pref.hotkey=second.display();
            assert!(desk.set_notes_prefs(pref.clone(),true).is_err());
            assert_eq!(Prefs::load(fixture.path()).unwrap(),saved);
            assert!(desk.hotkeys.lock().unwrap().active_bindings().iter().any(|(_,key)|*key==first));
            peer.release_for_capture().unwrap();
            desk.set_notes_prefs(pref,true).unwrap();
            peer.register(peer_id.clone(),first).expect("old global registration must actually be released");
        }
        let restarted=Desk::start(fixture.path().to_owned(),false);
        restarted.activate(false);
        assert!(restarted.hotkeys.lock().unwrap().active_bindings().iter().any(|(_,key)|*key==second));
        let mut cleared=Prefs::load(fixture.path()).unwrap();
        cleared.hotkey.clear();
        restarted.set_notes_prefs(cleared,true).unwrap();
        assert!(restarted.hotkeys.lock().unwrap().active_bindings().is_empty());
        assert_eq!(std::fs::read(fixture.path().join("settings.json")).unwrap(),host_bytes);
    }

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
