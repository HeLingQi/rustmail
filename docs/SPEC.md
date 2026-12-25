# RustMail 规格说明（Spec）

> 状态：M1–M7 + v1.1–v1.6 本地可验证范围已全部交付  
> 版本：v1.6  
> 基线时间：2026-12-25

---

## 1. 项目目标与可验证成功标准（Objective & Success Criteria）

### 1.1 目标
使用纯 Rust 跨平台 1:1 复刻畅邮（DreamMail Pro，https://cy-email.com/）的核心桌面邮箱客户端工作流：多邮箱统一管理、中文全文检索、客户群发与精准分发、邮件追踪与互动时间线、外部 AI（MCP）安全接入，以及轻量 CRM / 规则 / 标签 / 待办 / 往来邮件。UI 基于 `anomalyco/rune` + `rune-kit`，双端（Windows / macOS）保持完全一致的布局骨架与紧凑明/暗主题，零 OpenSSL C 动态依赖。

### 1.2 已确认决策
| 决策项 | 确认结论 |
| --- | --- |
| 目标平台 | Windows、macOS（外加独立公网追踪服务端支持 Linux `musl` 静态交付） |
| UI 框架 | `anomalyco/rune` + `rune-kit`，锁定 `dev` 分支 commit `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` |
| 布局路线 | 双端统一布局（左功能导航轨 + 多标签顶栏 + 三栏主工作区），仅在系统窗口装饰与 `Cmd/*` 快捷键做平台习惯映射 |
| HTML 邮件阅读 | L1（纯 Rune 原生安全排版，默认 / 可 `--snap` 无头验收）+ L2（Windows WebView2 / macOS WKWebView 受限只读沙箱按需高保真渲染，零 Chromium 打包） |
| HTML 富文本写信 | 原生基于 `rune-edit`（`Mark::Pill` 承载收件人/内嵌图/变量芯片，`to_html_with_images` 导出）+ `CodeEditor` 源码视图 |
| 协议栈 | IMAP / POP3 / SMTP + OAuth2（Gmail/Outlook），纯 Rust + `tokio-rustls` + `webpki-roots`，零 OpenSSL C 依赖 |
| 凭据存储 | Argon2id + AES-256-GCM 密钥库，默认支持 OS 凭据库（Windows Credential Manager / macOS Keychain）托管主密钥，同时保留手动主密码解锁模式 |
| 纳入核心模块 | 多邮箱基础客户端、客户群发引擎、邮件追踪（客户端埋点 + 自建 Rust 追踪服务端）、外部 AI 接入（MCP Server + 内置 AI 写信/翻译/摘要） |
| 暂缓模块 | 云端直投商业代发中继、浏览器扩展客户搜索（Google Maps 抓取）、企业版多租户管理后台 |

### 1.3 可验证成功标准
1. **协议覆盖**：IMAP（增量同步/IDLE/APPEND）、POP3（`UIDL` 去重）、SMTP、Gmail/Outlook OAuth2 在进程内 Mock 服务端下全离线通过收发、同步、重连测试。
2. **双层渲染与无头验收**：`rustmail-ui` 在明/暗主题、三栏收件箱、追踪时间线、往来邮件抽屉、写邮件标签页下均可无头运行 `--snap` 输出有效 PNG 并通过 `rune::Runtime` 交互断言；L2 沙箱层在无 WebView 或无头环境下无缝降级 L1。
3. **存储与检索基线**：SQLite WAL + 内容寻址 Blob（SHA-256 + `zstd` 去重与完整性校验）；FTS5 英文 + CJK 2-gram 分词支持 2 字中文词检索（如“报价”“周明”“选品”）；10 万封邮件虚拟列表滚动与检索低延迟。
4. **群发与反风控**：群发任务与每封收件人状态先落盘 SQLite 再投递，支持中断续发、CSV/Excel 精准分发、变量与随机变量编译、逐封预览（`1/N`）、账号级令牌桶限速/抖动/4xx 指数退避/熔断。
5. **追踪闭环与服务端交付**：HMAC-SHA256 签名像素与链接跳转（防开放重定向）、误报与 Apple MPP 标记、DSN 退信解析与统一时间线；`rustmail-tracker` 可编译为 `x86_64-unknown-linux-musl` 纯静态链接二进制。
6. **AI 安全边界**：外部 AI 通过 MCP 发起的任何发信/群发均写入 `pending_ai_approvals` 等待人工确认，未经审批禁止直接触发 SMTP。
7. **离线可测试**：核心测试套件零外部网络或真实邮箱账号依赖，全部可在本地进程内完成。

---

## 2. 技术栈与依赖选型（Tech Stack）

- **语言与构建**：Rust 2024 edition，`rustc >= 1.101.0`（`rust-toolchain.toml` 指定 `channel = "stable"`，附 `x86_64-unknown-linux-musl` target），Cargo Workspace（`resolver = "3"`）。
- **UI 层**：`rune`、`rune-kit`（git URL `https://github.com/anomalyco/rune`，锁定 `rev = "fe9b5cfd5409a32d66958d3ecad4645197ae2c75"`，零 `[patch.crates-io]`）。
  - 复用组件：`SplitPane`、`TabStrip`、`Tree`、`Table`、`timeline`、`CodeEditor`、`rune-edit`、`rune-spell`、`rune-notify`、`TextInput`/`TextArea`、`Button`、`Dialog`、`--snap` 无头验收。
