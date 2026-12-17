# Mobile Remote Control Setup Guide (IM Bots) / 手机远程操控配置指南

Breso controls your desktop and SSH coding agents through **100% outbound IM bot connections** — zero public IP, zero port forwarding, zero relay server. All bot tokens, app secrets, and webhook URLs are masked by default in the UI and stored in your OS native credential vault (**macOS Keychain** / **Windows Credential Manager** / **Linux libsecret**, with automatic fallback to owner-only `0600` `config.json`).

Breso 通过 **100% 桌面出站 IM 机器人连接** 实现手机远程操控，无需公网 IP、无需端口转发或中转服务器。所有 Bot Token、App Secret 与 Webhook URL 在界面默认脱敏，并优先加密存储于系统原生钥匙串（macOS Keychain / Windows 凭据管理器 / Linux libsecret；不可用时自动回退至仅当前用户可读的 `0600` `config.json`）。

---

## 1. Telegram (~30s · Recommended for Global & Solo Developers)

1. Open [@BotFather](https://t.me/BotFather) in Telegram and send `/newbot`.
2. Follow the prompts to pick a display name and username (ending with `bot`), then copy the returned **HTTP API Token**.
3. In Breso, open **Settings (`⌘,` / `Ctrl+,`) → Mobile Remote → Telegram**:
   - Paste your **Bot Token** (masked by default).
   - *(Optional)* If your network requires a proxy to reach `api.telegram.org`, enter a local HTTP proxy such as `http://127.0.0.1:7897`.
   - Click **Save & Enable**.
4. Open a private chat with your new bot in Telegram and send the 6-digit `/pair <CODE>` shown in Breso.

**中文速查**：找 `@BotFather` 发 `/newbot` 拿 Token → 填入 Breso `设置 → 手机远程 → Telegram`（国内可填本地 HTTP 代理）→ 点启动 → 私聊你的 Bot 发送 `/pair <6位配对码>` 即可。

---

## 2. Feishu / Lark — 飞书 / Lark (~3 min · Recommended for China Teams)

> Breso connects via Feishu's official **Long Connection (Outbound WebSocket)** — no public callback domain needed.

1. Open [Feishu Open Platform](https://open.feishu.cn/app) (or [Lark Open Platform](https://open.larksuite.com/app) for international accounts — toggle **Lark** in Breso).
2. Click **Create Custom App (创建企业自建应用)** → under **Add Features (添加应用能力)** enable **Bot (机器人)**.
3. Copy **App ID (`cli_...`)** and **App Secret** from **Credentials & Basic Info (凭证与基础信息)**.
4. Under **Permissions & Scopes (权限管理)**, enable (no extra permission is needed for card button callbacks):
   - `im:message`
   - `im:message.p2p_msg:readonly`
   - `im:message:send_as_bot`
5. **Start the connection in Breso FIRST**: paste App ID + App Secret into Breso **Settings → Mobile Remote → Feishu / Lark** and click **Save & Enable** (status turns **Online**).
6. Back in the Feishu console, open **Events & Callbacks (事件与回调)**:
   - **Event Subscriptions (事件配置)**: choose **Receive events through persistent connection (使用长连接接收事件)**, save, and add **`im.message.receive_v1`**.
   - **Callbacks (回调配置)**: also choose **Receive callbacks through persistent connection (使用长连接接收回调)**, save, and add **`card.action.trigger`** (enables 1-tap buttons directly inside Feishu cards — Switch Task, Approve/Deny, Refresh Output, View Diff).
7. Open **Version Management & Release (版本管理与发布)**, create a version, and **Publish (发布)** it.
8. Search for your bot inside Feishu, open a private chat, and send `/pair <CODE>` shown in Breso.

**常见卡点**：飞书控制台提示「未建立长连接」时，先在 Breso 里点启动待状态变绿再点飞书后台保存；若已配对成功但点卡片按钮提示无回调，检查第 6 步「回调配置」是否已添加 `card.action.trigger` 并重新发布版本。

---

## 3. Discord (~3 min · Recommended for OSS & AI Communities)

1. Open the [Discord Developer Portal](https://discord.com/developers/applications) and click **New Application**.
2. Go to the **Bot** tab:
   - Scroll to **Privileged Gateway Intents** and turn **ON** **`MESSAGE CONTENT INTENT`**, then click **Save Changes**.
   - Click **Reset Token** and copy the **Bot Token**.
3. Go to **OAuth2 → URL Generator**:
   - Under **Scopes**, check `bot`.
   - Under **Bot Permissions**, check `Send Messages` and `Read Message History`.
   - Open the generated URL to invite the bot into your private server.
4. Paste the **Bot Token** into Breso **Settings → Mobile Remote → Discord**, click **Save & Enable**, and send `/pair <CODE>` in your server channel or DM.

---

## 4. Generic Webhook — 通用 Webhook (~30s · 1-Way Alerts)

1. Add a **Custom Robot (自定义机器人)** in WeCom (企业微信), DingTalk (钉钉), or Feishu (飞书) group chat — or use any custom HTTP webhook endpoint — and copy its URL.
2. Paste the URL into Breso **Settings → Mobile Remote → Webhook** and click **Save & Enable**.
3. Whenever a background agent waits for approval (`Attention`), Breso automatically pushes a formatted alert (auto-detecting WeCom Markdown, DingTalk, Feishu, or generic JSON).

---

## Remote Commands / 手机端指令速查

Once paired, you can type or dictate via your IM app's native voice input:

| Command | Action | 说明 |
|---|---|---|
| `/list` | List all desktop & SSH tasks with status | 查看全部本地 / SSH 任务及状态 |
| `/use <num>` | Switch active task by index or name | 切换当前操控的任务 |
| `/tail [lines]` | Fetch clean rendered screen snapshot | 拉取最新干净屏幕输出 |
| `/diff` | Inspect workspace Git changes & diff summary | 查看当前工作区 Git 变更与 Diff 摘要 |
| `/projects` | List configured projects & available agents | 查看桌面端所有项目与可用 Agent |
| `/new <project> [agent] [prompt]` | Start a new task remotely | 远程新建并启动一个编码任务 |
| `/yes` `/no` `/enter` `/esc` `/1`..`/4` `/stop` | Quick approvals & `Ctrl+C` interrupt | 一键审批 / 选择选项 / 中断当前任务 |
| *(Any plain text)* | Send prompt directly to active task | 直接向当前任务发送文本指令 |
