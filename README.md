# RustMail

个人 / 小团队自托管单二进制 Web 邮箱客户端。部署仅需 **1 个 `musl` 静态可执行文件 + 1 份 YAML 配置**，内置 SQLite WAL + FTS5 中文全文检索与嵌入式 Vue 3.5 前端，无需外部数据库与运行时。

## 技术架构

| 层 | 组件 | 职责 |
| --- | --- | --- |
| 服务端 | `crates/server` (`rustmail`) | Rust 2024 + Tokio + Axum 0.8 + Hyper 1 + Rustls + `serde-saphyr` YAML + `include_dir!` 嵌入前端产物 |
| 协议层 | `crates/proto` | 纯 Rust + `rustls` IMAP（`IDLE`/退避重连/`UID MOVE`/`CREATE`）/POP3/SMTP/OAuth2 PKCE、群发发送器 |
| 核心层 | `crates/core` | SQLite WAL + FTS5（CJK 2-gram）、Blob 去重、Argon2id + AES-256-GCM 凭据库、安全 HTML 清洗（明暗主题）、CRM、规则、群发队列、备份还原 |
| 追踪层 | `crates/tracking` / `crates/tracker-server` | HMAC-SHA256 打开/点击追踪（已内置挂载于 `/o/{token}` 与 `/c/{token}`，亦可独立部署） |
| AI / MCP | `crates/ai` | 外部 AI MCP JSON-RPC（人工审批硬门禁 + 审计日志）、内置 AI 写作助手 |
| 前端 | `frontend/` | Vue 3.5 + TypeScript + Vite + Tailwind CSS v3 + Pinia + Vue Router（`atoms/` + `molecules/` + `styles.css`） |

## 快速启动

```bash
# 1. 生成默认 YAML 配置
./rustmail --init-config config.yaml

# 2. 注入禾令奇互联 OAuth 2.0 环境变量并启动（加 --demo 可注入演示数据）
export OAUTH_ISSUER=https://connect.helingqi.com
export OAUTH_CLIENT_ID=<your_client_id>
export OAUTH_CLIENT_SECRET=<your_client_secret>
export OAUTH_REDIRECT_URI=https://mail.example.com/api/v1/auth/oauth/callback
export OAUTH_SCOPE=user.read
./rustmail --config config.yaml
```

可选环境变量：`OAUTH_ADMIN_UIDS`（逗号分隔管理员 UID）、`OAUTH_ALLOWED_UIDS`（留空则开放所有 Connect 用户，数据按 `owner_user_id` 隔离）。

## 开发与静态构建

```bash
# 构建前端并运行类型检查
cd frontend && npm ci && npm run typecheck && npm run build

# Rust 校验与测试
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 一键构建 Linux x86_64 musl 纯静态二进制
bash packaging/build-linux-musl.sh
```
