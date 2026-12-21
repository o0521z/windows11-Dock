# Windows 11 Dock 架构设计文档

> 目标：用纯 Rust（严格隔离 `unsafe` Win32 边界）打造一款面向 Windows 11 的 macOS 风格 Dock 栏，兼具 Astradock 级别的极低资源占用（目标空载 0% CPU、~15 MB 内存）与高刷新率物理交互手感，同时为未来可选的微型 C++ Hook Helper 保留清晰 IPC 扩展口。

---

## 1. 核心设计原则

1. **按“安全边界”分层，而非按“语言”分层**
   - 所有 `unsafe` Win32 / COM / DWM / 钩子调用集中在 `dock-win32` 与 `dock-render` 两个边界 crate 中；
   - 核心业务（物理放大曲线、弹簧阻尼、布局计算、窗口状态机、配置、小组件抽象、IPC 协议）全部 100% Safe Rust，且**跨平台可测试**（在 macOS/Linux 上即可运行单元测试）。
2. **零 WebView，纯原生 GPU 合成**
   - 直接运行在 Windows 原生图形合成层：`D3D11` + `Direct2D` + `DirectWrite` + `DirectComposition`。
   - 窗口实时预览直接采用 `DwmRegisterThumbnail`（DWM 合成器零拷贝）。
3. **事件驱动 + 零空载渲染**
   - 仅当鼠标移动、动画弹簧未收敛、窗口状态变化或小组件触发重绘时才渲染帧；
   - 动画全部收敛或显示器熄屏时完全挂起渲染循环，保证空闲 CPU 为 `0%`。
4. **任务栏接管的绝对安全性（Watchdog 守护）**
   - 只要隐藏了 Windows 11 原生任务栏（`Shell_TrayWnd` / `Shell_SecondaryTrayWnd`），必须同时拉起独立极简守护进程 `dock-watchdog`；
   - `dock-watchdog` 阻塞等待主进程句柄退出（`WaitForSingleObject`），无论主进程正常退出还是异常崩溃/被强杀，都能在毫秒内还原原生任务栏，绝不让用户失去桌面导航。
5. **预留未来 C++ Hook / Helper 扩展口**
   - 通过 Windows Named Pipe（`\\.\pipe\windows11-dock-ipc`）+ JSON-Line 协议通讯；
   - 未来如果真的需要往 `explorer.exe` 注入微型 C++ Hook DLL（如深度系统托盘事件劫持），只需让该 DLL 往管道发事件，主工程保持 100% 纯 Rust、零 FFI 污染。

---

## 2. Cargo Workspace 分层结构

```text
windows11-dock/
├── Cargo.toml                 # Workspace 根配置（含 release LTO/strip 体积优化）
├── config.example.toml        # 默认配置模板
├── docs/
│   └── ARCHITECTURE.md        # 本文档
└── crates/
    ├── dock-core/             # [100% Safe Rust | 跨平台]
    │   ├── config.rs          # TOML 配置模型、主题参数、固定应用与三区布局定义
    │   ├── physics.rs         # macOS 高斯/余弦放大曲线 + 临界阻尼弹簧 + 弹跳动画 + 布局求解
    │   ├── state.rs           # Dock 状态机（可见/自动隐藏/全屏避让、悬停、拖拽重排、应用合并）
    │   ├── widget.rs          # Widget Trait 与生命周期/渲染原语抽象
    │   └── ipc.rs             # Watchdog 与可选外部 Helper 的 IPC 消息协议
    ├── dock-widgets/          # [100% Safe Rust | 跨平台]
    │   └── ...                # 内置小组件（时钟、分割线、系统状态等，基于 dock-core::Widget）
    ├── dock-win32/            # [隔离 unsafe 边界 | Win32/WinRT]
    │   ├── taskbar.rs         # 隐藏/恢复 Shell_TrayWnd & Shell_SecondaryTrayWnd
    │   ├── window.rs          # 无边框置顶无焦点透明窗口 + DWM Acrylic/圆角 + Per-Monitor DPI
    │   ├── tracker.rs         # EnumWindows + SetWinEventHook + DWMWA_CLOAKED 过滤
    │   └── fullscreen.rs      # 全屏应用/游戏自动避让检测（排除 Win+R 等系统弹窗误判）
    ├── dock-render/           # [隔离 unsafe 边界 | DirectComposition + D2D1]
    │   └── ...                # D3D11 + Direct2D + DirectComposition 合成器与圆角玻璃胶囊渲染
    ├── dock-watchdog/         # [独立微型可执行文件]
    │   └── main.rs            # 监听主进程句柄退出，兜底恢复原生任务栏
    └── dock-app/              # [主程序入口]
        └── main.rs            # 加载配置、拉起 Watchdog、驱动 Win32 消息循环 + 动画/渲染调度
```