- **异步运行时**：`tokio`（独立后台运行时线程，经 `UiCommand`/`CoreEvent` channel 与 Rune UI 线程解耦）。
- **邮件解析与构造**：`mail-parser` + `mail-builder`（纯 Rust，覆盖 UTF-8 / GBK / GB18030 / Big5 与 RFC 2047/MIME）。
- **传输协议（M2 落地，纯 Rust + `rustls`）**：`async-imap`、`mail-send`、自研轻量 RFC 1939 POP3（~300 行）、`oauth2` / `reqwest`（`rustls-tls`）、`tokio-rustls` + `webpki-roots`。
- **存储与检索**：`rusqlite`（`bundled`，默认内置 FTS5，WAL 模式）+ 内容寻址 Blob（`sha2` + `zstd`）。
- **HTML 与表格（M3–M5 落地）**：`scraper` + `ego-tree`（L1/L2 安全清洗与结构化渲染，M3）、纯 Rust 追踪 HTML 改写器（`crates/tracking/src/rewrite.rs`，M5）、`csv`（M3）、`zip`（`zstd` 备份还原，M3）、`calamine`（纯 Rust `.xlsx`/`.xls`/`.xlsb`/`.ods`，M4）。
- **安全与基础**：`argon2` + `aes-gcm`、`hmac` + `base64` + `hex`、`serde` + `serde_json`、`thiserror`、`chrono`、`uuid`、`rand`、`tracing`。
- **追踪服务端（M5 落地）**：`axum` + `rusqlite` + `rustls`（独立 crate `rustmail-tracker`，不拉入 `core`/`proto`/`ui`）。

---

## 3. 常用命令（Commands）

```bash
# 检查与构建
cargo check --workspace
cargo build --workspace
cargo build --release -p rustmail-ui

# 测试与静态检查
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# UI 启动与无头截图验收（无需显示服务器）
cargo run -p rustmail-ui
cargo run -p rustmail-ui -- --snap target/snap/m1_main.png
cargo run -p rustmail-ui -- --snap target/snap/m1_dark.png --scene dark
cargo run -p rustmail-ui -- --snap target/snap/m1_tracking.png --scene tracking

# 依赖边界校验
cargo tree -p rustmail-core | grep -E "rune|imap|smtp" && exit 1 || true
cargo tree -p rustmail-tracker | grep -E "rustmail-core|rustmail-ui|rune" && exit 1 || true

# 追踪服务端 Linux musl 静态交付（M5）
cargo build --release --target x86_64-unknown-linux-musl -p rustmail-tracker
```

### Linux GUI 运行时依赖说明
- `rune` 在 Linux 下通过 `dlopen` 运行时加载 `libwayland-client.so.0`、`libxkbcommon.so.0`、`libvulkan.so.1`（无 GPU 时可回退 `CpuPainter`），无需链接期 `-dev` 头文件。
- `--snap` 无头截图不依赖显示服务器。
- 交付型 Linux 服务端 `rustmail-tracker` 默认使用纯静态 `x86_64-unknown-linux-musl` 构建（`ldd` 显示 `not a dynamic executable`）。

---

## 4. Workspace 架构与模块边界（Project Structure & Architecture）

### 4.1 目录结构
```text
rustmail/
├── Cargo.toml                  # Workspace 定义 (resolver = "3", edition = "2024")
├── docs/
│   └── SPEC.md                 # 本规格活文档
└── crates/
    ├── tracking/               # rustmail-tracking: 追踪 DTO、HMAC 令牌、HTML 改写、DSN 退信解析
    ├── core/                   # rustmail-core: 领域模型、SQLite/FTS5、Blob、加密密钥库、MIME、
    │                           #   规则引擎、CRM、群发调度、导入导出与备份、IPC 契约
    ├── proto/                  # rustmail-proto: 邮箱预设表、IMAP/POP3/SMTP/OAuth2 实现
    │                           #   + 进程内 Mock 服务端（M2）
    ├── tracker-server/         # rustmail-tracker: 独立公网追踪服务端（axum + rusqlite）
    ├── ai/                     # rustmail-ai: 外部 AI MCP Server + 内置 LLM 写信/翻译/摘要
    └── ui/                     # rustmail-ui: Rune + rune-kit 跨平台桌面端 (Windows / macOS)
```

### 4.2 单向依赖约束
```text
rustmail-tracking   (纯协议契约/签名/改写/DSN，零 DB/UI/网络协议依赖)
     ▲                       ▲
     │                       └── rustmail-tracker (独立轻量服务端，不依赖 core/proto/ui)
rustmail-core       (零 UI 依赖，零网络协议库依赖)
     ▲
     ├── rustmail-proto  (实现 MailTransport / MailSyncClient trait)
     ├── rustmail-ai     (复走 core 队列与审批钩子)
     └── rustmail-ui     (唯一依赖 rune / rune-kit)
```

### 4.3 核心契约与异步通信
- **`MailSyncClient` / `MailTransport` trait**（`crates/proto`）：抽象目录拉取、增量邮件同步（`UIDVALIDITY`/`HIGHESTMODSEQ`/`UIDL`）、IDLE 推送、APPEND、SMTP 投递。
- **`MailBodyRenderer` 双层契约**（`crates/ui`）：
  - L1：清洗 HTML 后映射为 Rune 原生排版树，默认拦截远程图片并可一键显示。
  - L2：通过 `rune-window` 暴露的 `raw-window-handle = "0.6"` 在 Windows（WebView2）/ macOS（WKWebView）按需挂载严格 CSP、禁 JS、禁表单的只读沙箱子视图；无 WebView 或无头模式无缝降级至 L1。
- **`UiCommand` / `CoreEvent`**（`crates/core/src/ipc.rs`）：UI 单线程渲染与后台 `tokio` 运行时的唯一通道契约；同步进度按 50–100 ms 合并推送。
- **`KeyStoreBackend` trait**（`crates/core/src/vault.rs`）：抽象 OS 凭据库（Windows Credential Manager / macOS Keychain）托管主密钥，与手动 Argon2id 主密码解锁模式共存。

