# 轻幕 FeatherWall

<p align="center">
  <strong>纯 Rust 原生 Windows 动态壁纸引擎 · ~1 MB 单文件 · 极低占用 · Windows AppContainer 媒体沙盒</strong>
</p>

<p align="center">
  <img alt="Version" src="https://img.shields.io/badge/version-v0.8.3-2563EB?style=flat-square" />
  <img alt="Platform" src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-0F172A?style=flat-square" />
  <img alt="Language" src="https://img.shields.io/badge/Rust-Pure%20Native-DEA584?style=flat-square" />
  <img alt="Size" src="https://img.shields.io/badge/size-~1%20MB%20Single%20EXE-059669?style=flat-square" />
  <img alt="License" src="https://img.shields.io/badge/license-MIT-64748B?style=flat-square" />
</p>

**轻幕 FeatherWall** 是一款完全使用 **Rust** 与 Windows 原生图形 API（Direct2D / DirectWrite / DirectComposition / Direct3D 11 / Media Foundation）构建的轻量级动态壁纸引擎。零 Electron / Web 框架冗余，绿色单文件即开即用，可直接读取本机已下载的 Steam 创意工坊（AppID `431960`）壁纸或导入本地图片与视频，**绝不启动、关闭或修改原版 Wallpaper Engine**。

![功能总览](docs/images/preview_features_bento.png)

---

## 核心特性

| 维度 | 说明 |
|---|---|
| **极致轻量** | 纯 Rust 编译单文件 `FeatherWall.exe`（仅 ~1.0 MB），免安装；后台平均 CPU 约 `0.01%`，收至托盘自动释放界面 GPU 设备（工作集可低至 `3.66 MB`）。 |
| **四大独立引擎** | **硬件零拷贝视频**（Media Foundation + D3D11 + 多后端自动回退）、**2D 多图层场景**（纯 Rust 解析 `scene.pkg` / `.tex` / `MDLV23` 静态网格重建、精灵动画、水波/微动/光束、X-Ray 透视）、**Edge WebView2 网页壁纸**（本地 `127.0.0.1` 只读回环与 `206` 流媒体）、**高清静态照片**（Per-Monitor V2 DPI 物理像素无黑边写入）。 |
| **Windows AppContainer 媒体沙盒（v0.8.1+）** | 默认保护新下载及更新的创意工坊资源：基于基线增量识别，先调用 **Microsoft Defender** 定点扫描，通过后在**独立 SID 零能力 AppContainer 进程**内隔离预览、解码与播放（只读授权选定媒体、阻断网络与子进程、Job 768 MiB 内存上限、退出自动回收 ACL）。升级前已有的本地与工坊壁纸零干扰。 |
| **双布局 & 四主题五强调色** | 内置 **极简画廊**（悬浮底栏 + 抽屉详情）与 **三栏工作台** 一键切换；提供 4 套 WCAG AA ≥ 4.5:1 精调主题（`午夜石墨` / `云瓷白` / `暖纸白` / `深海蓝`）与 5 种强调色，支持 Win11 Mica 材质与 DirectComposition 丝滑动效。 |
| **智能节能与独立音频** | 自动识别全屏游戏/遮挡窗口（过滤 `DWMWA_CLOAKED` 隐身窗）静默休眠；支持独立壁纸音量与静音（不修改系统音量）、`15 / 24 / 30 / 60 FPS` 帧率上限、铺满/适应/拉伸三种填充方式。 |

<p align="center">
  <img src="docs/images/preview_workbench_dark.png" width="49%" alt="双布局与四套主题" />
  <img src="docs/images/preview_sandbox.png" width="49%" alt="Windows AppContainer 媒体沙盒" />
</p>

