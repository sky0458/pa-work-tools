use crate::store::{supported, Settings};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use rolan_core::model::Hotkey as Shortcut;
trait NativeKey { fn id(&self) -> u32; }
impl NativeKey for Shortcut { fn id(&self) -> u32 { self.modifiers << 16 | self.vk_code } }

pub type Bindings = BTreeMap<u32, (Shortcut, String)>;

pub fn parse(input: &str) -> Result<Shortcut> { parse_for(input, false) }

pub fn parse_notes(input: &str) -> Result<Shortcut> { parse_for(input, true) }

fn parse_for(input: &str, notes: bool) -> Result<Shortcut> {
    ensure!(input.is_ascii() && input.len() <= 70, "快捷键格式无效");
    let upper = input.to_ascii_uppercase();
    let mut parts: Vec<_> = upper.split('+').map(str::trim).collect();
    let key = parts.pop().context("缺少按键")?;
    let mut mods = BTreeSet::new();
    for part in parts {
        let name = match part {
            "CTRL" | "CONTROL" => "Ctrl",
            "ALT" | "OPTION" => "Alt",
            "SHIFT" => "Shift",
            "CMD" | "COMMAND" if cfg!(target_os = "macos") => "Super",
            "WIN" if cfg!(windows) => "Super",
            "SUPER" | "META" => "Super",
            _ => bail!("不支持的修饰键 {part}"),
        };
        ensure!(mods.insert(name), "重复的修饰键");
    }
    ensure!(
        (key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric())
            || matches!(
                key,
                "SPACE" | "LEFT" | "RIGHT" | "UP" | "DOWN" | "ARROWLEFT" | "ARROWRIGHT" | "ARROWUP" | "ARROWDOWN"
            )
            || key
                .strip_prefix('F')
                .is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n))),
        "请使用字母、数字、F1–F11、Space 或方向键"
    );
    let canonical = format!("{}+{key}", mods.into_iter().collect::<Vec<_>>().join("+"));
    let shortcut = Shortcut::parse(&canonical.replace("ARROW", ""))
        .ok_or_else(|| anyhow!("快捷键无效：{input}"))?;
    if let Some(reason) = if notes { shortcut.notes_registration_error() } else { shortcut.registration_error() } {
        bail!("{reason}");
    }
    Ok(shortcut)
}

fn owner(action: &str) -> Result<&'static str> {
    Ok(match action {
        "home" | "settings" => "",
        "launcher" => "launcher",
        "power-toggle" => "power",
        "wheel-pause" | "wheel-fix" => "wheel",
        "remote" | "next" | "previous" | "host" => "remote",
        s if s
            .strip_prefix("slot:")
            .is_some_and(|i| i.parse::<usize>().is_ok_and(|n| (1..=9).contains(&n))) =>
        {
            "remote"
        }
        _ => bail!("快捷键目标不存在"),
    })
}

pub fn bindings(settings: &Settings, login: bool) -> Result<Bindings> {
    let mut out = Bindings::new();
    let mut all = BTreeMap::new();
    let mut add = |module: &str, action: String, raw: &str| -> Result<()> {
        if raw.trim().is_empty() {
            return Ok(());
        }
        ensure!(
            module.is_empty() || supported(module),
            "该快捷键在此平台不可用"
        );
        let key = parse(raw)?;
        if let Some(conflict) = all.insert(key.id(), action.clone()) {
            bail!("快捷键 {raw} 已分配给 {conflict}")
        }
        if module.is_empty() || settings.active(module, login) {
            out.insert(key.id(), (key, action));
        }
        Ok(())
    };
    for (action, raw) in &settings.keys {
        let module=owner(action)?;
        if module=="remote" && !settings.controller.global_hotkeys {continue;}
        add(module, action.clone(), raw)?;
    }
    for item in &settings.library.items {
        add("launcher", format!("item:{}", item.id), &item.hotkey)?;
    }
    Ok(out)
}