---

## 5. 畅邮 1:1 功能规格（Feature Specification）

### 5.1 界面 4 层映射（双端统一布局）
1. **最左功能导航轨（48px）**：账号头像 + 8 个模块入口（邮件、待办、通讯录 CRM、群发中心、追踪动态、AI 接入、附件管理、设置）。
2. **顶部多标签栏**：固定「邮箱」主标签 + 动态标签页（写邮件、精准分发预览、规则配置、AI 审批详情）+ 明/暗主题切换。
3. **三栏主工作区（嵌套 `SplitPane`）**：
   - **左栏**：顶部「写邮件」「收取」按钮；「搜索邮件夹」（今天未读 / 三天内未回复）；多账号文件夹树（已收/待发/已发/草稿/废纸篓/垃圾邮件/自定义夹 + `未读/总数` 徽标）。
   - **中栏**：搜索框（驱动 CJK 2-gram FTS5）+ 过滤（全部/未读/待办）+ 快捷动作（删除/已读/旗标）+ 时间分组邮件列表（未读蓝字高亮、日期星期、附件/旗标/追踪状态标、邮件大小）。
   - **右栏**：动作栏（全部回复/回复/转发/AI 助手/原文）；邮件头与附件条；已发邮件追踪状态条（点击展开互动时间线）；L1/L2 双层正文区（含远程图片拦截提示条）；底部折叠条「点击查看往来邮件」聚合历史往来与 CRM 备注。
4. **写邮件标签页**：收件人、主题、格式/附件/追踪工具栏与富文本编辑区（`TextArea` 显式 `.return_inserts_newline(true)`，M2 升级 `rune-edit` `Mark::Pill` 变量芯片与多签名）。

### 5.2 主流邮箱预设矩阵（`rustmail-proto`）
覆盖 QQ 个人邮箱、网易 163、腾讯企业邮、网易企业邮、阿里企业邮、Gmail、Outlook，按邮箱域名后缀自动填充 IMAP/POP3/SMTP 主机、端口、TLS 模式与认证方式（授权码 / OAuth2）。

### 5.3 核心快捷键（macOS 默认映射 `Cmd+*`，其余 `Ctrl+*`）
| 快捷键 | 动作 |
| --- | --- |
| `Ctrl/Cmd+N` | 新建写邮件标签页 |
| `Ctrl/Cmd+R` | 收取当前账号新邮件 |
| `Ctrl/Cmd+F` | 聚焦中栏搜索框 |
| `Ctrl/Cmd+Enter` | 发送当前邮件（写邮件页） |
| `Delete` | 移入废纸篓 |
| `M` | 切换已读 / 未读 |
| `S` | 切换旗标 / 待办 |

### 5.4 邮件追踪与反误报（M5）
- 发信时 `lol_html` 将 `<a href="http(s)://...">` 改写为 `https://<自定义追踪域名>/c/<hmac-token>`，在 `</body>` 前插入 `https://<自定义追踪域名>/o/<token>.gif`；跳过 `mailto:`/`tel:` 与退订链接。
- `/c/<token>` 仅接受经服务端密钥签名的目标 URL 或映射表查表，严禁任意 URL 拼接跳转（防开放重定向）。
- 剔除发信阈值内（默认 10s）发件人自身打开记录，识别邮件安全网关预扫描 UA，Apple Mail Privacy Protection（MPP）命中单独标记“可能为隐私代理预加载”。
- 客户端合并追踪服务端的**打开/点击**、IMAP 关联的**客户回复**、RFC 3464 DSN 解析的**退信**，统一按时间线展示。

### 5.5 客户群发与反风控（M4）
- 流程：导入 CSV/Excel -> 字段映射与变量/随机变量编译 -> 逐封预览（`1/N`）-> 持久化写入待发队列 -> 按账号限流投递。
- 任务与逐封状态先落盘 SQLite 再发送，支持崩溃续发与单封重试；账号维度令牌桶限速 + 随机抖动 + 每小时/每日配额 + 多账号轮询 + SMTP 4xx 指数退避与熔断。

### 5.6 外部 AI 接入（MCP，M6）
- 内置标准 MCP Server（`stdio` 与仅监听 `127.0.0.1` 的 Bearer Token 鉴权 Streamable HTTP），对接 Codex / WorkBuddy 等外部 Agent。
- 暴露工具：`list_accounts`、`search_emails`、`read_email`、`list_contacts`、`create_draft`、`preview_campaign`、`submit_send_approval`。
- 硬边界：外部 AI 发起的任何发信/群发均写入 `pending_ai_approvals` 经人工审阅确认后方可投递，全程记录 `ai_audit_logs`。

---

## 6. 数据库核心 Schema 与全文检索

### 6.1 核心表（SQLite WAL + `foreign_keys = ON`）
- **账号与目录**：`accounts`、`folders`
- **邮件与检索**：`messages`、`messages_fts`（FTS5 虚拟表）、`attachments`
- **组织与自动化**：`tags`、`message_tags`、`rules`、`saved_searches`
- **轻量 CRM**：`contacts`、`contact_groups`、`contact_notes`
- **写信与群发**：`signatures`、`templates`、`campaigns`、`campaign_recipients`
- **追踪与 AI**：`track_records`、`track_events`、`ai_audit_logs`、`pending_ai_approvals`

### 6.2 内容寻址 Blob（`crates/core/src/blob.rs`）
- 原始 `.eml` 与大附件按 SHA-256 存放在 `<root>/<hash[0..2]>/<hash>.zst`，`zstd` 压缩并通过同目录临时文件 + `rename` 原子落盘，天然去重。
- 读取时严格校验 64 位小写 hex 防止路径穿越，并重新校验 SHA-256 摘要，不匹配返回 `CoreError::IntegrityMismatch`。

