# 牛马工作台桌面版

工作台提供富文本待办、桌面提醒、应用入口和本地备份。左栏新增或右键删除待办，右栏可编辑标题、截止时间、提醒时间和正文。原型中已有的数据可在设置中导出 JSON，再用桌面版的「从文件恢复」迁移。

在「笔记」中选中要跟进的文字，再点击「选区转待办」。待办名称默认为「笔记名称（待办）」，可在创建时修改。选区作为待办正文。可以用「关联待办」在同一篇笔记生成的待办之间切换。笔记和关联随工作台备份一起保存。笔记支持富文本表格及在指定位置插入行列。笔记和待办均可通过色板设置文字颜色。

## 下载安装

当前发布版本为 `v0.9.0`，基于 Tauri 2，安装后显示为「牛马工作台预览」。[查看发布说明](https://github.com/jingu-chu/niu-todo/releases/tag/v0.9.0)

| 平台 | 安装包 | 安装方式 |
| --- | --- | --- |
| Windows x64 | [下载 EXE](https://github.com/jingu-chu/niu-todo/releases/download/v0.9.0/Niuma-Workbench-Setup-0.9.0-x64.exe) | 运行安装程序 |
| Intel Mac（x86_64） | [下载 DMG](https://github.com/jingu-chu/niu-todo/releases/download/v0.9.0/Niuma-Workbench-0.9.0-mac-x64.dmg) | 打开 DMG，将「牛马工作台预览」拖入「应用程序」 |

Mac 安装包未签名、未通过 Apple 公证。

## 界面预览

### 待办与富文本编辑

![待办列表、时间设置和富文本编辑器](docs/screenshots/tasks.png)

### 应用入口

![居中搜索和圆形应用 Logo](docs/screenshots/apps.png)

### 小憩一下

![五乘五数字合并游戏](docs/screenshots/break.png)

## Electron 版技术方案

- **Electron** 管理窗口和后台运行。关闭主窗口后，Windows 通知区域或 macOS 菜单栏中的工作台继续运行，负责提醒和定时备份。彻底退出后，可在下次启动补处理到期提醒和最近一个错过的备份时段。
- **SQLite** 通过 Electron 主进程的 Node.js 内置 `node:sqlite` 访问。无需独立数据库服务，也无需为三个架构另外编译 SQLite 扩展。当前工作数据、备份计划和最近五份快照由 SQLite 持久化。
- **数据文件** 沿用旧版目录，升级后可直接读取原有数据。Windows 为 `%APPDATA%\AIT Workbench\workbench.sqlite`，macOS 为 `~/Library/Application Support/AIT Workbench/workbench.sqlite`。换电脑时使用 JSON 导出和恢复。
- **应用入口** 通过系统默认浏览器打开 HTTP 或 HTTPS 地址。界面使用受限的 Electron IPC 访问数据库和本地文件对话框。

## Electron 版启动与打包

安装 Node.js 24 和 npm 后，在项目目录运行：

```sh
npm ci
npm start
```

| 目标 | 构建命令 | 产物 |
| --- | --- | --- |
| Windows x64 | `npm run dist:win` | 每用户安装的 NSIS EXE |
| macOS Apple Silicon | `npm run dist:mac:arm64` | 带 `arm64` 后缀的 DMG 和 ZIP |
| macOS Intel | `npm run dist:mac:x64` | 带 `x64` 后缀的 DMG 和 ZIP |
| macOS 两种架构 | `npm run dist:mac` | 分别生成两个架构的 DMG 和 ZIP |

输出目录为 `dist/`。在 macOS 构建机上运行 Mac 打包命令。正式对外分发时应使用组织的 Developer ID Application 证书，并向 Apple 提交公证。签名配置通过构建环境传入，仓库中无需保存证书或账号凭据。

## Tauri 轻量版

预览版复用同一页面，使用 Tauri 2、系统 WebView 和本地 SQLite。安装名称为「牛马工作台预览」，数据库位于系统应用数据目录下的 `local.ait.workbench.preview`。需要试用现有记录时，从 Electron 版「设置」导出 JSON，再从预览版「设置」恢复。预览版恢复会替换预览版当前的待办、笔记和应用入口。

Windows 构建机需要 Node.js、Rust MSVC 工具链、Visual C++ Build Tools 和 Windows SDK。以下命令从仓库根目录生成 Windows x64 安装包。安装时会复用本机 WebView2，缺失时下载安装程序。

```powershell
npm exec --yes --package @tauri-apps/cli@2.13.0 -- tauri build --target x86_64-pc-windows-msvc
```

在装有 Xcode Command Line Tools 的 Mac 构建机上，可分别构建 Apple Silicon 和 Intel 安装包。

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm exec --yes --package @tauri-apps/cli@2.13.0 -- tauri build --target aarch64-apple-darwin
npm exec --yes --package @tauri-apps/cli@2.13.0 -- tauri build --target x86_64-apple-darwin
```

安装包输出到 `src-tauri/target/<target>/release/bundle/`。

参考 [Electron 托盘 API](https://www.electronjs.org/docs/latest/api/tray)、[Node.js SQLite API](https://nodejs.org/api/sqlite.html)、[electron-builder macOS 构建](https://www.electron.build/v26/docs/mac/)和 [macOS 公证](https://www.electron.build/docs/features/code-signing/notarization/)。