/// Acquire new shortcuts first. Unchanged combinations are never released, even when
/// their actions swap. On any error reverse only the operations already performed.
pub fn replace(
    old: &Bindings,
    next: &Bindings,
    mut change: impl FnMut(bool, Shortcut) -> Result<()>,
) -> Result<()> {
    let mut undo = Vec::new();
    for (add, source, exclude) in [(true, next, old), (false, old, next)] {
        for (id, (key, action)) in source {
            if exclude.contains_key(id) {
                continue;
            }
            if let Err(e) = change(add, *key) {
                let mut failed = false;
                for (register, shortcut) in undo.into_iter().rev() {
                    failed |= change(register, shortcut).is_err();
                }
                let suffix = if failed {
                    "；部分回滚失败，请重启"
                } else {
                    ""
                };
                bail!("无法应用 {action} 的快捷键，请检查系统占用：{e}{suffix}")
            }
            undo.push((!add, *key));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_aliases_and_cross_scope_collisions() {
        let mut s = Settings::default();
        s.keys.insert("home".into(), "Ctrl+Alt+L".into());
        s.keys.insert("launcher".into(), "option+Control+l".into());
        assert!(bindings(&s, false).is_err());
        for invalid in [
            "A",
            "Shift+B",
            "Win+E",
            "Ctrl+Meta+Z",
            "Super+Shift+S",
            "F12",
            "Alt+Ctrl+F12",
            "Alt+F4",
            "Control+Ctrl+A",
            "Meta+Space",
            "Ctrl+Space",
            "Ctrl+F99",
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
    }
    #[test]
    fn default_summon_and_all_mstsc_chords_still_resolve() {
        let mut settings = Settings::default();
        settings.modules.get_mut("remote").unwrap().enabled = true;
        let keys = bindings(&settings, false).unwrap();
        assert_eq!(keys.len(), 12);
        let check = |raw: &str, action: &str| {
            let key = parse(raw).unwrap();
            assert_eq!(keys[&key.id()].1.as_str(), action);
        };
        check("Alt+Space", "launcher");
        check("Ctrl+Alt+Shift+Left", "previous");
        check("Ctrl+Alt+Shift+Right", "next");
        for n in 1..=9 {
            check(&format!("Alt+Shift+{n}"), &format!("slot:{n}"));
        }
    }

    #[test]
    fn invalid_legacy_settings_cannot_replace_the_last_good_file() {
        let dir = tempfile::tempdir().unwrap();
        let good = Settings::default();
        good.save(dir.path()).unwrap();
        let mut old = good.clone();
        old.keys.insert("launcher".into(), "Win+Shift+S".into());
        assert!(old.save(dir.path()).is_err());
        assert_eq!(Settings::load(dir.path()).unwrap(), good);

        let file = dir.path().join("settings.json");
        let raw = serde_json::to_vec(&old).unwrap();
        std::fs::write(&file, &raw).unwrap();
        let err = Settings::load(dir.path()).unwrap_err();
        assert!(err.to_string().contains("Win"));
        assert_eq!(std::fs::read(&file).unwrap(), raw);
    }

    #[test]
    fn registration_failure_keeps_existing_keys() {
        let mut s = Settings::default();
        s.keys.insert("home".into(), "Alt+Shift+H".into());
        let old = bindings(&s, false).unwrap();
        s.keys.insert("home".into(), "Ctrl+Alt+Z".into());
        s.keys.insert("launcher".into(), "Ctrl+Alt+F".into());
        let next = bindings(&s, false).unwrap();
        let mut registered: BTreeSet<u32> = old.keys().copied().collect();
        let mut adds = 0;
        let result = replace(&old, &next, |register, key| {
            if register {
                adds += 1;
                if adds == 2 {
                    bail!("busy")
                }
                registered.insert(key.id());
            } else {
                registered.remove(&key.id());
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(registered, old.keys().copied().collect());
        assert_eq!(bindings(&s, true).unwrap().len(), 1);
    }
}