### 6.3 中文全文检索（CJK 2-gram FTS5）
- `tokenize_for_fts`：ASCII/拉丁词转小写保留；连续 CJK 序列同时生成全部相邻 2-gram 与单字 token（兼容 1 字/2 字/多字查询）。
- `build_fts_query`：对称切词并使用 FTS5 双引号短语 + AND 拼接，转义特殊字符（`:`、`*`、`-`、`"`）防查询语法注入与报错。

---

## 7. 代码风格与 Rune UI 关键约束

- 边界错误集中在各 crate 的 `error.rs`，使用 `thiserror` 明确区分可恢复与致命错误；注释遵循 Why 原则。
- **Rust 安全边界**：`rustmail-ui` 顶层声明 `#![forbid(unsafe_code)]`。
- **作用域 `.key(...)`**：所有动态列表行、按钮、分栏、输入框显式设置唯一作用域 `.key(...)`，避免重绘丢失焦点与状态。
- **Flex 滚动约束**：Rune 中 `.grow(g)` 的 `flex-basis` 为 `0` 且默认 `flex-shrink: 0`；所有包含 `.scroll(...)` 的列容器及其全部中间祖先必须具备有界高度（`.h(..)` / `.h_full()`）并显式添加 `.min_h(0.0)`；单行文本截断配合 `.truncate()` 或 `.shrink()`。
- **编辑器换行**：`TextArea` 默认回车触发提交，写邮件正文编辑器必须显式配置 `.return_inserts_newline(true)`。
- **高频更新隔离**：同步进度与速率按 50–100 ms 节流合并推送，避免在纯进度更新帧重建整棵视图树。

---

## 8. 测试策略与工程边界

### 8.1 测试分层
| 层级 | 内容与方法 |
| --- | --- |
| 单元测试 | Blob 去重/完整性/防穿越、CJK 2-gram FTS5、Schema 幂等、Argon2id/AES-GCM 密钥库、GBK/GB18030 MIME 解析与构造往返、HMAC 追踪令牌、邮箱预设匹配 |
| 协议集成测试（M2） | 进程内 Mock IMAP/POP3/SMTP 服务端全离线收发、同步、断线重连 |
| 群发与追踪端到端（M4–M5） | 1000 封群发限速/续发/熔断；发信->打开/点击/退信->时间线聚合；`rustmail-tracker` musl 静态产物校验 |
| UI 无头回归 | `rune::Runtime` 脚本驱动交互断言 + `--snap` 关键视图 PNG 视觉验收 |

### 8.2 工程边界
- **Always**：提交前通过 `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace`；严格校验外部输入（文件路径/hash、FTS 查询、HTML 外链与追踪令牌）；凭据默认加密存储；`rustmail-tracker` 默认使用 `x86_64-unknown-linux-musl` 静态构建。
- **Ask first**：升级 `anomalyco/rune` 锁定 rev、引入大型新依赖、变更 SQLite 主 Schema 或 KDF/加密参数、放宽 AI 人工发信审批门禁。
- **Never**：引入 OpenSSL C 动态依赖；明文保存凭据/私钥/令牌；在 `rustmail-ui` 渲染线程执行网络/阻塞磁盘 I/O；允许外部 AI 绕过审批直接调用 SMTP。

---

## 9. 分期里程碑与 M1 任务清单（M1–M7）

### 9.1 总体路线
| 阶段 | 核心交付 | 验收门禁 |
| --- | --- | --- |
| **M1** | Workspace 骨架 + SQLite/FTS5（CJK 2-gram）+ Blob + Argon2id/AES-GCM 密钥库 + `mail-parser`/`mail-builder` + 畅邮 1:1 三栏主界面骨架 | `cargo test --workspace` 全绿；`rustmail-ui --snap` 三张关键视图 PNG 验收通过 |
| **M2** | `rustmail-proto`（IMAP/POP3/SMTP/OAuth2）+ 本地持久化/加密密钥库 + 后台 `tokio` Worker + 账号配置弹窗 + `rune-edit` 富文本写信器（附件/多签名/草稿） | **已完成**：4 组进程内 Mock 服务端全离线 E2E 全绿，25 项测试全绿，零 OpenSSL，3 张 M2 `--snap` 审视通过 |
| **M3** | 规则引擎、标签/待办、搜索邮件夹、附件中心、轻量 CRM、EML/MBOX/Foxmail/CSV 导入导出、备份还原、L1/L2 沙箱阅读层 | **已完成**：31 项测试全绿，规则动作/导入导出/ZIP 备份恢复（含 Zip-Slip 防护）/L1 复杂 EDM 表格渲染全绿，3 张 M3 `--snap` 审视通过 |
| **M4** | `CampaignEngine` 客户群发（群发单显、CSV/Excel 精准分发、变量芯片、逐封预览、限流/续发/熔断） | **已完成**：38 项测试全绿，1000 封压测（双账号轮询/421 退避熔断/550 永失败/崩溃续发/零重复）与 Mock SMTP E2E 全绿，`m4_campaigns.png` 审视通过 |
| **M5** | `rustmail-tracking` + `rustmail-tracker` 独立追踪服务端 + DSN 退信解析 + `timeline` 与追踪动态中心 | **已完成**：45 项测试全绿，追踪闭环 E2E 与 Axum HTTP E2E 全绿，`rustmail-tracker` `x86_64-unknown-linux-musl` 纯静态链接构建通过，2 张 M5 `--snap` 审视通过 |
| **M6** | `rustmail-ai` 外部 AI MCP Server + 人工发信审批流 + 内置 AI 写信/翻译/摘要 | **已完成**：50 项测试全绿（零警告），compile-time SMTP 防火墙校验通过，stdio/环回 HTTP MCP 与审批状态机 E2E 全绿，`m6_ai_center.png` 审视通过 |
| **M7** | 10 万封邮件滚动与检索压测、安全加固审查、Windows/macOS/Linux musl 打包配置 | **已完成**：57 项测试全绿（零警告），10 万封实测 `page0=0.48ms` / `pageMid=2.67ms` / `ftsRare=0.22ms` / `ftsCommon=28.37ms`，`tracker`（3.5M）与 `mcp`（3.7M）纯静态 `musl` 产物与打包配置就绪 |

