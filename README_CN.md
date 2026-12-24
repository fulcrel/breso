<p align="center">
  <img src="assets/icons/icon.png" width="84" height="84" alt="Breso 图标" />
</p>

<h1 align="center">Breso</h1>

<p align="center">
  <strong>保留真实 CLI，掌控多 Agent 舰队。</strong><br/>
  约 8 MB 纯 Rust 原生 GPU 并行 CLI 编程 Agent 控制室 —— 零 Electron、零远端守护进程、零遥测。<br/>
  并排运行 <code>Claude Code</code>、<code>Codex</code>、<code>Gemini CLI</code>、<code>Antigravity (agy)</code>、<code>OpenCode</code>、<code>Pi</code>、<code>GitHub Copilot CLI</code>、<code>Cursor CLI</code>、<code>Qwen Code</code>、<code>Amp</code>、<code>Cline CLI</code>、<code>Kilo Code</code>、自定义 CLI 与原生 Shell —— 基于 <strong>GPUI</strong> + <strong>alacritty_terminal</strong> 原生渲染。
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
  <a href="#mobile-remote-control">手机远程操控</a> ·
  <a href="SECURITY.md">安全与零遥测审计</a>
</p>

<p align="center">
  <img src="assets/screenshot.png" alt="Breso — 面向多 CLI 编程 Agent 的纯 Rust 原生 GPU 桌面工作区" width="100%" />
</p>

---

## 为什么选择 Breso？（以及为什么坚持真实终端）

不套壳聊天、不造重型 IDE、不做另一个 tmux。

如果你只开 1 个 Agent 做问答，GUI Chat 确实更直观。Breso 坚持 **真实原生 PTY** 不是情怀，而是务实的工程判断：上游编程 CLI 每周都在发新特性（交互式权限菜单、plan mode、斜杠命令、子代理状态、快捷键），套壳 GUI 永远慢半拍，且总有“只能切回终端才按得到的键”。Breso 直接渲染 **100% 真实的 CLI，零适配滞后**，同时补齐裸终端在 5–10 个并行任务下最痛的短板：状态墙与审批队列、统一 Diff/Markdown 文件弹窗、跨 Harness 无超时后置审查、手机扫码遥控、零服务端 SSH 与单会话代理热切换。

### 与同类产品的清晰分工

| 对比维度 | **Breso** | **Orca** (`stablyai/orca`) | **T3 Code** | **Herdr** (`herdr.dev`) |
|---|---|---|---|---|
| **核心范式** | 纯 Rust 原生 GPU 壳 + 真实 PTY + 轻量工作台 | Electron/WebView ADE（`xterm.js` + 对话 + 内置浏览器） | GUI 统一控制面（离开终端的对话/线程/PR） | Rust 终端复用器（AI 版 tmux） |
| **体积 / 渲染 / IME** | **约 8 MB**、Metal/DX11/Vulkan、**空闲 0 Hz**、**原生中文 IME** | 桌面运行时偏重 | 偏桌面/Web 控制面 | 轻量 Rust 复用器 |
| **远程 SSH** | **零服务端**（直接用 `~/.ssh/config` + 钥匙串 + 可选 `tmux`） | 远端运行时（`orca serve`） | 依赖配套控制面架构 | 需在远端部署 Herdr server |
| **手机远程** | **内置扫码 PWA**（`localhost.run` / `cloudflared` / Tailscale / 自定义端口） | 伴侣 App + 远端服务 | 伴侣 App | 手机 SSH / 伴侣应用 |
| **Git Worktree** | **默认直跑项目目录**，按需开 Worktree | 主打每任务自动 Worktree 隔离 | 主打并行 Worktree 分支 | 手动 / 脚本 |
| **跨 Harness 协作** | **原生 headless 后置审查**（`codex exec -o` / `claude -p` / `agy -p`，**零硬超时**）+ Workflow/Swarm | ADE 内并行任务 | 线程内切模型 / 委派 | CLI / Socket API 自行编排 |
| **会话级代理热切换** | **内置本地 HTTP/CONNECT + SOCKS5 路由（免重启）** | 无内置 | 无内置 | 无内置 |
| **遥测与账号** | **严格零遥测、免云账号** | 视远端/同步功能而定 | 视配套服务而定 | 本地为主 |

