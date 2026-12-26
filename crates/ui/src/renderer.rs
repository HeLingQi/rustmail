use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use rune::{Color, El, col, el, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use rustmail_core::html::{HtmlBlock, SanitizedHtml, inline_cid_images};
use uuid::Uuid;

use crate::state::AppState;
use crate::theme::MailPalette;

/// L2 sandbox preview host (writes a strict-CSP, script-free HTML document with safe inline `cid:` raster images).
pub fn l2_native_webview_supported() -> bool {
    crate::l2_webview::L2WebViewHost::is_native_supported()
}

pub fn export_sandbox_preview_with_cids(
    sanitized: &SanitizedHtml,
    message_id: &str,
    cid_map: &HashMap<String, (String, Vec<u8>)>,
) -> Result<PathBuf, String> {
    let safe_id: String = message_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let dir = std::env::temp_dir().join("rustmail-l2-sandbox");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = if safe_id.is_empty() {
        Uuid::new_v4().to_string()
    } else {
        safe_id
    };
    let path = dir.join(format!("{name}.html"));
    let doc = inline_cid_images(&sanitized.sandbox_document, cid_map);
    fs::write(&path, doc.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

pub fn open_in_os_viewer(path: &Path) {
    let _ = rune::open_path(path);
}

pub fn render_l1_html(
    sanitized: &SanitizedHtml,
    show_remote_images: bool,
    show_l2_bar: bool,
    p: &MailPalette,
) -> El {
    let mut wrap = col().key("reader/l1-html").w_full().gap(8.0);

    if sanitized.blocked_remote_images > 0 || show_remote_images {
        let banner_text = if show_remote_images {
            "已允许在安全视图中引用远程图片（脚本与表单仍被严格拦截）".to_owned()
        } else {
            format!(
                "已拦截 {} 张外部远程图片（L1 原生安全模式，防止发件人追踪）",
                sanitized.blocked_remote_images
            )
        };
        wrap = wrap.child(
            row()
                .key("reader/remote-img-banner")
                .w_full()
                .px(12.0)
                .py(5.0)
                .gap(8.0)
                .center_y()
                .radius(5.0)
                .fill(p.warn_bg)
                .border(1.0, p.warn_border)
                .child(
                    text(banner_text)
                        .font(p.small_font)
                        .color(p.warn_fg)
                        .grow(1.0)
                        .wrap(),
                )
                .child(
                    Button::new(if show_remote_images {
                        "重新拦截"
                    } else {
                        "显示远程图片"
                    })
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppState| s.toggle_remote_images())
                    .build(&p.kit)
                    .key("reader/toggle-remote-img"),
                ),
        );
    }

    if show_l2_bar && sanitized.is_complex_edm {
        wrap = wrap.child(
            row()
                .w_full()
                .px(10.0)
                .py(5.0)
                .gap(8.0)
                .center_y()
                .radius(4.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    text("L1 结构化安全排版 · 检测到复杂 EDM/表格内容")
                        .font(p.tiny_font)
                        .color(p.text_muted)
                        .grow(1.0),
                )
                .child(
                    Button::new("L2 沙箱视图")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.toggle_l2_embedded())
                        .build(&p.kit)
                        .key("reader/l2-inline-toggle"),
                )
                .child(
                    Button::new("导出 HTML")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(|s: &mut AppState| s.open_l2_sandbox_preview())
                        .build(&p.kit)
                        .key("reader/l2-sandbox-btn"),
                ),
        );
    }

    for (idx, block) in sanitized.blocks.iter().enumerate() {
        match block {
            HtmlBlock::Heading { level, text: t } => {
                if *level == 1 {
                    wrap = wrap.child(
                        col()
                            .key(format!("l1/h1/{idx}"))
                            .w_full()
                            .px(16.0)
                            .py(12.0)
                            .gap(4.0)
                            .radius(8.0)
                            .fill(p.hero_top)
                            .child(
                                text(t.clone())
                                    .font(p.hero_font)
                                    .color(Color::srgb(0xFFFFFF))
                                    .wrap(),
                            ),
                    );
                } else {
                    wrap = wrap.child(
                        text(t.clone())
                            .font(p.title_font)
                            .color(p.text_primary)
                            .wrap(),
                    );
                }
            }
            HtmlBlock::Paragraph(t) => {
                wrap = wrap.child(
                    text(t.clone())
                        .font(p.body_font)
                        .color(p.text_primary)
                        .wrap(),
                );
            }
            HtmlBlock::Quote(t) => {
                wrap = wrap.child(
                    row()
                        .key(format!("l1/quote/{idx}"))
                        .w_full()
                        .px(12.0)
                        .py(8.0)
                        .radius(4.0)
                        .fill(p.surface_alt)
                        .border_sides([0.0, 0.0, 0.0, 3.0], p.accent)
                        .child(
                            text(t.clone())
                                .font(p.ui_font)
                                .color(p.text_secondary)
                                .wrap(),
                        ),
                );
            }
            HtmlBlock::ListItem {
                ordered,
                index,
                text: t,
            } => {
                let bullet = if *ordered {
                    format!("{index}.")
                } else {
                    "•".into()
                };
                wrap = wrap.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .pl(8.0)
                        .child(text(bullet).font(p.ui_bold).color(p.unread_fg))
                        .child(
                            text(t.clone())
                                .font(p.body_font)
                                .color(p.text_primary)
                                .grow(1.0)
                                .wrap(),
                        ),
                );
            }
            HtmlBlock::Table { rows } => {
                let mut table = col()
                    .key(format!("l1/table/{idx}"))
                    .w_full()
                    .radius(6.0)
                    .border(1.0, p.divider);
                for (r_idx, cells) in rows.iter().enumerate() {
                    let is_header = r_idx == 0;
                    let mut tr = row()
                        .w_full()
                        .fill(if is_header { p.surface_alt } else { p.surface })
                        .border_sides(
                            if r_idx > 0 {
                                [1.0, 0.0, 0.0, 0.0]
                            } else {
                                [0.0; 4]
                            },
                            p.divider,
                        );
                    for (c_idx, cell) in cells.iter().enumerate() {
                        tr = tr.child(
                            el().grow(1.0)
                                .min_w(0.0)
                                .px(10.0)
                                .py(7.0)
                                .border_sides(
                                    if c_idx > 0 {
                                        [0.0, 0.0, 0.0, 1.0]
                                    } else {
                                        [0.0; 4]
                                    },
                                    p.divider,
                                )
                                .child(
                                    text(cell.clone())
                                        .font(if is_header { p.ui_bold } else { p.small_font })
                                        .color(if is_header {
                                            p.text_primary
                                        } else {
                                            p.text_secondary
                                        })
                                        .wrap(),
                                ),
                        );
                    }
                    table = table.child(tr);
                }
                wrap = wrap.child(table);
            }
            HtmlBlock::LinkButton { label, href } => {
                wrap = wrap.child(
                    row().w_full().child(
                        row()
                            .px(16.0)
                            .py(9.0)
                            .radius(6.0)
                            .fill(p.accent)
                            .label(href.clone())
                            .child(
                                text(label.clone())
                                    .font(p.ui_bold)
                                    .color(Color::srgb(0xFFFFFF)),
                            ),
                    ),
                );
            }
            HtmlBlock::ImageCard { alt, src, blocked } => {
                let caption = if *blocked {
                    format!("已拦截远程图片：{alt}")
                } else {
                    format!("远程图片已允许加载：{alt}（{src}）")
                };
                wrap = wrap.child(
                    row()
                        .key(format!("l1/img/{idx}"))
                        .w_full()
                        .px(12.0)
                        .py(6.0)
                        .gap(8.0)
                        .center_y()
                        .radius(6.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.divider)
                        .child(text(caption).font(p.small_font).color(p.text_muted).wrap()),
                );
            }
            HtmlBlock::Divider => {
                wrap = wrap.child(el().w_full().h(1.0).fill(p.divider));
            }
        }
    }

    wrap
}