### 9.2 M1 任务清单
- [x] **Task 1**：落盘 `docs/SPEC.md`
- [x] **Task 2**：初始化 6-crate Cargo Workspace 并校验依赖边界
- [x] **Task 3**：实现 `rustmail-core`（error/model/tokenizer/blob/db/vault/mime/ipc）与单测
- [x] **Task 4**：实现 `rustmail-tracking`、`rustmail-proto`、`rustmail-tracker`、`rustmail-ai` 基础契约与单测
- [x] **Task 5**：构建 `rustmail-ui` 1:1 三栏主界面（导航轨/多标签/三栏/搜索/追踪条/往来抽屉/写邮件页）与 `Runtime` 测试
- [x] **Task 6**：`fmt` / `clippy` / `test` 全绿与 `--snap`（`m1_main.png` / `m1_dark.png` / `m1_tracking.png`）人工审视

### 9.3 M2 MVP 完成清单
- [x] 纯 Rust + `rustls`（`ring`）依赖收敛与零 OpenSSL 校验
- [x] `rustmail-core` 持久化目录（`AppPaths`）、`FileKeyStore`（Unix `0600`）、`AccountConfig`/`AccountSecret`、`remote_uid` 幂等迁移与去重、签名/草稿 CRUD
- [x] `rustmail-proto` IMAP（字面量帧解析 + RFC 2971 `ID` + Modified UTF-7 + `APPEND`/`STORE`）、POP3（`UIDL` + `STLS` + 点反转义 + `DELE`）、SMTP（`STARTTLS` + `PLAIN`/`LOGIN`/`XOAUTH2` + 点转义）、OAuth2 PKCE + 回环 CSRF 校验、业务协调层 `service`
- [x] 4 组全离线 Mock 服务端集成测试（`crates/proto/tests/protocol_e2e.rs`）
- [x] `rustmail-ui` 后台 `tokio` Worker（`Waker` 唤醒）、持久化默认启动、`--demo`/`--snap` 演示模式、多账号侧栏与配置弹窗、`rune-edit` 富文本写信器（粗/斜/下划线/删除线/代码/蓝字/HTML 源码/签名/附件/草稿/回复引用）、全局快捷键（`Cmd/Ctrl+N`/`R`、`Delete`）
- [x] `fmt` / `clippy -D warnings` / 全量 25 项测试 / 依赖隔离 / 零 OpenSSL / `--snap`（`m2_main.png` / `m2_account_dialog.png` / `m2_compose.png`）全部通过

### 9.4 M3 完成清单
- [x] 邮件规则引擎（`crates/core/src/rules.rs`：`All`/`Any` 条件匹配、优先级排序、启停开关、收信入库自动执行及手动重跑收件箱规则）
- [x] 标签、待办、自定义搜索邮件夹与附件管理中心（检索 + 导出），往来抽屉关联最新 CRM 跟进备注
- [x] 轻量 CRM 双栏视图（联系人增改查、分组、跟进备注、往来邮件聚合、中英文表头 CSV 导入导出）
- [x] 导入导出与备份还原（`io_port.rs`：EML / MBOX / Foxmail `.box` / CSV；`backup.rs`：`VACUUM INTO` + `zip(zstd)` 去重打包、SHA-256 校验与 Zip-Slip 防护）
- [x] L1/L2 双层 HTML 清洗与渲染（`html.rs`：XSS 标签剥离、远程图片拦截、EDM 表格/引用/按钮提取；`renderer.rs`：L1 原生排版 + L2 严格 CSP 只读 HTML 沙箱导出，桌面 WebView2/WKWebView 待接入）
- [x] `fmt` / `clippy -D warnings` / 全量 31 项测试 / 依赖隔离 / 零 OpenSSL / `--snap`（`m3_main.png` / `m3_crm.png` / `m3_settings.png`）全部通过

### 9.5 M4 完成清单
- [x] 依赖引入：`calamine 0.41`（纯 Rust `.xlsx`/`.xls`/`.xlsb`/`.ods` 读取，复用 `zip 9`，零 C/OpenSSL）
- [x] 领域与调度（`crates/core/src/campaign.rs`）：`CampaignMode`/`CampaignStatus`/`RecipientStatus`、BOM CSV/TSV/Excel 读取与自动邮箱列检测、去重校验、单遍 `{{var|fallback}}` + 确定性 `{a|b}` 随机文案编译、时钟可注入 `AccountPoolScheduler`（令牌桶、小时/日配额、多账号轮询、4xx 指数退避、连续失败/认证异常熔断）
- [x] SQLite 持久化队列（`crates/core/src/db.rs`）：`migrate_campaign_recipients` 幂等迁移、事务批量入队、`claim_next_due_recipient` 原子认领、`recover_interrupted_recipients` 崩溃恢复、失败重试与演示任务种子
- [x] 异步执行器与测试（`crates/proto/src/campaign.rs`、`crates/proto/tests/campaign_e2e.rs`）：`ProtoError::SmtpReply` 精确分类、先获配额再认领防孤儿任务、1000 封模拟压测（含崩溃续发、熔断切换、零重复）与真实 TCP Mock SMTP 单显端到端测试
- [x] 后台 Worker 与群发中心 UI（`crates/ui/src/{worker,state,view,main}.rs`）：`StartCampaign`/`PauseCampaign` 非阻塞取消、双栏群发工作室（模式切换、限流/配额、多账号轮询、表格/CRM/手工导入、变量芯片、`1/N` 实时预览、队列启停与单条/批量重试）及 `Runtime` 交互测试
- [x] `fmt` / `clippy -D warnings` / 全量 38 项测试 / 依赖隔离 / 零 OpenSSL / `--snap`（`m4_campaigns.png`）全部通过

