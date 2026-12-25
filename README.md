# RustMail · 畅邮

纯 Rust 跨平台桌面邮箱客户端，面向 Windows 与 macOS 保持一致的四层工作区布局骨架（左导航轨 + 多标签栏 + 三栏主工作区 + 富文本写邮件），零 OpenSSL C 动态依赖。

## Workspace 架构

| Crate | 职责 | 边界 |
| --- | --- | --- |
| `crates/tracking` | HMAC-SHA256 追踪令牌、纯 Rust HTML 改写、反误报分类、RFC 3464 DSN 退信解析 | 零 DB/UI/网络协议依赖 |
| `crates/core` | 领域模型、SQLite WAL + FTS5（CJK 2-gram）、Blob 去重、Argon2id/AES-256-GCM 密钥库与 OS Keyring、MIME、规则引擎、CRM、群发队列与调度、备份还原、安全 HTML 清洗 | 零 UI/`tokio`/网络协议依赖 |
| `crates/proto` | 邮箱预设表、纯 Rust + `rustls` IMAP（`IDLE`/退避重连/`UID MOVE`/`CREATE`/清空废纸篓）/POP3/SMTP（含信封 `BCC`）/OAuth2（含自动续期与可选 `client_secret`）、群发异步执行器、追踪闭环与 Mock E2E | 依赖 `core` + `tracking` |
| `crates/tracker-server` | 独立公网邮件追踪服务端（Axum 0.8 + SQLite），支持 `musl` 纯静态交付 | 仅依赖 `tracking` |
| `crates/ai` | 外部 AI MCP Server（`stdio` + 仅限 `127.0.0.1` 环回 Bearer HTTP）、人工审批硬门禁、内置 AI 助手与 `rustmail-mcp` CLI | 仅依赖 `core`，**零 `proto` 依赖** |
| `crates/ui` | 基于 `anomalyco/rune` + `rune-kit` 的桌面端（`#![forbid(unsafe_code)]`，含 L1/L2 原生 WebView2/WKWebView 沙箱宿主与 Linux L1 降级、SQL 会话分页、主题持久化、`J`/`K` 导航、CRM CRUD、三段待办中心、群发/追踪/AI 工作台与设置 CRUD） | 唯一依赖 UI 框架 |

## 常用命令

```bash
# 运行桌面端（--demo 启动内存演示数据）
cargo run -p rustmail-ui
cargo run -p rustmail-ui -- --demo

# 全量校验与测试
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test

# 10 万封邮件 --release 基准压测
RUSTMAIL_BENCH_COUNT=100000 cargo test --release -p rustmail-core --test scale_100k -- --nocapture

# 构建 Linux 纯静态二进制（rustmail-tracker & rustmail-mcp）
bash packaging/build-linux-musl.sh
```

更多规格、架构决策与里程碑记录见 [docs/SPEC.md](docs/SPEC.md)，打包与 `systemd` 部署指南见 [packaging/README.md](packaging/README.md)。
