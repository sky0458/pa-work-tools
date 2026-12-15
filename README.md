# PA Work Tools · Windows x64

一个原生桌面工作台，整合 Rolan 启动台、MSTSC 会话切换、Logi+ 滚轮恢复和 Windows 电源管理。应用界面使用 [GPUI](https://github.com/zed-industries/gpui/tree/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9)；托盘、快捷键、系统文件对话框和窗口合成走 Windows。**不需要 Tauri、WebView2 或 Node**。

**目标系统：Windows 10 1809 / build 17763 及以上，x64。** 不提供其他架构或 macOS 软件包。较新 Windows runner 只能证明其自身环境；1809 真机、混合 DPI、真实输入和鼠标回连等专项须按[验收表](docs/PRODUCT.md)单独验证。请勿把候选包当成签名发行版。

## 使用

1. 从对应提交的 Desktop Actions 下载 `PA-Work-Tools-Windows-x64-<SHA>`，解压到固定目录。先用 `Get-FileHash .\pa-work-tools.exe -Algorithm SHA256` 对照 SHA256SUMS，再以普通用户运行。不要并行运行旧版工具。
2. 首次仅启用启动台，不创建登录项。主窗用于整理项目、批量操作和管理设置；按 **Alt+Space** 召唤面板后直接键入或拖入项目。若系统或其他工具占用了组合键，从托盘打开设置，改为例如 Ctrl+Alt+Space。
3. 在「设置」逐个启用模块，再决定哪些模块需要登录自启。所有模块共用**一个**当前用户登录项。选择「进入完整工作台」才加载只设为手动启动的模块。托盘正常时，关闭主窗是隐藏，退出用托盘菜单。
4. 启用「远程会话」后，悬停蓝色 RDP 球切换会话；在页面中拖动不透明度滑块，按「确定」。登录凭据由 Windows 自己处理。罗技功能仅适用于支持的 HID++ 设备，先在正常滚轮状态下采集，保持只读演练，核对目标后再明确允许恢复写入。「保持唤醒」只提交电源请求，不模拟输入或解除锁屏。
5. 默认扁平。可选玻璃是 Windows 合成材质，**不是 Apple 原生 Liquid Glass**；22621 之前、关闭系统透明效果或高对比环境回退扁平。玻璃、启动台背景不透明度、MSTSC 内容不透明度分别保存。

## 数据与升级

- 工作台使用 `%LOCALAPPDATA%\io.github.sky0458.pa-work-tools\gpui-v2`；启动台另存于其下的 `Launcher`。在可写程序目录创建 `portable.flag` 仅改变启动台数据根，不移动 DPAPI 加密连接资料。备份、路径、脚本等仍可能包含私人信息，不要提交到仓库。
- 先退出旧版，从「设置 → 迁移与还原」按来源预览，确认后才写到新目录。旧配置不删除。不可解密的连接库不要覆盖；使用原 Windows 帐号导出。迁移不代替备份，不自动执行导入的命令。
- 网址图标下载须显式开启；只直连目标站点，不经图标聚合服务。隐私锁仅限制界面，不为磁盘数据提供加密。启动台数据、连接资料、设备采集结果、实际端点及日志均不属于公开源码。
- 回退前先关闭新版本登录自启并从托盘退出，再打开原版本，避免两套程序竞争快捷键或同一设备。

## 构建与验收

仅 GitHub Actions Windows x64 MSVC，锁定 Rust 1.100.0、GPUI revision 和 Cargo.lock。流水线检查源码边界、实际依赖图、release 工作区测试、PE 导入及原生窗口生命周期，并从最终软件包实际启动 `--check-package`（隔离临时数据）。`qualification-*` 是诊断记录而非安装包。

[交互与实机验收](docs/PRODUCT.md) · [来源与许可](docs/SOURCES.md)