### 9.6 M5 完成清单
- [x] `rustmail-tracking`（`rewrite.rs`/`filter.rs`/`dsn.rs`/`lib.rs`）：纯 Rust HTML 链接改写（跳过 `mailto:`/`tel:`/`#`/退订链接，解码 `&amp;`，`</body>` 前注入 1×1 GIF）、反误报分类器（10s 内自读过滤、安全网关 UA 屏蔽、Apple MPP/Google Image Proxy 识别）、RFC 3464/中文退信解析与共享 DTO
- [x] 独立 `rustmail-tracker` Axum 0.8 服务端（`crates/tracker-server/src/{lib,main}.rs`、`tests/tracker_http.rs`）：`/healthz`、`/o/{token}`（43B 透明 `GIF89a` + `no-store`）、`/c/{token}`（HMAC 校验防开放重定向 + `302`）、Bearer 常量时间鉴权 `/api/v1/tracks` & `/api/v1/events?since=` 游标分页；支持 `x86_64-unknown-linux-musl` `static-pie linked` 纯静态交付
- [x] 客户端闭环集成（`crates/core/src/{db,ipc}.rs`、`crates/proto/src/{tracking,service}.rs`、`crates/proto/tests/tracking_e2e.rs`）：`app_settings` 配置与游标持久化、事件幂等去重、发信前追踪改写与远程注册、入站回复（`In-Reply-To`）与 DSN 退信关联、完整闭环 E2E 验证
- [x] 后台 Worker 与追踪动态中心 UI（`crates/ui/src/{worker,state,view,main}.rs`）：`SyncTrackingEvents` 拉取、服务端配置卡片、6 项 KPI 统计、已追踪邮件列表、统一互动时间线与「可能为隐私代理预加载」橙色标签、`tracking_center` 场景与 `Runtime` 测试
- [x] `fmt` / `clippy -D warnings` / 全量 45 项测试 / `musl` 静态产物 / 依赖隔离 / 零 OpenSSL / `--snap`（`m5_tracking_center.png` / `m5_tracking_timeline.png`）全部通过

### 9.7 M6 完成清单
- [x] 编译期安全防火墙：`rustmail-ai` 仅依赖 `rustmail-core`，零 `rustmail-proto` 依赖，结构性杜绝 MCP 工具绕过审批直连 SMTP
- [x] 核心模型与原子审批状态机（`crates/core/src/{model,db,ipc}.rs`）：`AiApprovalStatus`/`PendingAiApproval`/`AiAuditLog`/`AiSettings` 持久化，严格限制 `pending -> approved|rejected` 与 `approved -> sent|failed`（防重放双发），预置演示审批单与审计日志
- [x] MCP Server 与独立 CLI（`crates/ai/src/{mcp,http,bin/rustmail_mcp}.rs`）：`stdio` + 仅限环回地址（`ip.is_loopback()` 强校验，拒绝 `0.0.0.0`/LAN）+ Bearer 常量时间鉴权 HTTP `/mcp`，暴露 7 个工具（零凭据泄露，每次调用必写 `ai_audit_logs`）
- [x] 内置 AI 助手（`crates/ai/src/assistant.rs`）：支持 OpenAI 兼容 `/chat/completions`（摘要/回复草稿/中英互译/商务润色），未配置远程 Key 时自动降级本地离线辅助
- [x] 后台 Worker 与 AI 中心 UI（`crates/ui/src/{worker,state,view,main}.rs`）：启停环回 HTTP MCP、待审批发信队列（批准并发送/拒绝）、内置 AI 助手与审计日志卡片、`ai_center` 场景与 `Runtime` 测试
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 50 项测试 / 全工作区依赖边界与零 OpenSSL / `--snap`（`m6_ai_center.png`）全部通过

