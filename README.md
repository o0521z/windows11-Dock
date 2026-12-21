<img src="assets/icon.svg" width="64" height="64" alt="">

# Windows 11 Dock `v1.0.0`

基于 **纯 Rust + 原生 DirectComposition / Direct2D / DirectWrite / WinRT** 打造的 Windows 11 macOS 风格 Dock 栏（零 WebView、目标空载 0% CPU 与 ~15 MB 内存，架构对标 Astradock 的原生高性能路线，并严格隔离 `unsafe` Win32 边界）。

详细架构设计与实现说明见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

## 核心特性（v1.0.0 完整版）

- **三区玻璃布局与独立分块**：左侧实时 `CPU/RAM` 监控、中间 macOS 高斯物理放大应用区、右侧 **WinRT SMTC 实时歌名/歌手播控** + 滚轮 `Volume` + 本地 `Clock`，支持一键切换 **Astradock 风格独立胶囊分块（Separate Blocks）** 与 4 套主题预设。
- **原生 Windows 11 深度集成**：
  - 256×256 高清 Shell 图标提取（`IShellItemImageFactory` + `SearchPathW` 自动解析相对路径）与 Direct2D GPU 纹理缓存（`HIGH_QUALITY_CUBIC` 缩放）；
  - `SetWinEventHook` 事件驱动窗口同步 + `DwmRegisterThumbnail` 零拷贝实时窗口缩略图预览；
  - 多显示器光标自动跟随（`MultiMonitorMode::FollowCursor`）与动态 DXGI SwapChain 重建；
  - **原生 Windows 11 硬件 Acrylic 实时毛玻璃背景**（`DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW` 独立背后模糊层，图标放大依然可越出底座边缘；无需且建议关闭 TranslucentTB 等原生任务栏透明工具）；
  - **彻底替代原生任务栏**：隐藏主/副屏 `Shell_TrayWnd` + 持续防复活守卫（抑制 `Win` 键/锁屏解锁/`explorer.exe` 重启后任务栏偷偷冒出）+ `SHAppBarMessage` 最大化窗口底部工作区避让 + 独立 `dock-watchdog.exe` 崩溃必恢复守护；
  - 全屏游戏自动让位（`SHQueryUserNotificationState`）与自动隐藏底部边缘唤醒。
- **效率快捷键与日常操作**：

| 快捷键 / 操作 | 功能 |
| :--- | :--- |
| `Alt + Space` | 0ms 弹出原生快速搜索启动器（模糊搜索已打开窗口、固定应用、锁屏/设置/任务管理器/主题与分块切换） |
| `Ctrl + Alt + B` | 全局显示 / 隐藏 Dock 栏 |
| 拖入 `.exe` / `.lnk` | 直接固定到 Dock 并持久化到 `config.toml` |
| 拖拽已固定图标 | 实时水平重排并保存顺序 |
| 音量组件滚轮 / 点击 | 滚轮调节系统音量、点击静音切换 |
| 媒体组件点击 | 发送全局播放/暂停并同步 SMTC 曲目状态 |
| 右键 Dock / 图标 | 聚焦/固定/关闭窗口、切换主题、切换独立分块、自动隐藏、开机自启（`HKCU\...\Run`）、直接编辑 `config.toml` |

## 工程结构

| Crate / 目录 | 安全边界 | 职责 |
| :--- | :--- | :--- |
| `crates/dock-core` | `#![forbid(unsafe_code)]` | TOML 配置、多屏模式、BGRA 图标缓存、三区高斯物理引擎、状态机、模糊搜索核心、Widget Trait、IPC 协议 |
| `crates/dock-widgets` | `#![forbid(unsafe_code)]` | 内置小组件：`ClockWidget`、`SystemMonitorWidget`、`MediaWidget`（支持 SMTC UTF-8 安全截断）、`VolumeWidget` |
| `crates/dock-win32` | 隔离 `unsafe` 边界 | Per-Monitor V2 DPI、透明置顶穿透窗口、图标提取、`SetWinEventHook`、DWM 缩略图、WinRT SMTC 后台监控、`Alt+Space` 原生启动器、右键菜单、多屏枚举与自启 |
| `crates/dock-render` | 隔离 `unsafe` 边界 | D3D11 + Direct2D + DirectWrite + DirectComposition 玻璃底座、独立分块、动态 `resize` 与两行小组件绘制 |
| `crates/dock-watchdog` | 独立极简二进制 | 监听主进程句柄，异常退出时毫秒级恢复原生 Windows 11 任务栏 |
| `crates/dock-app` | 主程序入口 | 串联配置、Watchdog、消息循环、三区组件、快速搜索、多屏切换与原生交互 |
| `scripts/build-windows.ps1` | 构建脚本 | Windows 11 本地一键测试、编译发布并打包到 `dist/` |
| `.github/workflows/release.yml` | CI/CD | GitHub Actions 自动编译并打包 `windows11-dock-x86_64-windows.zip` |

## 下载与安装（Windows 11）

### 方式一：直接下载安装版 `.exe`（推荐）
前往 [GitHub Releases](https://github.com/QFgood/windows11-Dock/releases) 下载 **`Windows11DockSetup-1.0.0-x64.exe`** 双击安装：
- 免管理员权限（安装至 `%LOCALAPPDATA%\Programs\Windows11Dock`），支持在 Windows 设置 →「已安装的应用」中一键卸载；
- 配置文件保存在 `%APPDATA%\Windows11Dock\config.toml`，升级/重装自动保留个人配置；
- 若首次运行出现 Windows SmartScreen 蓝色提示（独立开源软件未购买代码签名证书），点击 **更多信息 → 仍要运行** 即可。

### 方式二：本地源码一键构建（便携版 + 安装版）

```powershell
.\scripts\build-windows.ps1
.\dist\dock-app.exe
```

### 跨平台单元测试与 Windows 目标校验

```bash
RUSTFLAGS="-Dwarnings" cargo test --workspace
RUSTFLAGS="-Dwarnings" cargo check --workspace --target x86_64-pc-windows-msvc
```
