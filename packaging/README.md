# RustMail 单二进制部署指南

产物位于 `dist/linux-musl/`：
- `rustmail`：`x86_64-unknown-linux-musl` 纯静态链接二进制（已内嵌 Vue 3.5 前端）
- `config.example.yaml`：配置模板
- `SHA256SUMS.txt`：SHA-256 校验值

## systemd 示例

```ini
[Unit]
Description=RustMail Self-Hosted Webmail
After=network.target

[Service]
Type=simple
WorkingDirectory=/opt/rustmail
ExecStart=/opt/rustmail/rustmail --config /opt/rustmail/config.yaml
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
```

建议在 Nginx / Caddy 后以 HTTPS 反向代理至 `127.0.0.1:8080`，并在 `config.yaml` 中设置 `server.public_base_url` 与 `server.trust_proxy: true`。也可直接配置 `server.tls.cert_file` / `key_file` 由 Rustls 原生终止 HTTPS。
