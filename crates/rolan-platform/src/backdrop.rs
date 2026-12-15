//! 窗口材质与窗口级效果（PRD §5.7.2、§5.7.5）。
//!
//! 所有非公开路径都必须“探测 → 失败降级 → 写日志”，纯色兜底永不缺席。

use rolan_core::model::BackdropMaterial;

/// 应用材质的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackdropOutcome {
    /// 请求的材质
    pub requested: BackdropMaterial,
    /// 实际生效的材质
    pub applied: BackdropMaterial,
    /// 降级原因（写日志用）；未降级时为 None
    pub degraded_reason: Option<String>,
}

impl BackdropOutcome {
    pub fn exact(material: BackdropMaterial) -> Self {
        BackdropOutcome {
            requested: material,
            applied: material,
            degraded_reason: None,
        }
    }

    pub fn degraded(
        requested: BackdropMaterial,
        applied: BackdropMaterial,
        reason: impl Into<String>,
    ) -> Self {
        BackdropOutcome {
            requested,
            applied,
            degraded_reason: Some(reason.into()),
        }
    }

    pub fn is_degraded(&self) -> bool {
        self.applied != self.requested
    }
}

/// 窗口效果应用器。`hwnd` 为平台原生窗口句柄的整数形式（Windows 为 HWND）。
pub trait BackdropApplier: Send {
    /// 应用材质，返回实际生效的一档。
    fn apply_material(&self, window: u64, material: BackdropMaterial) -> BackdropOutcome;

    /// 圆角：Win11 用 `DWMWA_WINDOW_CORNER_PREFERENCE`；Win10 返回 false，由 UI 自绘。
    fn apply_rounded_corners(&self, window: u64, enabled: bool) -> bool;

    /// 防截屏：`SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`（PRD §5.7.5）。
    fn set_exclude_from_capture(&self, window: u64, enabled: bool) -> bool;

    /// 让窗口不出现在 Alt+Tab / 任务栏（`WS_EX_TOOLWINDOW`）。
    fn set_tool_window(&self, window: u64, enabled: bool) -> bool;

    /// 系统当前是否深色（读 `AppsUseLightTheme`）。
    fn system_is_dark(&self) -> bool;

    /// 系统强调色（`DwmGetColorizationColor`），`0xRRGGBB`。
    fn system_accent_color(&self) -> Option<u32>;
}

/// 空实现：一律纯色兜底。
#[derive(Debug)]
pub struct NoopBackdropApplier;

impl BackdropApplier for NoopBackdropApplier {
    fn apply_material(&self, _window: u64, material: BackdropMaterial) -> BackdropOutcome {
        if material == BackdropMaterial::SolidTranslucent {
            BackdropOutcome::exact(material)
        } else {
            BackdropOutcome::degraded(
                material,
                BackdropMaterial::SolidTranslucent,
                "当前平台无窗口材质实现",
            )
        }
    }

    fn apply_rounded_corners(&self, _window: u64, _enabled: bool) -> bool {
        false
    }

    fn set_exclude_from_capture(&self, _window: u64, _enabled: bool) -> bool {
        false
    }

    fn set_tool_window(&self, _window: u64, _enabled: bool) -> bool {
        false
    }

    fn system_is_dark(&self) -> bool {
        false
    }

    fn system_accent_color(&self) -> Option<u32> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_always_degrades_to_solid() {
        let a = NoopBackdropApplier;
        let out = a.apply_material(1, BackdropMaterial::Mica);
        assert!(out.is_degraded());
        assert_eq!(out.applied, BackdropMaterial::SolidTranslucent);
        assert!(out.degraded_reason.is_some());

        let out = a.apply_material(1, BackdropMaterial::SolidTranslucent);
        assert!(!out.is_degraded());
        assert!(out.degraded_reason.is_none());
    }

    #[test]
    fn outcome_helpers() {
        let exact = BackdropOutcome::exact(BackdropMaterial::Acrylic);
        assert!(!exact.is_degraded());
        let deg = BackdropOutcome::degraded(
            BackdropMaterial::Acrylic,
            BackdropMaterial::LegacyAcrylic,
            "Win10",
        );
        assert!(deg.is_degraded());
        assert_eq!(deg.degraded_reason.as_deref(), Some("Win10"));
    }
}
