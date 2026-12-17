<p align="center">
  <img src="assets/icons/icon.png" width="84" height="84" alt="Breso 图标" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>纯 Rust 原生 GPU 桌面工作区，专为多 CLI 编程 Agent 并行协作打造 —— 零 Electron、零遥测。</strong><br/>
  并排运行 <code>Claude Code</code>、<code>Codex</code>、<code>Gemini CLI</code>、<code>Antigravity (agy)</code>、<code>OpenCode</code>、<code>Aider</code>、自定义 CLI 与原生 Shell —— 基于 <strong>GPUI</strong> + <strong>alacritty_terminal</strong> 原生渲染。
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <a href="https://github.com/fulcrel/breso/actions/workflows/ci.yml"><img src="https://github.com/fulcrel/breso/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/fulcrel/breso/releases"><img src="https://img.shields.io/github/v/release/fulcrel/breso?include_prereleases&label=release" alt="GitHub Release" /></a>
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%2010%2F11%20%7C%20Linux-38bdf8.svg" alt="macOS, Windows, Linux" />
  <img src="https://img.shields.io/badge/telemetry-zero-4ade80.svg" alt="Zero Telemetry" />
</p>

<p align="center">
  <a href="./README.md">English</a> ·
  <strong>简体中文</strong> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#为什么选择-breso">方案对比</a> ·
  <a href="#im-机器人手机远程操控">手机远程操控</a> ·
  <a href="SECURITY.md">安全与零遥测审计</a>
</p>

<p align="center">
  <img src="assets/screenshot.png" alt="Breso — 面向多 CLI 编程 Agent 的纯 Rust 原生 GPU 桌面工作区" width="100%" />
</p>

---

## 为什么选择 Breso？

当你同时在 5–10 个仓库里跑多个 CLI 编程 Agent 时，普通终端标签页会迅速失控：分不清哪个 Agent 正在执行、哪个卡在审批等待输入、每个标签在哪个 Git 分支或哪台 SSH 机器上，本机代理（Clash / VPN）也经常与子 Shell 环境变量脱节。而基于 Electron / WebView 的重型 Agent IDE 体积大、中文输入法候选框容易错位，甚至强制绑定云账号或遥测上报。

**Breso** 是一个单进程、纯 Rust 原生 GPU 渲染的桌面工作区，专为高密度多 Agent 并行工作而设计：

| 核心能力 | Breso | 传统终端（`iTerm2` / `WT` / `tmux`） | Electron / WebView Agent IDE |
|---|---|---|---|
| **运行时与空闲开销** | 纯 Rust + GPUI（`Metal` / `DX11` / `Vulkan`），**空闲 0 Hz CPU** | 原生 | Electron / Chromium / WebView |
| **多仓库 Agent 态势感知** | 内置状态点、Mission Control 全局视图、待审批队列、`变更/链接/文件` 抽屉 | 依赖手工标签或 tmux 脚本 | 内置（资源占用较重） |
| **远程 SSH 主机** | 零服务端原生 SSH 项目（`~/.ssh/config`、系统钥匙串密码、可选 `tmux`） | 手工开 SSH 标签 | 往往需在远端安装守护进程 |
| **手机远程操控** | 纯出站 IM 机器人（**Telegram / 飞书·Lark / Discord / 通用 Webhook**），零公网端口、自带原生推送与语音 | 需自行搭中继工具 | 依赖云账号或不支持 |
| **会话级代理热切换** | 内置本地 HTTP/CONNECT + SOCKS5 路由（无需重启会话） | 改环境变量后需重启 | 全局切换或无内置路由 |
| **中文 IME 与 Shell 配置** | 原生系统输入法精准定位、不侵入修改 `.zshrc` | 原生 | 偶发输入法卡顿或改写配置 |
| **遥测与云账号** | **严格零遥测、免账号** | 零遥测 | 多为默认上报或强绑账号 |

---

## 快速开始

### 方式一：直接下载预编译安装包（macOS & Windows）