### 模块依赖拓扑

```mermaid
flowchart TD
    app["dock-app (主程序)"] --> core["dock-core (Safe 核心)"]
    app --> widgets["dock-widgets (Safe 小组件)"]
    app --> win32["dock-win32 (Win32 边界)"]
    app --> render["dock-render (DComp/D2D 渲染)"]
    widgets --> core
    win32 --> core
    render --> core
    app -. "拉起并传 PID" .-> watchdog["dock-watchdog (独立守护进程)"]
    helper["可选外部 C++ Hook Helper"] -. "Named Pipe IPC" .-> app
```

---

## 3. 核心子系统技术细节

### 3.1 物理放大与布局引擎（`dock-core::physics`）
- **放大曲线**：给定鼠标水平位置 $x_m$ 与第 $i$ 个图标中心 $x_i$，采用平滑余弦/高斯衰减函数：
  $$s_i = 1 + (s_{\max} - 1) \cdot \exp\left(-\frac{(x_m - x_i)^2}{2\sigma^2}\right)$$
- **弹簧平滑**：每个图标维护独立的 `Spring1D`（位置、缩放、弹跳偏移），保证鼠标快速划过、离开 Dock 或拖拽重排时没有突兀跳变。
- **收敛检测**：当所有弹簧的 `|value - target| < ε && |velocity| < ε` 时标记为 `is_settled() == true`，通知主循环停止申请下一帧，CPU 回落至 `0%`。

### 3.2 原生渲染管线（`dock-render`）
- **窗口样式**：`WS_POPUP` + `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`
  - `WS_EX_NOACTIVATE` 防止点击 Dock 抢夺资源管理器/当前应用的输入焦点；
  - `WS_EX_NOREDIRECTIONBITMAP` 启用 DirectComposition 纯透明透明通道合成，彻底避免传统 `UpdateLayeredWindow` 的 CPU 拷贝瓶颈。
- **交换链与视觉树**：
  - `D3D11CreateDevice`（开启 `D3D11_CREATE_DEVICE_BGRA_SUPPORT`）
  - `IDXGIFactory2::CreateSwapChainForComposition`（`DXGI_ALPHA_MODE_PREMULTIPLIED`）
  - `ID2D1DeviceContext` 绑定 DXGI BackBuffer，配合 `IDCompositionVisual` + `IDCompositionTarget::Commit()` 提交。
- **动态放大溢出区域**：Dock 窗口高度预留最大放大倍率的上方透明透明缓冲区，通过 `WM_NCHITTEST` 对空白透明区返回 `HTTRANSPARENT`（或底层透明区域穿透），让图标放大时自然“浮出”玻璃底座，同时不遮挡下方窗口点击。

### 3.3 原生任务栏接管与恢复（`dock-win32::taskbar` + `dock-watchdog`）
- 启动时，若 `hide_native_taskbar = true`：
  1. `dock-app` 先拉起 `dock-watchdog --pid <current_pid>`；
  2. `dock-app` 隐藏主屏 `Shell_TrayWnd` 及副屏 `Shell_SecondaryTrayWnd`；
  3. 正常退出时，`dock-app` 自己恢复任务栏；
  4. 异常崩溃 / 任务管理器强杀时，`dock-watchdog` 的 `WaitForSingleObject(parent_handle, INFINITE)` 立即返回，第一时间执行恢复并退出。