### 9.8 M7 完成清单（v1.0 收口）
- [x] 敏感设置落盘加密（`crates/core/src/db.rs`、`crates/proto/src/service.rs`、`crates/ui/src/{worker,state}.rs`）：`tracker_config`（含 Bearer Token/HMAC 密钥）与 `ai_settings`（含 MCP Token/LLM Key）统一经 `vault` AES-256-GCM 加密封装（`vault:v1:`），兼容旧版明文 JSON 升级读取
- [x] 10 万封邮件索引、分页窗口与实测基准（`crates/core/tests/scale_100k.rs`）：新增 3 条复合/查表索引与 `LIMIT/OFFSET` 分页接口，`search_messages` 上限 200 条；`--release` 实测 `N=100000`：`insert=1028.1ms`、`count=3.26ms`、`page0=0.48ms`、`pageMid=2.67ms`、`unread=0.59ms`、`ftsRare=0.22ms`、`ftsCommon=28.37ms`（200 条）、`msgIdLookup=0.029ms`
- [x] 安全加固回归测试（`crates/core/tests/security_hardening.rs`）：覆盖密文落盘与错误密钥拒解、Blob 路径穿越与篡改检测、HTML XSS 剥离与严格 CSP、FTS5 语法注入中和及 AI 审批防重放
- [x] UI 分页栏与全量快捷键（`crates/ui/src/{state,view,main}.rs`）：补齐 `Ctrl/Cmd+F`、`Ctrl/Cmd+Enter`、`M`、`S` 及列表底部分页条（`>100` 封自动显示），新增 `keyboard_shortcuts_and_virtual_list_pagination` 回归
- [x] Release 优化与跨平台交付配置：`Cargo.toml` `[profile.release]`（`lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`）、`packaging/macos/Info.plist`、`packaging/windows/rustmail.manifest`、`packaging/build-linux-musl.sh`、`packaging/README.md` 与 `.github/workflows/ci-release.yml`
- [x] 双 `musl` 静态交付产物验证：`dist/linux-musl/rustmail-tracker`（3.5 MB，`static-pie linked`，`stripped`）与 `dist/linux-musl/rustmail-mcp`（3.7 MB，`static-pie linked`，`stripped`）均已生成 `SHA256SUMS.txt`
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 57 项测试 / 依赖边界与零 OpenSSL / `--snap`（`m7_final.png`）全部通过

### 9.9 v1.1 生产体验补齐与技术债清零
- [x] 系统原生凭据库（`windows-native` / `apple-native` `keyring` 按平台条件编译，零 Linux/musl 依赖）+ 跨平台手动主密码锁定/解锁模式（Argon2id + AES-256-GCM 封装 `master.key.enc` 与锁定界面）
- [x] 邮件模板库 CRUD、多账号发件箱切换、草稿续编（`reader/edit-draft`）、阅读器附件一键导出、安全 `cid:` 内嵌光栅图片替换（拒绝 SVG XSS）
- [x] 后台自动定时同步调度器（默认 5 分钟，`0` 关闭，设置页实时热更新）
- [x] 仓库卫生收口（`.gitignore`、`README.md`），清理全部 `shortcut:` 临时债务注释

### 9.10 v1.2 协议实时推送、OAuth2 闭环与高频效率增强
- [x] IMAP `IDLE`（RFC 2177）与断线指数退避重连（`crates/proto/src/imap.rs`、`service.rs`、`crates/ui/src/worker.rs`）：`idle_wait` 保留半行缓冲跨超时分片并以 `DONE` 优雅退出；`sync_account_to_db_with_retry` 仅重试 `ProtoError::Connection`；后台 `IDLE` 监听任务在 `* N EXISTS/RECENT/EXPUNGE` 时立即触发增量同步，故障按 `5s -> 60s` 指数退避；`idle_once_for_account` 接收 `&Path` 确保跨线程 `Send`
- [x] OAuth2 自动续期与账号弹窗授权流程（`crates/core/src/{model,db,ipc}.rs`、`crates/proto/src/{oauth,service}.rs`、`crates/ui/src/{worker,main,state,view}.rs`）：`AccountConfig.oauth_client_id`（`#[serde(default)]` 向后兼容）；`refresh_oauth_secret_if_needed` 在无 `&MailDb` 跨 `.await` 的前提下刷新过期令牌并经 `vault` 重新加密落盘；账号弹窗支持 `密码/授权码` 与 `OAuth2` 双模式切换（Gmail/Outlook 提供商预设、Client ID、环回 PKCE 浏览器授权、`CoreEvent::OAuthBrowserUrl` 调用 `tx.open_url`）
- [x] 日常收发高频效率增强（`crates/ui/src/{state,view}.rs`）：邮件列表排序切换（`↓时间` / `↑时间` / `↓大小`）、非嵌套兄弟复选框多选 + 全选 + 批量标记已读/旗标/删除、侧栏新建自定义文件夹（`sidebar/new-folder-input` + `sidebar/new-folder-add`）及阅读器分片换行的文件夹移动栏（`reader/move-toggle` + `reader/move-to/{id}`）
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 64 项测试 / 依赖边界与零 OpenSSL / `musl` 静态构建 / `--snap`（`v1_2_main.png`、`v1_2_oauth_dialog.png`）全部通过

### 9.11 v1.3 远端写回、定时发送/密送与设置 CRUD
- [x] IMAP 远端写回（`crates/proto/src/{imap,service}.rs`、`crates/ui/src/worker.rs`）：支持 RFC 6851 `UID MOVE`（不支持时自动回退 `UID COPY` + `UID STORE \Deleted` + `EXPUNGE`）、Modified UTF-7 `CREATE` 远端文件夹并回写 `folders.remote_name`、以及 `empty_mailbox` 清空远端废纸篓
- [x] OAuth2 可选 `client_secret`（`AccountSecret.oauth_client_secret`，AES-256-GCM 加密存储并随 `exchange_code` / `refresh_access_token` 按需传递）
- [x] 密送 `BCC`（仅写入 SMTP `RCPT TO` 信封，绝不泄露到 RFC 5322 邮件头）与持久化定时发送（`scheduled_sends` 表 + `待发邮件` Outbox 队列、原子 `claim_due_scheduled_sends` 防重发、15s 后台定时投递及阅读器 `取消定时`）
- [x] 文件夹卫生与设置 CRUD：列表 `全部已读`、`清空废纸篓`、自定义文件夹安全删除（邮件自动移回已收邮件，兄弟 `×` 控件无嵌套 `on_press`）；账号编辑弹窗（保留原密码）、签名管理与标签管理 CRUD
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 67 项测试 / 依赖边界与零 OpenSSL / `musl` 静态构建 / `--snap`（`v1_3_main.png`、`v1_3_compose.png`、`v1_3_settings.png`）全部通过

