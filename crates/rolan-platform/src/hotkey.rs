// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 全局热键抽象（PRD §5.3.1、§5.5）。
//!
//! Windows 侧用 `RegisterHotKey`，其最大好处是**冲突检测可靠**：
//! 注册失败直接返回 `ERROR_HOTKEY_ALREADY_REGISTERED`，
//! 因此不需要 macOS 版那种“常见占用名单猜测”。

use std::collections::HashMap;

use rolan_core::model::{Hotkey, Id};

/// 一个热键绑定的用途。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HotkeyBinding {
    /// 呼出 / 隐藏面板
    Summon,
    /// 直接进入搜索态
    Search,
    /// 单项热键
    Item(Id),
}

/// 热键触发事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyEvent {
    pub binding: HotkeyBinding,
    pub hotkey: Hotkey,
}

/// 注册失败原因。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HotkeyError {
    /// `ERROR_HOTKEY_ALREADY_REGISTERED`：已被其他程序占用（PRD §5.5.2）
    #[error("热键 {0} 已被其他程序占用")]
    AlreadyRegistered(String),
    /// 组合非法（无修饰键等）
    #[error("热键组合非法：{0}")]
    Invalid(String),
    /// 平台不支持
    #[error("当前平台不支持全局热键")]
    Unsupported,
    /// 其它系统错误
    #[error("注册热键失败：{0}")]
    Other(String),
}

/// 全局热键管理器。
pub trait HotkeyManager: Send {
    /// 注册一个绑定。替换失败时保留同 binding 的原有合法组合。
    fn register(&mut self, binding: HotkeyBinding, hotkey: Hotkey) -> Result<(), HotkeyError>;

    /// 解除一个绑定。
    fn unregister(&mut self, binding: &HotkeyBinding);

    /// 解除全部绑定（退出前 / 重新加载配置）。
    fn unregister_all(&mut self);

    /// Quiesce only bindings owned by this manager, acknowledging that the
    /// platform no longer intercepts them before a capture field gets focus.
    fn release_for_capture(&mut self) -> Result<(), HotkeyError> {
        self.unregister_all();
        self.poll_events();
        Ok(())
    }

    /// 取出自上次调用以来触发的事件。
    fn poll_events(&mut self) -> Vec<HotkeyEvent>;

    /// 当前已成功注册的绑定。
    fn active_bindings(&self) -> Vec<(HotkeyBinding, Hotkey)>;
}

/// 批量应用一组绑定，返回失败列表（供设置页提示）。
pub fn apply_bindings(
    manager: &mut dyn HotkeyManager,
    desired: &[(HotkeyBinding, Hotkey)],
) -> Vec<(HotkeyBinding, Hotkey, HotkeyError)> {
    for (binding, _) in manager.active_bindings() {
        if !desired.iter().any(|(b, _)| b == &binding) { manager.unregister(&binding); }
    }
    let mut failures = Vec::new();
    for (binding, hotkey) in desired {
        if let Err(err) = manager.register(binding.clone(), *hotkey) {
            failures.push((binding.clone(), *hotkey, err));
        }
    }
    failures
}

/// 内存实现：不碰系统，用于测试与非 Windows 平台占位。
#[derive(Debug, Default)]
pub struct NoopHotkeyManager {
    registered: HashMap<HotkeyBinding, Hotkey>,
    /// 模拟“已被其它程序占用”的组合
    pub blocked: Vec<Hotkey>,
    pending: Vec<HotkeyEvent>,
}

impl NoopHotkeyManager {
    /// 测试辅助：模拟一次热键触发。
    pub fn simulate(&mut self, hotkey: Hotkey) {
        if let Some((binding, hk)) = self
            .registered
            .iter()
            .find(|(_, hk)| **hk == hotkey)
            .map(|(b, hk)| (b.clone(), *hk))
        {
            self.pending.push(HotkeyEvent {
                binding,
                hotkey: hk,
            });
        }
    }
}

impl HotkeyManager for NoopHotkeyManager {
    fn register(&mut self, binding: HotkeyBinding, hotkey: Hotkey) -> Result<(), HotkeyError> {
        if let Some(reason) = hotkey.registration_error() {
            return Err(HotkeyError::Invalid(format!("{hotkey}：{reason}")));
        }
        if self.blocked.contains(&hotkey) {
            return Err(HotkeyError::AlreadyRegistered(hotkey.display()));
        }
        if self
            .registered
            .iter()
            .any(|(b, hk)| *hk == hotkey && *b != binding)
        {
            return Err(HotkeyError::AlreadyRegistered(hotkey.display()));
        }
        self.registered.insert(binding, hotkey);
        Ok(())
    }

