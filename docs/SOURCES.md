# 源码边界与归因

这是通用实现，不导入任何仓库历史、编译输出、开发者路径、私有配置、图标包或真实样例数据。

| 输入 | 来源与处理 |
| --- | --- |
| `rolan-rs` | © sky0458，经授权纳入 Windows 版 1a45a00 及其在地后续编辑的通用 Rust 源码，保留原 workspace 的 Apache-2.0 声明。只取核心、平台接口、Windows 服务和 GPUI 层的 Rust 模块及测试；调整命名空间、事件唤醒、数据写入和安全边界，未导入历史、缓存、运行数据、预编译程序、图标包或用户配置。 |
| `keepalive-rs`、`keepalive-rs-windows` | 仅参考定时需求，独立实现为 `src/power.rs`。不沿用旧配置、模拟键鼠逻辑或单独驻留程序。 |
| [mstsc-mgr](https://github.com/sky0458/mstsc-mgr/tree/77d4fa0cfb194b605cb42ce2c65a34371b810c47) | MIT，© 2026 sky0458。`src/crypto.rs` 是 DPAPI 适配器；`src/remote.rs` 中窗口枚举改编自 `src/platform.rs`。连接名、旧库兼容及会话标题参考 [v0.3.0](https://github.com/sky0458/mstsc-mgr/tree/08bf12922627dc66fe2bd73a024e707be7a9b9ce) src/domain.rs 与 src/session_titles.rs，窗口跟踪改为本次子进程和原窗口寿命绑定。原许可全文见 [MSTSC-MIT.txt](MSTSC-MIT.txt)。不复制旧凭据刷新、自动输入、远程服务参数或 UI。 |
| [Logi+](https://github.com/sky0458/logi-/tree/61957a518039d4e03a141d389685d9c04f628ec2) | © sky0458，经项目所有者授权整合。`wheel/src` 按白名单纳入 config、device、device_notification、hid_dispatcher、logging、metrics、monitor、protocol、scheduler、worker 及实例互斥的必要片段；没有导入旧 GUI、旧登录注册、数据与发布物。宿主接管启动与托盘，重新采集回到只读。未将其声明为 MIT 或擅自授予新的开源许可。 |

- 图标由构建脚本几何生成，应用界面改用 [GPUI 0.3](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9)（Apache-2.0），不依赖网页容器、远程脚本或遥测。仅用户开启后，启动台可向网址所在站点请求图标。
- 发布边界：`ci/source_policy.py` 只允许本项目必要的源码、构建/CI 声明和文档，拒绝疑似私钥、开发者个人路径、数据库、软链接等。CI 检查不代替提交之前的人工审查。
- 协议资料：[Logitech HiRes Wheel 0x2121](https://lekensteyn.nl/files/logitech/x2121_hires_wheel.pdf)；系统防休眠：[SetThreadExecutionState](https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-setthreadexecutionstate)。第三方依赖保留各自许可；请勿将本仓库的可见性等同于所有组件均采用相同许可。

## Rolan 许可范围

仅四个 Rolan 组件（`crates/rolan-core`、`crates/rolan-platform`、`crates/rolan-platform-windows`、`crates/rolan-ui`）沿用原作者工作区声明的 Apache License 2.0。
见 [完整许可](ROLAN-Apache-2-0.txt)（[Apache 官方原文](https://www.apache.org/licenses/LICENSE-2.0.txt)）。原工作区未包含独立 NOTICE。改写了 GPUI 接口、数据和权限策略、图标获取、后台任务与服务生命周期；改编文件有相应标记。
以上声明不重新许可宿主、罗技模块或其他依赖；MSTSC 改编代码的许可见上表。