### 9.12 v1.4 会话视图、写信完善、三段待办中心与设置打磨
- [x] 核心查询与 `References` 头（`crates/core/src/{mime,db}.rs`）：`build_raw_email` 回复时同时写入 `In-Reply-To` 与 `References`；新增 `list_thread_messages`、`list_flagged_messages`、`list_pending_scheduled_sends` 与 `set_default_signature`
- [x] 会话视图与阅读器线程条（`crates/ui/src/{state,view}.rs`）：列表新增 `列表/会话` 切换与 `N封` 计数角标；阅读器头部上方渲染 `同一会话` 切换条（按 4 项换行）；`reader/move-picker` 移入 `reader/scroll` 首部避免与会话条重叠
- [x] 写信与侧栏完善：`全部回复` 合并 `To`/`Cc` 并去重剔除自己与发件人；`转发` 携带非内联原附件（演示模式带占位字节回退）；默认签名新建写信自动插入；侧栏自定义搜索邮件夹新增兄弟 `×` 删除按钮
- [x] 三段待办中心与设置打磨：`待办` 模块拆为 `已标旗待办`（一键完成）/ `三天内未回复`（一键回复）/ `定时待发队列`（一键取消）；设置页签名预览改用 `strip_html_tags` 去除 `<p>` 标签、新增 `默认`/`设为默认` 切换，标签列表按 5 个分片换行
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 69 项测试 / 依赖边界与零 OpenSSL / `musl` 静态构建 / `--snap`（`v1_4_main.png`、`v1_4_todo.png`、`v1_4_settings.png`）全部通过

### 9.13 v1.5 SQL 会话分页、主题持久化、键盘导航与 CRM/规则补完
- [x] SQLite 窗口函数会话分页（`crates/core/src/db.rs`、`tests/scale_100k.rs`）：新增复合索引 `idx_messages_folder_thread_sent`、`count_threads_in_folder` 与 `list_threads_in_folder_page`（`ROW_NUMBER()` + `COUNT(*) OVER (PARTITION BY thread_id)`），文件夹会话模式直走 SQL 分页
- [x] 主题持久化与 `J`/`K` 键盘导航：`app_settings` key `ui_dark_theme` 持久化明/暗主题切换；收件箱支持 `J`/`K` 上下切换邮件
- [x] CRM 完整 CRUD 与分组筛选：新增分组筛选芯片（`crm/group-all`、`crm/group/{id}`）、联系人原地编辑（`crm/contact-edit` + `保存/更新`）与删除（`crm/contact-delete`）
- [x] 灵活规则动作：设置页新增 `动作：` 循环切换（`自动打标` / `标为已读` / `标为旗标` / `移入垃圾箱`）
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 71 项测试 / 依赖边界与零 OpenSSL / `musl` 静态构建 / `--snap`（`v1_5_crm.png`、`v1_5_dark.png`）全部通过

### 9.14 v1.6 10万会话分页优化与原生 L2 WebView2/WKWebView 嵌入
- [x] SQL 会话分页 533× 提速（`crates/core/src/db.rs`）：将双窗口函数 CTE 改为有序索引流式扫描 + 覆盖索引单会话计数，10 万封邮件 `--release` 实测 `threads: count=5.34ms, page0=0.52ms`（较 v1.5 的 `277.36ms` 显著下降）；补充 `offset`/`DateAsc`/`SizeDesc` 单测断言
- [x] 原生 L2 WebView2（Windows）/ WKWebView（macOS）只读沙箱宿主（`crates/ui/Cargo.toml`、`crates/ui/src/l2_webview.rs`）：按平台条件编译引入 `wry 0.58`（`default-features = false`，Linux/musl 零 GTK/WebKit2GTK 依赖、零 OpenSSL），通过 `rune::NativeView` 挂载子视图（`#![forbid(unsafe_code)]`），强制禁 devtools、无痕模式、`1.9MB` 内联上限、严格导航白名单（拦截 `http(s)` 转系统浏览器，阻断 `javascript:`/`file:`/`vbscript:` 等危险协议）与弹窗拦截
- [x] 阅读器 L2 切换与无缝 L1 降级（`crates/ui/src/{renderer,state,view,main}.rs`）：复杂 EDM 邮件提供 `L2 沙箱视图` / `切回 L1 安全排版` 与 `导出 HTML` 双按钮，模态框开启时 Rune 自动隐藏原生子视图，Linux/无头环境自动无缝降级 L1 排版并提示
- [x] `fmt` / `clippy -D warnings`（零警告）/ 全量 73 项测试 / 依赖边界（含 Linux 零 `wry`、零 OpenSSL）/ `musl` 静态构建 / `--snap`（`v1_6_l2_fallback.png`）全部通过

### 9.15 风险与缓解矩阵
| 风险 | 影响 | 缓解策略 |
| --- | --- | --- |
| `anomalyco/rune` 处于 pre-1.0 活跃开发期 | 高 | 精确锁定 rev，升级前单独走 `--snap` 回归 |
| L2 WebView 子窗口跨平台裁剪与焦点穿透 | 中 | M3 实测 Windows WebView2 / macOS WKWebView，无 WebView 或无头无缝降级 L1 |
| Linux 无头环境缺少中文字体导致 `--snap` 豆腐块 | 中 | 实测系统字体配置，必要时指定字体栈或安装开源中文字体 |
| 国内邮箱畸形编码头与 `GB18030` 兼容 | 中 | 依赖 `mail-parser` 并补充手工构造的 `GBK`/`GB18030` 样本单测 |
| 邮件追踪像素触发安全网关预扫描误报 | 中 | 剔除发信阈值内自读，识别网关 UA 与 Apple MPP 代理 |