    fn unregister(&mut self, binding: &HotkeyBinding) {
        self.registered.remove(binding);
    }

    fn unregister_all(&mut self) {
        self.registered.clear();
    }

    fn poll_events(&mut self) -> Vec<HotkeyEvent> {
        std::mem::take(&mut self.pending)
    }

    fn active_bindings(&self) -> Vec<(HotkeyBinding, Hotkey)> {
        self.registered
            .iter()
            .map(|(b, hk)| (b.clone(), *hk))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_and_trigger() {
        let mut m = NoopHotkeyManager::default();
        let hk = Hotkey::default_summon();
        m.register(HotkeyBinding::Summon, hk).unwrap();
        assert_eq!(m.active_bindings().len(), 1);
        m.simulate(hk);
        let events = m.poll_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].binding, HotkeyBinding::Summon);
        assert!(m.poll_events().is_empty(), "事件应被取走");
    }

    #[test]
    fn duplicate_registration_is_rejected() {
        let mut m = NoopHotkeyManager::default();
        let hk = Hotkey::default_summon();
        m.register(HotkeyBinding::Summon, hk).unwrap();
        let err = m
            .register(HotkeyBinding::Item(Id::from_raw("x")), hk)
            .unwrap_err();
        assert!(matches!(err, HotkeyError::AlreadyRegistered(_)));
        // 同一个 binding 重复注册视为更新
        assert!(m.register(HotkeyBinding::Summon, hk).is_ok());
    }

    #[test]
    fn blocked_by_other_program_reports_already_registered() {
        // PRD §5.5.2：注册失败明确提示“已被其他程序占用”并拒绝保存
        let mut m = NoopHotkeyManager::default();
        let hk = Hotkey::parse("Ctrl+Alt+Q").unwrap();
        m.blocked.push(hk);
        let err = m.register(HotkeyBinding::Summon, hk).unwrap_err();
        assert_eq!(err, HotkeyError::AlreadyRegistered("Ctrl+Alt+Q".into()));
        assert_eq!(err.to_string(), "热键 Ctrl+Alt+Q 已被其他程序占用");
    }

    #[test]
    fn invalid_combo_is_rejected() {
        let mut m = NoopHotkeyManager::default();
        let hk = Hotkey::new(0, rolan_core::model::hotkey::vk::KEY_A);
        assert!(matches!(
            m.register(HotkeyBinding::Summon, hk),
            Err(HotkeyError::Invalid(_))
        ));
    }

    #[test]
    fn restoring_invalid_item_does_not_replace_or_trigger_over_previous_binding() {
        let mut manager = NoopHotkeyManager::default();
        let item = HotkeyBinding::Item(Id::from_raw("old"));
        let previous = Hotkey::parse("Ctrl+Alt+Q").unwrap();
        manager.register(item.clone(), previous).unwrap();
        for raw in ["Shift+A", "Ctrl+F12", "Win+Shift+S"] {
            let invalid = Hotkey::parse(raw).unwrap();
            let failures = apply_bindings(&mut manager, &[(item.clone(), invalid)]);
            assert!(matches!(failures.as_slice(), [(_, _, HotkeyError::Invalid(_))]));
            assert_eq!(manager.active_bindings(), vec![(item.clone(), previous)]);
            manager.simulate(invalid);
            assert!(manager.poll_events().is_empty());
            manager.simulate(previous);
            assert_eq!(manager.poll_events()[0].binding, item);
        }
    }

    #[test]
    fn unregister_releases_combo_immediately() {
        // PRD §5.5 验收：解绑立即释放（其他程序可立刻注册同一组合）
        let mut m = NoopHotkeyManager::default();
        let hk = Hotkey::parse("Alt+1").unwrap();
        let a = HotkeyBinding::Item(Id::from_raw("a"));
        let b = HotkeyBinding::Item(Id::from_raw("b"));
        m.register(a.clone(), hk).unwrap();
        assert!(m.register(b.clone(), hk).is_err());
        m.unregister(&a);
        assert!(m.register(b, hk).is_ok());
    }

    #[test]
    fn apply_bindings_reports_failures_without_aborting() {
        let mut m = NoopHotkeyManager::default();
        let taken = Hotkey::parse("Ctrl+Alt+T").unwrap();
        m.blocked.push(taken);
        let desired = vec![
            (HotkeyBinding::Summon, Hotkey::default_summon()),
            (HotkeyBinding::Item(Id::from_raw("a")), taken),
            (
                HotkeyBinding::Item(Id::from_raw("b")),
                Hotkey::parse("Alt+2").unwrap(),
            ),
        ];
        let failures = apply_bindings(&mut m, &desired);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].1, taken);
        assert_eq!(m.active_bindings().len(), 2, "其余绑定仍应生效");
    }
}
