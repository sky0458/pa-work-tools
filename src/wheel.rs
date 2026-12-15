use anyhow::{anyhow, bail, ensure, Context, Result};
use pa_wheel::{
    config::Config,
    device::Candidate,
    instance::Instance,
    worker::{Command, Event, Worker},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{mpsc::Sender, Arc, Mutex},
    thread,
};

#[derive(Default)]
struct State {
    generation: u64,
    devices: Vec<Candidate>,
    config: Option<Config>,
    summary: Value,
    message: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tuning {
    dry_run: bool,
    auto_repair_enabled: bool,
    force_on_reconnect: bool,
    resolution: String,
    poll_ms: u64,
    offline_poll_ms: u64,
    timeout_ms: u64,
    settle_ms: u64,
    detection_mode: String,
    usb_event_enabled: bool,
    hidpp_event_enabled: bool,
    fast_retry_budget_ms: u64,
    event_probe_timeout_ms: u64,
}

impl Tuning {
    fn into_config(self, mut c: Config) -> Result<Config> {
        c.dry_run = self.dry_run;
        c.auto_repair_enabled = self.auto_repair_enabled;
        c.force_on_reconnect = self.force_on_reconnect;
        c.resolution = self.resolution;
        c.poll_ms = self.poll_ms;
        c.offline_poll_ms = self.offline_poll_ms;
        c.timeout_ms = self.timeout_ms;
        c.settle_ms = self.settle_ms;
        c.detection_mode = self.detection_mode;
        c.usb_event_enabled = self.usb_event_enabled;
        c.hidpp_event_enabled = self.hidpp_event_enabled;
        c.fast_retry_budget_ms = self.fast_retry_budget_ms;
        c.event_probe_timeout_ms = self.event_probe_timeout_ms;
        c.log_enabled = false;
        c.validate().map_err(|e| anyhow!(e))?;
        Ok(c)
    }
}

pub struct Wheel {
    tx: Sender<Command>,
    state: Arc<Mutex<State>>,
}
impl Wheel {
    pub fn activate(&self) {
        let _ = self.tx.send(Command::Activate);
    }
    pub fn start(root: &Path) -> Result<Self> {
        let wheel = Self::prepare(root)?;
        wheel.activate();
        Ok(wheel)
    }
    pub fn prepare(root: &Path) -> Result<Self> {
        let instance = Instance::acquire()
            .map_err(|e| anyhow!(e))?
            .context("Logi+ 正在使用接收器，请先退出原工具再重试")?;
        std::fs::create_dir_all(root)?;
        let mut worker =
            Worker::prepare(root.join("logi.toml"), false, false).map_err(|e| anyhow!(e))?;
        let tx = worker.tx.clone();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        // Continuously consume the engine channel even when every window is closed.
        // Keep the legacy mutex until the last physical operation has actually stopped.
        thread::Builder::new()
            .name("desk-wheel-bridge".into())
            .spawn(move || {
                while let Ok(event) = worker.rx.recv() {
                    let mut s = shared.lock().unwrap_or_else(|e| e.into_inner());
                    match event {
                        Event::State(v) => {
                            s.message = v.message;
                            s.summary = json!({"phase":format!("{:?}",v.monitor.phase),
                            "current":v.monitor.current,"repairs":v.monitor.successes,
                            "errors":v.monitor.failed_writes,"detection":v.detection});
                        }
                        Event::Settings(c, _) => {
                            s.config = Some(*c);
                        }
                        Event::Devices(list) => {
                            s.devices = list;
                            s.generation += 1;
                        }
                        Event::Message(msg) | Event::Notice(msg) => s.message = msg,
                        Event::Stopped => break,
                    }
                    drop(s);crate::status_changed();
                }
                worker.stop();
                drop(instance);
            })?;
        Ok(Self { tx, state })
    }

    pub fn view(&self) -> Value {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut config = s.config.clone();
        if let Some(c) = &mut config {
            c.receiver_serial = None;
        }
        json!({"generation":s.generation, "devices":s.devices.iter().map(Candidate::label).collect::<Vec<_>>(),
            "config":config,"summary":s.summary,"message":s.message})
    }

    pub fn send(&self, action: &str, data: Value) -> Result<()> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let bound = || s.config.clone().context("请先采集正常的滚轮状态");
        let op = match action {
            "scan" => Command::Scan,
            "capture" => {
                ensure!(
                    data["generation"].as_u64() == Some(s.generation),
                    "列表已变化，请重选"
                );
                let i = data["index"].as_u64().context("请先选择设备")? as usize;
                Command::Capture(s.devices.get(i).context("设备已变化")?.clone())
            }
            "recapture" => {
                bound()?;
                Command::Recapture
            }
            "save" => {
                let tuning: Tuning = serde_json::from_value(data)?;
                Command::Save(Box::new(tuning.into_config(bound()?)?))
            }
            "pause" => {
                bound()?;
                Command::Pause
            }
            "fix" => {
                bound()?;
                Command::Fix
            }
            _ => bail!("不支持的滚轮操作"),
        };
        self.tx
            .send(op)
            .map_err(|_| anyhow!("滚轮服务已停止，请重新启用"))
    }
}
impl Drop for Wheel {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Stop);
    }
}