**按需选型**：想彻底离开终端用统一 GUI 聊天流？选 **T3 Code**。想要大而全的 Electron ADE（默认 Worktree 隔离、内置浏览器）？选 **Orca**。核心需求是远端常驻守护进程与 tmux 式分屏/Socket 编排？选 **Herdr**。想要 **8 MB 纯 Rust 原生 GPU 控制台**，保留 12+ CLI 的真实原生体验，同时拥有原生中文输入、零远端 daemon、单会话热切代理、统一 Diff/Markdown 预览和无超时跨 Harness 审查？**这就是 Breso。**

---

## 快速开始

### 免配置演示（无需安装 Agent、无需联网）

```bash
# 从源码运行：
cargo run --release -- --demo

# 或使用已安装的 macOS 应用可执行文件（DMG 不会自动写入 PATH）：
/Applications/Breso.app/Contents/MacOS/Breso --demo
# Windows 绿色版 ZIP：在解压目录执行 .\Breso.exe --demo
```

启动完全隔离的合成多 Agent 时间线（常驻 **DEMO** 标识）：展示与 Mission Control 相同的官方 Logo Agent 标识、克制的卡片样式、带色终端预览、固定项目泳道与主操作按钮配色。不会读写真实配置、任务、钥匙串或项目。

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
- **纯 Rust 零 WebView（`GPUI` + `alacritty_terminal`）**：PTY 字节流直达 `alacritty_terminal`，通过 **Metal**（macOS）、**DirectX 11**（Windows）或 **Vulkan**（Linux）渲染；终端无输出或窗口失焦时保持 0 Hz，Mission Control 不做持续动画，仅在状态或输出变化时刷新（1 Hz 更新时间标签）。
- **Mission Control 实时活墙 & 待处理队列**：默认 **按项目分组的固定网格**，项目顺序固定、项目内按创建顺序排列，状态变化只原地更新卡片、不会移动卡片；按 `s` 或顶部标签页可切到可选的 **状态泳道**（待你处理 / 运行中 / 就绪 / 待唤醒）。筛选「待处理」或进入等待队列时切换为优先级单列视图（审批优先于完成提醒、等待最久优先）。顶部四个紧凑统计块汇总全局状态，**待你处理** 与 **运行中** 可一键筛选。Agent 标识走终端原生、克制的极客路线：每个 Agent 是一个 **Agent 徽记**（细线方框内的单色官方品牌标识，按 Agent 强调色着色；未知/自定义 Agent 回退几何图腾）+ 2px 低饱和品牌色侧条 + 等宽字体名称，不做吉祥物、不做闪烁光环、不用整块彩色泳道。状态由静态等宽状态标记（小方点 + 文案）和细线边框表达，仅 **待你处理** 保留琥珀色强调。卡片标题与预览区固定高度，宽度随舞台自适应（侧栏 / 右侧抽屉展开时仍保持多列），终端预览用 `▸` 标出最新一行，并显示运行时文案（`处理中` / `等待` / `就绪`）与输出时间。Mission Control 无持续动画，只有聚焦终端在产生输出时按需刷新。Attention 显式语义（查看不清除，回复终端输入、按 `d` / ✓ 已处理标记，或执行 `Breso ack`）；支持键盘焦点与 **Peek** 浮层（`↑↓` 或 `j/k`、`Space`、`Enter`），多选后 **广播**（`x` 或 Shift+点击多选，`b` 向所有选中在线 Agent 发送同一行指令），并按 `⌘⇧A` 直达下一个待处理任务。
- **轻量 Team 任务（Workflow + Swarm），融入现有任务体系**：在统一的 **新建任务** 窗口中直接选择 **Agent / Workflow / Swarm** 模板（Team 目前仅支持本地项目，显式携带项目，不会自动猜项目；Workflow / Swarm 创建后自动启动）。Team 是一个复合任务，在侧栏、Mission Control、Waiting Inbox 中以聚合状态/Attention 出现，成员嵌套展示。**Workflow** 固定执行 `Plan → Run → Review`，默认使用 **Auto** 自动匹配，也可切到 Manual 为每阶段手动选择 Harness 与可选模型（模型留空即使用 CLI 当前默认模型）；立即启动、仅在确认完成后推进、遇到 CLI 审批请求暂停，启发式判定结束时要求用户确认。**Swarm** 启动可编辑的默认 Coordinator，由它通过 `Breso new --team <id> --role ... --handle ...` 在隔离 Worktree 中分配具名 `@handle` Worker 与 Verifier，并在共享 Board 发布进度（`Breso team post`）。Team 配置默认使用 **Auto** 自动路由：按内置启发式能力档案（规划、编码、测试、评审、调研、文档、协调、速度）对已安装 Harness 进行确定性打分，覆盖每个 Workflow 阶段、Swarm Coordinator 以及固定角色目录（Planner / Implementer / Tester / Reviewer / Verifier / Researcher / Docs）中的每个角色；在置信度足够时，Verifier 优先选择与 Implementer 不同的 Harness。内置档案不写死具体模型 ID，模型留空由各 CLI 使用自己的当前/默认模型，避免猜出当前 CLI 或账号并不支持的模型；需要通过自动路由选择具体模型时，可在 `config.json` 的 `auto_route_profiles` 中添加或替换你实际拥有的 `(agent_id, model)` 档案。Swarm 配置新增 **仅配置 Coordinator** 模式：你只选择 Coordinator 的 Harness/模型，Breso 继续按能力档案确定性路由全部成员角色，并把结果写入本次运行快照。Workflow 与 Swarm 都可以通过 **保存为默认 / 重置默认回 Auto** 在 `config.json` 中保存一份可复用默认配置；默认配置只在新建任务时校验并应用，不影响运行中或恢复中的任务，已保存的 Harness 不可用时会阻止启动并提示重选或切回 Auto。自动路由不调用模型 API、不随机挑选：遇到同分、低置信度或没有能力档案时会停止启动并提示，让你切到 **Manual** 手动选择 Coordinator、各角色或各阶段。自动或手动得到的映射都会随任务持久化，并在创建成员时强制校验；Coordinator 只负责拆解目标并从该目录中为成员选择角色，Breso 严格按已确定的 Harness + 模型启动成员并忽略 Coordinator 传入的 `--agent` / `--model` 覆盖；Coordinator 或 Worker 需要授权执行命令时，Team 会显示“needs approval to run a command”警告，并同步成员标记、Toast 与系统通知（兼容无 Hook CLI 的提示识别）。Coordinator 未创建任何成员就结束时会标记为待处理，而不是已完成。打开 Team 任务可查看 Workflow 步骤条、当前阶段面板与交接卡片，或铺满高度的 Swarm Board + 成员面板（每个成员可单独 **Open →**）。不同 Harness 之间通过工作区/Git 变更和 Breso 数据目录中的结构化 Brief/Handoff 文件传递上下文，不直接复制终端滚动内容。Workflow（蓝色 **WF** 标签、流程节点图标、阶段/交接预览）与 Swarm（琥珀色 **SW** 标签、中心辐射图标、成员/Board 预览）在 Mission Control 卡片、Waiting Inbox 卡片和侧栏 Needs You 行中都有明确区分；预览行被截断时也会保留待处理提示；从 Needs You / Mission Control 打开等待中的任务会将其标记为已处理并清除 Needs You 提示（后续出现新的待处理事件会再次提示）。后续消息（`Breso send`、Board 消息）会按会话串行发送，先粘贴正文、等待 TUI 处理粘贴事件，再单独发送并重试 Enter，直到目标会话真正进入运行中（或产生新的待处理状态），避免 Worker/Coordinator 停在空闲输入框里没有被唤醒；若输入区当前由审批提示或交互弹窗（问题/选择/启动确认）占用，会自动停止输入并给出明确提示，避免误按 Enter 批准命令或回答弹窗；Team 详情会标出“空闲 · 提示未提交”，Workflow 完成后提供“打开最终交接结果”按钮，Swarm Board 的 `RESULT` 结果帖会高亮显示。Swarm 结束后会生成持久化 `summary.md` 汇总（成员、分支、决策与 Board 结果），可通过 **汇总 / 打开汇总** 查看，并提供逐个分支的明确 **合并** 操作，合并状态会持久化；因应用重启中断的 Team 会自动从已保存的阶段、交接文件、待回答问题与 Board 状态恢复一次（手动重试仍可作为兜底）。阻塞式决策门（`Breso team ask --team <id> --author <who> --question <text> --choices "<A>|<B>"`）会暂停 Team 并在 Needs You 与 Team 详情中展示，用户选择答案后自动唤醒目标会话继续执行；自动化脚本或远程 Shell 可通过 `Breso team answer --team <id> --answer <choice> [--question-id <id>]` 提交答案。逐个分支合并遇到冲突时会安全中止（`git merge --abort`），保持主工作区干净，并在错误信息中列出冲突文件。
- **跨 Harness 后置 Subagents**：在任意本地非 Team、非 `shell` 的 Agent 任务上可绑定最多 8 个可复用的跨 Harness 子 Agent（任务右键菜单首位 `后置 Subagents…` 或顶栏 `子 Agent` 按钮）。主 Agent 回合确认结束后（`Claude Code`、`Codex`、`Antigravity (agy)`、`OpenCode`、`Pi`），Breso 会生成已脱敏的 `brief.md`，对支持的 CLI 直接走**原生只读 headless 模式**（`codex exec -o`、`claude -p --permission-mode plan`、`agy --print-timeout 0 -p`），**取消硬超时**并支持真实进程组取消，保留完整 Markdown 评审报告（可在统一文件/Diff 弹窗中一键预览），最后一次性回传给主 Agent，并带有硬防循环限制（每轮用户输入最多自动触发一次）。侧栏默认折叠为单行胶囊（`▸ N` / `▸ R/N` / `▸ N!` / `手动`），避免项目多时界面膨胀。
- **严格的按目录恢复历史会话**：精准按当前工作目录匹配 `Claude Code`、`Codex`、`Gemini CLI`、`Antigravity (agy)`、`OpenCode`、`Pi`、`GitHub Copilot CLI`、`Cursor CLI`、`Qwen Code`、`Cline CLI`、`Kilo Code` 的历史会话；本地查询不可用时 `Kilo Code` 回退到工作区范围的 `--continue`——彻底杜绝跨仓库串目录。
- **极客终端细节**：原生中文 IME 候选框跟随、macOS 自动同步 **Match iTerm2** 配色与字体、深色 / 浅色界面模式 + 8 套终端主题、回滚搜索（`⌘F`）、`⌘+点击` / `Ctrl+点击` 直开终端链接与含空格/中文的本地文件路径、`Shift+Enter` 软换行，以及 **English / 简体中文** 实时界面切换。