---

## 4. 渐进式开发里程碑

- **M1（当前已搭建架构与核心雏形）**：
  - [x] Cargo Workspace 分层与安全边界隔离
  - [x] `dock-core` 配置、macOS 物理放大/弹簧引擎、Dock 状态机、Widget trait、IPC 协议 + 单元测试
  - [x] `dock-win32` 任务栏隐藏/恢复、窗口创建与毛玻璃属性、窗口枚举与全屏检测骨架
  - [x] `dock-render` DirectComposition + Direct2D 渲染管线初始化与玻璃底座绘制骨架
  - [x] `dock-watchdog` 独立守护进程与 `dock-app` 主循环集成
- **M2（已完成源码与云端双目标编译验收，待 Windows 11 真机联调）**：
  - [x] 高清 Shell 图标提取（`IShellItemImageFactory` 256×256 + BGRA 预乘 `IconCache` + Direct2D GPU 纹理缓存）
  - [x] `SetWinEventHook` 实时事件驱动窗口追踪（替换轮询）
  - [x] 悬停窗口 DWM 实时缩略图预览（`DwmRegisterThumbnail` 零拷贝弹窗）
  - [x] 拖拽重排与配置持久化、原生右键菜单、DirectWrite 时钟与悬浮提示渲染
  - [ ] Windows 11 真机联调（UWP AppxManifest 专项适配、多显示器独立副屏 Dock、边缘触发自动隐藏）
- **M3（已完成日常可用版与 Codex Cloud 双目标严检）**：
  - [x] 左/中/右三区布局 + Astradock 风格独立胶囊分块（`separate_blocks`）与一体模式切换
  - [x] 高频原生小组件：本地时钟（`GetLocalTime`）、CPU/RAM 实时监控（`GetSystemTimes` + `GlobalMemoryStatusEx`）、媒体播控（`VK_MEDIA_PLAY_PAUSE`）、滚轮音量调节（`WM_MOUSEWHEEL` + `VK_VOLUME_*`）
  - [x] 开箱即用交互：拖入 `.exe`/`.lnk` 固定（`WM_DROPFILES`）、底部边缘自动隐藏唤醒、`Ctrl+Alt+B` 全局显隐热键、右键全套配置与开机自启（`HKCU\...\Run`）
  - [x] `dock-core::search` 模糊快速搜索核心（应用/窗口/系统指令）
  - [x] Windows 11 本地一键构建脚本（`scripts/build-windows.ps1`）与 GitHub Actions 自动打包（`.github/workflows/release.yml`）
- **M4（v1.0.0 最终版 — 已完成全部功能与云端双目标严检）**：
  - [x] 原生 `Alt+Space` 悬浮快速搜索启动器（`dock-win32::launcher`，预创建隐藏窗口 0ms 唤出，直连 `dock-core::search` 模糊搜索应用/窗口/系统指令如 `LockWorkStation`）
  - [x] WinRT SMTC 实时媒体元数据（`dock-win32::media` 独立 MTA 后台线程零阻塞读取当前歌名、歌手与播放状态）
  - [x] 多显示器自动跟随（`MultiMonitorMode::FollowCursor` + `DockWindowHandle::move_to_monitor` + `DCompRenderer::resize` 动态 DXGI 交换链重建）
  - [x] 相对路径可执行文件图标解析（`SearchPathW` 自动定位 `wt.exe` / `msedge.exe` 等系统与 Store 应用）
  - [x] Windows 11 原生硬件 Acrylic 实时毛玻璃层（`dock-win32::backdrop` 双层合成，`DWMSBT_TRANSIENTWINDOW` + `DwmExtendFrameIntoClientArea`）、原生任务栏防复活守卫（`TaskbarGuard::ensure_hidden`）与 `SHAppBarMessage` 最大化窗口底部工作区避让（`dock-win32::appbar`）
  - [x] 预留 `\\.\pipe\windows11-dock-ipc` 命名管道协议，可按需热插拔外部微型 C++ Hook DLL
