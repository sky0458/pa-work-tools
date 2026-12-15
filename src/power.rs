//! Scheduled power assertions, not synthetic input. State is thread-affine on Windows.
use anyhow::{bail, Result};
use chrono::{Local, Timelike};
use serde::{Deserialize, Serialize};
use std::{
    sync::{mpsc, Arc, Mutex},
    thread,
    time::Duration,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// Local wall clock. Empty means all day; end is exclusive.
    pub periods: Vec<String>,
    pub display: bool,
}

fn minute(s: &str) -> Result<u32> {
    if s.len() != 5
        || !s.is_ascii()
        || &s[2..3] != ":"
        || !s[..2]
            .bytes()
            .chain(s[3..].bytes())
            .all(|b| b.is_ascii_digit())
    {
        bail!("时间格式应为 HH:MM")
    }
    let h = s[..2].parse::<u32>()?;
    let m = s[3..].parse::<u32>()?;
    if h > 23 || m > 59 {
        bail!("时间超出范围")
    }
    Ok(h * 60 + m)
}
fn range(s: &str) -> Result<(u32, u32)> {
    let Some((a, b)) = s.split_once('-') else {
        bail!("时段格式应为 09:00-12:00")
    };
    let (start, end) = (minute(a.trim())?, minute(b.trim())?);
    if start == end {
        bail!("起止不能相同，全天请留空")
    }
    Ok((start, end))
}
impl Plan {
    pub fn validate(&self) -> Result<()> {
        if self.periods.len() > 32 {
            bail!("最多设置 32 个时段")
        }
        for p in &self.periods {
            range(p)?;
        }
        Ok(())
    }
    fn scheduled(&self, minute: u32) -> bool {
        self.periods.is_empty()
            || self.periods.iter().any(|p| {
                range(p).is_ok_and(|(from, to)| {
                    if from < to {
                        (from..to).contains(&minute)
                    } else {
                        minute >= from || minute < to
                    }
                })
            })
    }
}

#[cfg(windows)]
struct Assertion;
#[cfg(windows)]
impl Assertion {
    fn start(display: bool) -> Result<Self> {
        use windows::Win32::System::Power::*;
        let mut flags = ES_CONTINUOUS | ES_SYSTEM_REQUIRED;
        if display {
            flags |= ES_DISPLAY_REQUIRED;
        }
        // SAFETY: the API takes flag bits only; this thread also clears the assertion.
        if unsafe { SetThreadExecutionState(flags) }.0 == 0 {
            bail!("Windows 未允许保持唤醒")
        }
        Ok(Self)
    }
    fn alive(&mut self) -> bool {
        true
    }
}
#[cfg(windows)]
impl Drop for Assertion {
    fn drop(&mut self) {
        use windows::Win32::System::Power::*;
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

#[cfg(target_os = "macos")]
struct Assertion(std::process::Child);
#[cfg(target_os = "macos")]
impl Assertion {
    fn start(display: bool) -> Result<Self> {
        let mut cmd = std::process::Command::new("/usr/bin/caffeinate");
        cmd.arg("-i");
        if display {
            cmd.arg("-d");
        }
        // Also release on a host crash. Never pass -u (declare user activity).
        Ok(Self(
            cmd.arg("-w").arg(std::process::id().to_string()).spawn()?,
        ))
    }
    fn alive(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}
#[cfg(target_os = "macos")]
impl Drop for Assertion {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub struct Power {
    pub status: Arc<Mutex<String>>,
    stop: mpsc::Sender<bool>,
    join: Option<thread::JoinHandle<()>>,
}
impl Power {
    pub fn activate(&self) {
        let _ = self.stop.send(true);
    }
    pub fn start(plan: Plan) -> Result<Self> {
        let power = Self::prepare(plan)?;
        power.activate();
        Ok(power)
    }
    pub fn prepare(plan: Plan) -> Result<Self> {
        plan.validate()?;
        let (stop, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new("正在启动".to_owned()));
        let out = status.clone();
        let spec = plan;
        let join = thread::Builder::new()
            .name("desk-power".into())
            .spawn(move || {
                // A cancelled settings transaction must never assert system power.
                if !matches!(rx.recv(), Ok(true)) {
                    return;
                }
                let mut assertion: Option<Assertion> = None;
                loop {
                    let now = Local::now();
                    let required = spec.scheduled(now.hour() * 60 + now.minute());
                    let message = if !required {
                        assertion = None;
                        "等待下一个时段".into()
                    } else if assertion.as_mut().is_some_and(|a| a.alive()) {
                        "保持唤醒中".into()
                    } else {
                        match Assertion::start(spec.display) {
                            Ok(a) => {
                                assertion = Some(a);
                                "保持唤醒中".into()
                            }
                            Err(e) => format!("无法保持唤醒：{e}"),
                        }
                    };
                    if let Ok(mut s) = out.lock() {
                        *s = message;
                    }
                    // No spin loop; re-evaluate after sleep, DST and time-zone changes.
                    let delay = Duration::from_secs(u64::from((60 - now.second()).min(30)));
                    if !matches!(rx.recv_timeout(delay), Err(mpsc::RecvTimeoutError::Timeout)) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            status,
            stop,
            join: Some(join),
        })
    }
}
impl Drop for Power {
    fn drop(&mut self) {
        let _ = self.stop.send(false);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inclusive_start_exclusive_end_with_overnight_union() {
        let plan = Plan {
            periods: vec!["08:00-10:00".into(), "22:00-01:00".into()],
            display: true,
        };
        for m in 0..1440 {
            assert_eq!(
                plan.scheduled(m),
                m < 60 || (480..600).contains(&m) || m >= 1320
            );
        }
        assert!(Plan::default().scheduled(100));
    }
    #[test]
    fn cancelled_transaction_never_asserts_power() {
        let p = Power::prepare(Plan::default()).unwrap();
        let status = p.status.clone();
        let initial = status.lock().unwrap().clone();
        drop(p);
        assert_eq!(*status.lock().unwrap(), initial);
    }
    #[test]
    fn rejects_ambiguous_or_invalid_times() {
        for raw in [
            "00:00-00:00",
            "01:60-03:10",
            "09:00-24:00",
            "9:30",
            "过早",
            "00:10-+2:04",
        ] {
            assert!(range(raw).is_err());
        }
    }
}