### 2. 零服务器手机远程扫码操控
<a id="mobile-remote-control"></a>
- **一键扫码即用**：点击顶栏手机图标即可启动内置纯 Rust HTTP + RFC 6455 WebSocket 移动端 PWA，4G/5G 手机扫码直接查看输出与下发指令；手机无需安装任何 App，一次性配对码 + SHA-256 哈希 `HttpOnly` Cookie 鉴权。
- **实测公网连通性，拒绝“假绿”**：默认零配置通道优先使用系统自带 `ssh → localhost.run`，网络受限时自动兜底 `cloudflared --protocol http2`；展示二维码前会实测 `<public_url>/api/health` 连通性，运行中断连自动亮红并弹出桌面提醒。
- **进阶稳定通道（`设置 → 手机远程`）**：
  - **自动零配置（默认）**：下载即用，零账号零服务器。
  - **Tailscale（24/7 固定私有 HTTPS）**：自动探测本机 Tailscale 状态并通过 `tailscale serve` 映射固定加密域名。
  - **Cloudflare 固定域名**：使用你自己的 Cloudflare Zero Trust Tunnel Token（严格通过 `TUNNEL_TOKEN` 环境变量传入，绝不出现在命令行或日志中），免费获得 24/7 固定公网域名。
  - **自定义固定端口**：固定监听 `127.0.0.1:<port>`（默认 `41900`），原生兼容 **frp**、**ngrok**、**Caddy**、**Nginx** 等任意反向代理。

