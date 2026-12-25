# RustMail 交付与打包说明

## 1. Linux 纯静态服务端与 MCP CLI（`x86_64-unknown-linux-musl`）

```bash
bash packaging/build-linux-musl.sh
```

产物位于 `dist/linux-musl/`：
- `rustmail-tracker`：公网邮件追踪服务端（零 GLIBC/OpenSSL 动态依赖）。
- `rustmail-mcp`：外部 AI MCP Server（支持 `--stdio` 与仅限 `127.0.0.1` 的 `--http`）。
- `SHA256SUMS.txt`：产物校验和。

### `rustmail-tracker` `systemd` 示例

```ini
[Unit]
Description=RustMail Tracking Server
After=network.target

[Service]
Type=simple
User=rustmail
Environment=TRACKER_BIND=127.0.0.1:8090
Environment=TRACKER_DB_PATH=/var/lib/rustmail-tracker/tracker.db
Environment=TRACKER_SECRET=请替换为高熵随机密钥
Environment=TRACKER_API_TOKEN=请替换为高熵Bearer令牌
Environment=TRACKER_GRACE_SECS=10
ExecStart=/usr/local/bin/rustmail-tracker
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

公网暴露请置于 Caddy/Nginx HTTPS 反向代理之后。

## 2. Windows 桌面端

```powershell
cargo build --release -p rustmail-ui
```

将 `target\release\rustmail-ui.exe` 与 `packaging\windows\rustmail.manifest` 配套分发（支持 PerMonitorV2 DPI 与 UTF-8）。如需安装程序，可搭配 WiX 或 Inno Setup 封装并启用代码签名。

## 3. macOS 桌面端（`.app` Bundle）

```bash
cargo build --release -p rustmail-ui
mkdir -p dist/RustMail.app/Contents/MacOS
cp target/release/rustmail-ui dist/RustMail.app/Contents/MacOS/
cp packaging/macos/Info.plist dist/RustMail.app/Contents/Info.plist
```

分发前请使用 `codesign` 与 `xcrun notarytool` 完成签名与公证。