1. 前往 **[GitHub Releases](https://github.com/fulcrel/breso/releases)** 下载对应平台产物：
   - **macOS（Apple Silicon / Intel）**：下载 `Breso_<version>_aarch64.dmg` 或 `Breso_<version>_x86_64.dmg`，拖入 `/Applications`。
   - **Windows 10 / 11（x64 绿色版）**：下载 `Breso_<version>_x86_64_windows.zip`，解压后直接运行 `Breso.exe`。
2. **未签名构建首次启动说明**：
   - **macOS**：首次打开如遇 Gatekeeper 提示，执行一次去隔离属性命令即可：
     ```bash
     xattr -cr /Applications/Breso.app
     ```
   - **Windows**：如遇 SmartScreen 提示，点击 **更多信息 → 仍要运行**（或按下方源码方式本地构建）。

### 方式二：从源码编译运行（Rust 1.88+，无需 Node.js）

```bash
git clone https://github.com/fulcrel/breso.git
cd breso
cargo run --release
```

本地打包桌面安装包：

```bash
# 打包 macOS Breso.app 与 DMG
bash scripts/bundle_macos.sh
```

```powershell
# 打包 Windows 绿色版 ZIP
.\scripts\bundle_windows.ps1
```

---

## 核心特性

### 1. 原生 GPU 终端与多 Agent Mission Control
- **纯 Rust 零 WebView（`GPUI` + `alacritty_terminal`）**：PTY 字节流直达 `alacritty_terminal`，通过 **Metal**（macOS）、**DirectX 11**（Windows）或 **Vulkan**（Linux）渲染，静止时 **0 Hz CPU 占用**。
- **Mission Control 全局网格 & 待处理收件箱**：在专注终端、多任务全景网格与 **Waiting 收件箱**（`⌘⇧A` / `Ctrl+Shift+A`）之间一键切换，绝不漏掉任何一个等待确认的后台 Agent。
- **严格的按目录恢复历史会话**：精准按当前工作目录匹配 `Claude Code`、`Codex`、`Gemini CLI`、`Antigravity (agy)`、`OpenCode` 的历史会话，彻底杜绝跨仓库串目录。
- **极客终端细节**：原生中文 IME 候选框跟随、macOS 自动同步 **Match iTerm2** 配色与字体、4 套桌面皮肤 + 8 套终端主题、回滚搜索（`⌘F`）、`⌘+点击` / `Ctrl+点击` 直开终端链接与含空格/中文的本地文件路径、`Shift+Enter` 软换行，以及 **English / 简体中文** 实时界面切换。

### 2. 零公网端口 IM 机器人手机远程操控
<a id="im-机器人手机远程操控"></a>
- **4 大平台纯出站直连（零隧道、零服务器、零公网端口）**：在 **设置 → 手机远程** 中直接接入 **Telegram**、**飞书 / Lark（出站长连接 WS）**、**Discord** 或 **通用 Webhook**（自动适配企微/钉钉/飞书群机器人与自定义 JSON）。所有连接均由桌面端主动出站建立，彻底告别公网隧道限流与断连。
- **锁屏原生推送 & 交互式卡片审批**：当任意 Agent 等待审批（`Attention`）时，Breso 直接从 `alacritty_terminal` 提取干净的渲染帧（自动过滤原始 TUI 动画/光标噪声）推送到手机 —— Telegram / Discord 自带快捷按钮，飞书自动发送原生 **交互式卡片（Interactive Card）**。
- **全能远程指令 + 原生语音输入**：发送一次 6 位 `/pair <配对码>` 完成安全绑定，即可直接用手机原生语音转文字或以下指令远程指挥桌面 Agent：
  - `/list` 与 `/use <序号>` — 查看全部本地/SSH 任务并切换当前会话
  - `/projects` 与 `/new <项目> [agent] [指令]` — 远程新建并启动编码任务
  - `/tail [行数]` 与 `/diff` — 查看干净输出快照或工作区 Git 变更与 Diff 摘要
  - `/yes` `/no` `/enter` `/esc` `/stop` — 一键审批/中断，并支持 macOS 机器人在线期间自动防休眠（`caffeinate -i`）。
  - 完整 4 平台图文/分步配置指南见 **[docs/IM_REMOTE_SETUP.md](docs/IM_REMOTE_SETUP.md)**（`设置 → 手机远程` 界面内也已内置折叠步骤与控制台直达链接）。

### 3. 零服务端 Remote SSH 与可选 Git Worktree 隔离
- **远程 SSH 项目一等公民**：直接基于本机 OpenSSH 与 `~/.ssh/config` 连接 Linux 开发机、GPU 服务器或跳板机，无需在远端上传任何服务端二进制；支持 `.pem` 密钥、密码安全存入 **macOS 钥匙串 / Windows 凭据管理器**（通过 `SSH_ASKPASS` 自动填充）、远端 Agent 自动探测、可选 `tmux` 保活、`-R` 反向代理热切换以及按需远端 Git Diff 与文件预览。
- **可选 Git Worktree 隔离**：一键将并行本地 Git 任务隔离到独立分支与 worktree 目录（支持全局默认开关与关闭时保留/清理提示）。
- **任务内伴随终端（`⌘⇧\` / `Ctrl+Shift+J`）与本地 CLI 控制面**：支持 `Breso list | new | send | tail | focus` 跨终端脚本化编排。

### 4. 右侧正交信息抽屉（`变更` / `链接` / `文件`）
- **`变更（Changes）`**：聚合当前会话修改的文件、内置红绿 Unified Diff，以及透明的 **快速 Commit / Push / 分支切换 / Stash / 提 PR** 操作栏（支持逐文件勾选与钩子失败后一键 **发给当前 Agent 修复**）。
- **`链接（Links）`**：自动置顶 **Dev Server** 与产出/预览链接，并按时间或域名分类展示引用链接。
- **`文件（Files）` 与内置预览**：懒加载目录树、多语言代码语法高亮、Markdown / JSON 美化预览，以及零配置本地静态服务器一键在浏览器预览 `.html` / `.svg` 产物。

### 5. 三层确定性 Agent 状态感知与会话级代理热切换
- **三层状态感知**：融合终端原生协议（`OSC 7501` / `OSC 9;4`）、跨平台自调用环回 Hook（`Breso --emit-hook` 适配 Claude Code 与 Codex，零修改用户 dotfiles）、系统前台进程树检测与去噪输出追踪。
- **会话级热切代理路由**：内置异步 Tokio HTTP/CONNECT + SOCKS5 环回代理，支持无需重启会话在 `直连`、`系统代理` 与自定义配置间热切换，附带自定义 `.pem` CA 证书与 AI 端点延迟测速。
- **一键移交外部终端**：支持无缝转交到 iTerm2、Terminal.app、Ghostty、Windows Terminal、PowerShell、WSL 或自定义模板。

---

## 平台支持

| 平台 | GPU 后端 | 支持的 Shell | 当前状态 |
|---|---|---|---|
| **macOS 11+（Apple Silicon & Intel）** | Metal | `zsh`, `bash`, `fish` | 主力支持（已测试并打包 `.dmg`） |
| **Windows 10 / 11（x64）** | DirectX 11 | **PowerShell 7 (`pwsh`)**、**Windows PowerShell 5.1**、**`cmd.exe`**、**WSL2 发行版** | 已支持（CI 实测并打包 `.zip`） |
| **Linux（X11 / Wayland）** | Vulkan | `zsh`, `bash`, `fish` | CI 编译测试通过（社区验证） |

---

## 常用快捷键

| 操作 | macOS | Windows / Linux |
|---|---|---|
| 快速切换器（`待处理 > 运行中 > 空闲`） | `⌘P` | `Ctrl+Shift+P` |
| 跳转至下一个等待审批的任务 | `⌘⇧A` | `Ctrl+Shift+A` |
| 在当前项目新建任务 | `⌘T` | `Ctrl+Shift+T` |
| 开关当前任务的底部伴随终端 | `⌘⇧\` | `Ctrl+Shift+J` |
| 在终端回滚历史中搜索 | `⌘F` | `Ctrl+Shift+F` |
| 展开 / 收起左侧项目栏 | `⌘B` | `Ctrl+Shift+B` |
| 展开 / 收起右侧 `变更 / 链接 / 文件` 抽屉 | `⌘\` | `Ctrl+Shift+\` |
| 直接跳转至可见任务 1–9 | `⌘1` – `⌘9` | `Alt+1` – `Alt+9` |
| 上一个 / 下一个可见任务 | `⌘[` / `⌘]` | `Ctrl+Shift+[` / `Ctrl+Shift+]` |
| 复制 / 粘贴终端文本 | `⌘C` / `⌘V` | `Ctrl+Shift+C` / `Ctrl+Shift+V` *(保留 `Ctrl+C` 中断)* |
| 清屏与清空回滚 | `⌘K` | `Ctrl+Shift+K` |
| 放大 / 缩小 / 重置字号 | `⌘+` / `⌘-` / `⌘0` | `Ctrl++` / `Ctrl+-` / `Ctrl+0` |
| 关闭当前任务 | `⌘W` | `Ctrl+Shift+W` |
| 打开设置 | `⌘,` | `Ctrl+,` |
| 在编程 Agent 内软换行 | `Shift+Enter` | `Shift+Enter` |
| 点击打开终端内的链接或本地文件 | `⌘+点击` | `Ctrl+点击` |

---

## 自定义 Agent（`设置 → Agent 配置` 或 `config.json`）

无需改代码重新编译，可在 **设置 → Agent 配置** 中直接添加，或编辑 `config.json`（macOS/Linux：`~/.config/breso/config.json`，Windows：`%APPDATA%\Breso\config.json`）：

```json
{
  "id": "goose",
  "name": "Goose",
  "command": "goose",
  "args": ["session"],
  "resume_args": ["session", "--resume"],
  "badge": "goose",
  "accent_color": "#38bdf8",
  "hook_kind": "none",
  "builtin": false
}
```

支持的 `hook_kind` 取值：`"claude_settings"`、`"codex_notify"`、`"osc_only"`、`"none"`。

---

## 安全审计与测试验证

- 完整本地威胁模型、环回 Hook 鉴权、零公网端口 IM 机器人 `/pair` 授权与 10 秒零遥测自查步骤见 [SECURITY.md](SECURITY.md)。
- 本地验证命令：

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## [Fulcrel](https://github.com/fulcrel) 关联开源项目

- **[Vettia](https://github.com/fulcrel/vettia)** — 面向 AI 时代的开源自托管技术一面平台，候选人在本地使用任意 IDE 与 AI 编程。
- **[Mindskill](https://github.com/fulcrel/mindskill)** — 可审计、可测试的 AI Agent 人格编译器，将真实文章与对话蒸馏为可移植 Agent Skills。
- **[Pacer](https://github.com/fulcrel/pacer)** — 面向团队群聊与会议的自托管自主 AI 队友。
- **[Tenon](https://github.com/fulcrel/tenon)** — 本地优先的长篇创作桌面工作区，内置多阶段规划工作流与本地 Ollama AI。

## 参与贡献与开源协议

欢迎提交 Issue 与 PR，贡献前请参阅 [CONTRIBUTING.md](CONTRIBUTING.md) 与 [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)。

本项目基于 [MIT License](LICENSE) 开源。