### v0.8.3 更新
- **智能休眠修复**：改用 Z 序扫描准确识别全屏及最大化背景遮挡（保留 Win+D 显示桌面与桌面图标层级），被遮挡时及时休眠降低占用。
- **纯矢量与自定义应用图标**：UI 图标改用原生 Direct2D 矢量绘制（不再依赖 `Segoe Fluent Icons`），并为窗口标题栏、任务栏、Alt+Tab 与托盘提供高分辨率自定义应用图标。
- **2D 场景解析与渲染增强**：修复多页 `.tex` 图集、`DXT3 (BC2)` 解码、共享资源路径归一化、包装属性、`solidlayer`/`godrays`/`RoundedMask` 及混合模式等 D3D11/CPU 一致性问题。
- **偏好设置滚动修复**：修正最大滚动距离漏算顶部标题高度与底部留白的问题，完整滚至「自定义来源」与最后一条目录行，并修正滚动条滑块比例。

---

## 快速上手

1. 前往本仓库右侧 [**Releases**](../../releases/tag/v0.8.3) 下载最新单文件 `FeatherWall-v0.8.3-win64.exe`（建议同时核对 `SHA256SUMS.txt`）。
2. 双击直接运行，无需安装 Rust 或其他运行库。
3. 轻幕会自动扫描本机已安装的 Steam 创意工坊壁纸，也可直接**拖入**本地图片、视频或文件夹。
4. 点击卡片选中，点击「应用壁纸」即可生效；点击缩略图放大预览（`Esc` 返回），在设置中可自由切换「极简画廊 / 三栏工作台」、主题外观与隔离库路径。

> **提示**：若同时运行原版 Wallpaper Engine，桌面图层可能互相遮挡；遇到冲突提示时，从原版托盘退出原版后即可正常显示。配置与收藏保存在 `%LOCALAPPDATA%\FeatherWall`。

---

## Windows AppContainer 媒体沙盒说明

- 首次运行 `0.8.1+`（含 `0.8.3`）时会记录当前已有工坊基线（`workshop-baseline-v2.json`），原有本地媒体、工坊壁纸及旧网页壁纸保持原方式运行，**不整库扫描或重复复制**。
- 后续在 Steam 中新订阅或更新的工坊项目自动进入隔离流程：按需创建安全快照（拒绝可执行文件、重解析点与非法路径）→ 调用 `MpCmdRun -Scan -ScanType 3` 进行 Microsoft Defender 定点查杀 → 通过后由独立 AppContainer 沙盒进程渲染播放。
- 隔离库默认位于 `%LOCALAPPDATA%\FeatherWall\WorkshopIsolation`（支持在偏好设置中更改目录），总容量上限 4 GiB，并自动预留目标磁盘至少 1 GiB 空间。
- 沙盒可显著降低恶意媒体解析漏洞风险，但仍建议仅订阅可信来源资源。

---

## 能力与边界

- **视频**：依赖系统 Media Foundation（及 Direct3D 11 / MFPlay / DirectShow 回退）；HEVC / AV1 等编码需系统安装对应视频扩展。
- **2D 场景**：独立支持常见 `scene.pkg` 多图层合成、`.tex`（DXT1/DXT5/LZ4/PNG/JPEG）、精灵帧动画、`MDLV23` 静态网格重建、X-Ray 与常见微动特效；不包含原版专有 3D 实时骨骼/粒子脚本引擎。
- **网页壁纸**：依赖 Windows 自带 Edge WebView2 运行时；开启工坊隔离时默认拦截新增/更新网页脚本。

---

## 从源码构建

需要 Windows 10 / 11 x64 与最新稳定版 Rust 工具链（`rustup`）：

```powershell
# 运行测试并构建单文件 Release EXE
.\build.ps1
```

或直接使用 Cargo：

```powershell
cargo test --release --locked
cargo build --release --locked
# 产物位于 target\release\featherwall.exe
```

---

## 第三方许可

第三方依赖与许可信息见 [THIRD-PARTY.txt](THIRD-PARTY.txt)。本项目基于 [MIT License](LICENSE) 开源。