### 3. 零服务端 Remote SSH 与可选 Git Worktree 隔离
- **远程 SSH 项目一等公民**：直接基于本机 OpenSSH 与 `~/.ssh/config` 连接 Linux 开发机、GPU 服务器或跳板机，无需在远端上传任何服务端二进制；支持 `.pem` 密钥、密码安全存入 **macOS 钥匙串 / Windows 凭据管理器**（通过 `SSH_ASKPASS` 自动填充）、远端 Agent 自动探测、可选 `tmux` 保活、`-R` 反向代理热切换以及按需远端 Git Diff 与文件预览。
- **Git Worktree 隔离（默认关闭）**：按任务开启后将本地 Git 任务隔离到独立分支与 worktree 目录，也可在设置中把开启设为全局默认；非 Git 目录直接在项目目录运行。
- **任务内伴随终端（`⌘⇧\` / `Ctrl+Shift+J`）与 Agent 原生 CLI 控制面**：支持 `Breso list | new | send | broadcast | ack | events | wait | tail | focus | team post`、`--json` 与 `Breso --skill` 面向 Agent 的操作指南。

### 4. 右侧正交信息抽屉（`变更` / `链接` / `文件`）
- **`变更（Changes）`**：聚合当前会话修改的文件、内置红绿 Unified Diff，以及透明的 **快速 Commit / Push / 分支切换 / Stash / 提 PR** 操作栏（支持逐文件勾选与钩子失败后一键 **发给当前 Agent 修复**）。
- **`链接（Links）`**：自动置顶 **Dev Server** 与产出/预览链接，并按时间或域名分类展示引用链接。
- **`文件（Files）` 与内置预览**：懒加载目录树、多语言代码语法高亮、Markdown / JSON 美化预览，以及零配置本地静态服务器一键在浏览器预览 `.html` / `.svg` 产物。

### 5. 三层确定性 Agent 状态感知与会话级代理热切换
- **三层状态感知**：融合终端原生协议（`OSC 7501` / `OSC 9;4`，并应答能力探测，使 Pi、Antigravity（agy）与 OpenCode 主动上报原生状态）、跨平台自调用环回 Hook（`Breso --emit-hook` 适配 Claude Code 与 Codex，零修改用户 dotfiles）、系统前台进程树检测与去噪输出追踪。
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
| 切换 Mission Control / 返回上一个总览视图 | `⌘⇧M` | `Ctrl+Shift+M` |
| 跳转至下一个等待审批的任务 | `⌘⇧A` | `Ctrl+Shift+A` |
| Mission Control：在卡片间移动焦点 | `↑`/`↓` 或 `j`/`k` | `↑`/`↓` 或 `j`/`k` |
| Mission Control：预览焦点卡片（Peek） | `Space` | `Space` |
| Mission Control：进入焦点卡片终端 | `Enter` | `Enter` |
| Mission Control：多选焦点卡片（用于广播） | `x` 或 `Shift`/`⌘`+点击 | `x` 或 `Shift`/`Ctrl`+点击 |
| Mission Control：向选中的在线 Agent 广播 | `b` | `b` |
| Mission Control：将焦点卡片标记已处理 | `d` | `d` |
| Mission Control：切换分组方式（按状态 / 按项目） | `s` | `s` |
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

无需改代码重新编译，可在 **设置 → Agent 配置** 中直接添加，或编辑 `config.json`（macOS/Linux：`~/.config/breso/config.json`，Windows：`%APPDATA%\breso\config.json`）：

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

- 完整本地威胁模型、环回 Hook 鉴权、手机扫码一次性配对授权与 10 秒零遥测自查步骤见 [SECURITY.md](SECURITY.md)。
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

本项目基于 [MIT License](LICENSE) 开源；品牌标识与第三方归属说明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
