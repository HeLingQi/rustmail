use chrono::{DateTime, Datelike, FixedOffset, Weekday};
use rune::{Color, Cx, El, Icon, Mark, ScrollSpec, col, el, icon, row, text};
use rune_kit::shell::SplitPane;
use rune_kit::{Button, ButtonVariant, ControlSize, Dialog, TextArea, TextInput};
use rustmail_ai::assistant::AiAssistKind;
use rustmail_core::campaign::{CampaignMode, CampaignStatus, RecipientStatus};
use rustmail_core::html::sanitize_email_html;
use rustmail_core::ipc::MessageFilter;
use rustmail_core::model::{
    AccountAuthMode, AccountProtocol, AiApprovalStatus, FolderRole, MessageDetail, MessageSummary,
    SavedSearchKind, TlsSecurity, TrackStatusBadge,
};
use rustmail_tracking::TrackEventKind;

use crate::renderer;
use crate::state::{AppState, RailModule, SidebarSelection, TabKind};
use crate::theme::MailPalette;

static ICON_MAIL: Icon = Icon {
    name: "dm-mail",
    view: 24.0,
    body: r#"<rect x="2.5" y="4.5" width="19" height="15" rx="3" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="m3.5 7 8.5 6.5L20.5 7" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_TODO: Icon = Icon {
    name: "dm-todo",
    view: 24.0,
    body: r#"<rect x="3.5" y="4.5" width="17" height="16" rx="2.5" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M8 2.5v4M16 2.5v4M3.5 9.5h17M8.5 14.5l2.2 2.2 4.8-4.7" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_CONTACTS: Icon = Icon {
    name: "dm-contacts",
    view: 24.0,
    body: r#"<circle cx="10" cy="8.5" r="3.5" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M3.5 19.5c0-3.3 2.9-5.5 6.5-5.5s6.5 2.2 6.5 5.5" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M17 8.5h4M19 6.5v4" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_BULK: Icon = Icon {
    name: "dm-bulk",
    view: 24.0,
    body: r#"<path d="M21 3 2.5 10.5l7.2 3.1L12.8 21zM9.7 13.6 21 3" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_TRACK: Icon = Icon {
    name: "dm-track",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="2.2" fill="currentColor"/><path d="M20.5 9A9 9 0 1 1 15 3.5M17.2 11.2A5.5 5.5 0 1 1 12.8 6.8M12 12l8-8" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_AI: Icon = Icon {
    name: "dm-ai",
    view: 24.0,
    body: r#"<path d="M10.5 3.5c1.1 5.6 2.4 6.9 7.8 8-5.4 1.1-6.7 2.4-7.8 8-1.1-5.6-2.4-6.9-7.8-8 5.4-1.1 6.7-2.4 7.8-8ZM19 3v5M16.5 5.5h5" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_ATTACH: Icon = Icon {
    name: "dm-attach",
    view: 24.0,
    body: r#"<path d="M15.5 7.5l-6.8 6.8a2.5 2.5 0 1 0 3.5 3.5l7.1-7.1a4.5 4.5 0 0 0-6.4-6.4L5.6 11.6a6.2 6.2 0 0 0 8.8 8.8l5.3-5.3" stroke="currentColor" stroke-width="1.8" fill="none"/>"#,
};
static ICON_SETTINGS: Icon = Icon {
    name: "dm-settings",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="3" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" fill="none"/>"#,
};
static ICON_MOON: Icon = Icon {
    name: "dm-moon",
    view: 24.0,
    body: r#"<path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" fill="none"/>"#,
};
static ICON_SUN: Icon = Icon {
    name: "dm-sun",
    view: 24.0,
    body: r#"<circle cx="12" cy="12" r="4" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M12 2.5v2.5M12 19v2.5M2.5 12H5M19 12h2.5M5.3 5.3 7 7M17 17l1.7 1.7M18.7 5.3 17 7M7 17l-1.7 1.7" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/>"#,
};
static ICON_FLAG: Icon = Icon {
    name: "dm-flag",
    view: 16.0,
    body: r#"<path d="M3 2.5v11M3.5 3h8l-1.8 2.8L11.5 8.5h-8" stroke="currentColor" stroke-width="1.4" fill="none"/>"#,
};
static ICON_CLIP: Icon = Icon {
    name: "dm-clip",
    view: 16.0,
    body: r#"<path d="M10.5 5L6 9.5a1.8 1.8 0 0 0 2.6 2.6l4.7-4.7a3 3 0 0 0-4.2-4.2L4.2 8.1a4.2 4.2 0 0 0 5.9 5.9l3.5-3.5" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};
static ICON_FOLDER: Icon = Icon {
    name: "dm-folder",
    view: 16.0,
    body: r#"<path d="M2 4.5a1.5 1.5 0 0 1 1.5-1.5H6l1.5 1.8h5A1.5 1.5 0 0 1 14 6.3V12a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 2 12V4.5Z" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};
static ICON_INBOX: Icon = Icon {
    name: "dm-inbox",
    view: 16.0,
    body: r#"<path d="M2.5 9.5l2-6h7l2 6v3.5a1 1 0 0 1-1 1h-9a1 1 0 0 1-1-1V9.5Zm0 0h3.3l1 1.8h2.4l1-1.8h3.3" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};
static ICON_SEND: Icon = Icon {
    name: "dm-send",
    view: 16.0,
    body: r#"<path d="M14 2L1.8 7l4.8 2 2 4.8L14 2ZM6.6 9L14 2" stroke="currentColor" stroke-width="1.3" fill="none"/>"#,
};

pub fn view(s: &AppState, _cx: &mut Cx<AppState>) -> El {
    let p = MailPalette::new(s.dark);
    if s.vault_locked {
        return col()
            .key("vault/lock-screen")
            .w_full()
            .h_full()
            .center()
            .fill(p.sidebar_bg)
            .child(
                col()
                    .w(420.0)
                    .padding(28.0)
                    .gap(12.0)
                    .radius(10.0)
                    .fill(p.surface)
                    .border(1.0, p.divider)
                    .child(
                        text("RustMail 凭据库已锁定")
                            .font(p.title_font)
                            .color(p.text_primary),
                    )
                    .child(
                        text("当前已启用手动主密码保护（Argon2id + AES-256-GCM），请输入主密码解锁邮箱与本地密钥。")
                            .font(p.small_font)
                            .color(p.text_secondary)
                            .wrap(),
                    )
                    .child(
                        TextInput::new(&s.vault_unlock_password)
                            .placeholder("请输入主密码")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.vault_unlock_password)
                            .build(&p.kit)
                            .key("vault/unlock-input"),
                    )
                    .child(
                        s.status_notice
                            .as_deref()
                            .map(|msg| text(msg).font(p.tiny_font).color(p.warn_fg).wrap())
                            .unwrap_or_else(el),
                    )
                    .child(
                        Button::new("解锁")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| s.unlock_vault_with_password())
                            .build(&p.kit)
                            .key("vault/unlock-btn"),
                    ),
            );
    }
    let mut overlays = Vec::new();
    build_account_dialog(s, &p, &mut overlays);

    let main_area = col()
        .key("workspace-column")
        .grow(1.0)
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(tab_bar(s, &p))
        .child(content_router(s, &p));

    let base = row()
        .key("root")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(left_rail(s, &p))
        .child(main_area);

    rune_kit::root(base, overlays)
}

fn left_rail(s: &AppState, p: &MailPalette) -> El {
    let items: &[(RailModule, &'static str, &'static Icon, &'static str)] = &[
        (RailModule::Mail, "mail", &ICON_MAIL, "邮件"),
        (RailModule::Todo, "todo", &ICON_TODO, "待办"),
        (RailModule::Contacts, "contacts", &ICON_CONTACTS, "客户"),
        (RailModule::Campaigns, "campaigns", &ICON_BULK, "群发"),
        (RailModule::Tracking, "tracking", &ICON_TRACK, "追踪"),
        (RailModule::Ai, "ai", &ICON_AI, "AI"),
    ];

    let initial = s
        .active_account()
        .and_then(|a| a.name.chars().next())
        .map(|c| c.to_string())
        .unwrap_or_else(|| "邮".into());

    let avatar = el()
        .key("rail/avatar")
        .size(32.0, 32.0)
        .radius(16.0)
        .fill(Color::srgb(0xFFFFFF))
        .center()
        .child(text(initial).font(p.ui_bold).color(p.rail_bg));

    let mut top = col().gap(6.0).center_y().child(avatar).child(el().h(8.0));
    for &(module, slug, ic, label) in items {
        top = top.child(rail_button(
            module,
            slug,
            ic,
            label,
            s.active_rail == module,
            p,
        ));
    }

    let theme_rail_btn = el()
        .key("rail/theme")
        .size(38.0, 38.0)
        .radius(6.0)
        .center()
        .label(if s.dark {
            "切换浅色主题"
        } else {
            "切换深色主题"
        })
        .on_press(|s: &mut AppState| s.toggle_dark_theme())
        .child(icon(if s.dark { &ICON_SUN } else { &ICON_MOON }, 18.0).color(p.rail_muted));

    let mut bottom = col().gap(6.0).center_y();
    bottom = bottom.child(rail_button(
        RailModule::Attachments,
        "attachments",
        &ICON_ATTACH,
        "附件",
        s.active_rail == RailModule::Attachments,
        p,
    ));
    bottom = bottom.child(theme_rail_btn);
    bottom = bottom.child(rail_button(
        RailModule::Settings,
        "settings",
        &ICON_SETTINGS,
        "设置",
        s.active_rail == RailModule::Settings,
        p,
    ));

    col()
        .key("left-rail")
        .w(50.0)
        .h_full()
        .py(10.0)
        .justify_between()
        .center_y()
        .fill(p.rail_bg)
        .child(top)
        .child(bottom)
}

fn rail_button(
    module: RailModule,
    slug: &'static str,
    ic: &'static Icon,
    label: &'static str,
    active: bool,
    p: &MailPalette,
) -> El {
    el().key(format!("rail/{slug}"))
        .size(38.0, 38.0)
        .radius(6.0)
        .center()
        .label(label)
        .fill(if active {
            p.rail_active
        } else {
            Color::srgba(0x0000_0000)
        })
        .on_press(move |s: &mut AppState| {
            s.active_rail = module;
            if module == RailModule::Mail {
                s.active_tab_id = "tab-mailbox".into();
            }
        })
        .child(icon(ic, 20.0).color(if active { p.rail_fg } else { p.rail_muted }))
}

fn tab_bar(s: &AppState, p: &MailPalette) -> El {
    let mut tabs_row = row()
        .key("tab-strip")
        .gap(4.0)
        .center_y()
        .grow(1.0)
        .min_w(0.0);
    for tab in &s.tabs {
        let active = tab.id == s.active_tab_id && s.active_rail == RailModule::Mail;
        let tid = tab.id.clone();
        let close_tid = tab.id.clone();
        let mut chip = row()
            .key(format!("tab/{}", tab.id))
            .h(28.0)
            .px(10.0)
            .gap(6.0)
            .center_y()
            .radius(5.0)
            .fill(if active {
                p.tab_active_bg
            } else {
                Color::srgba(0x0000_0000)
            })
            .on_press(move |s: &mut AppState| {
                s.active_rail = RailModule::Mail;
                s.active_tab_id = tid.clone();
            })
            .child(
                text(tab.title.clone())
                    .font(if active { p.ui_bold } else { p.ui_font })
                    .color(if active {
                        p.text_primary
                    } else {
                        p.text_secondary
                    })
                    .single_line(),
            );
        if tab.closable {
            chip = chip.child(
                el().key(format!("tab/close/{}", tab.id))
                    .size(16.0, 16.0)
                    .radius(8.0)
                    .center()
                    .label("关闭标签页")
                    .on_press(move |s: &mut AppState| s.close_tab(&close_tid))
                    .child(text("×").font(p.small_font).color(p.text_muted)),
            );
        }
        tabs_row = tabs_row.child(chip);
    }
    if s.active_rail != RailModule::Mail {
        let mod_title = match s.active_rail {
            RailModule::Todo => "待办邮件",
            RailModule::Contacts => "客户管理",
            RailModule::Campaigns => "客户群发",
            RailModule::Tracking => "邮件追踪",
            RailModule::Ai => "AI 助手",
            RailModule::Attachments => "附件中心",
            RailModule::Settings => "系统设置",
            RailModule::Mail => "邮箱",
        };
        tabs_row = tabs_row.child(
            row()
                .key("tab/active-module")
                .h(28.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(5.0)
                .fill(p.tab_active_bg)
                .child(
                    text(mod_title)
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .single_line(),
                ),
        );
    }

    let notice = s.status_notice.as_deref().map(|msg| {
        text(msg)
            .font(p.tiny_font)
            .color(p.accent)
            .single_line()
            .truncate_fade()
    });

    let theme_btn = Button::new(if s.dark {
        "浅色主题"
    } else {
        "深色主题"
    })
    .control_size(ControlSize::Regular)
    .variant(ButtonVariant::GhostMuted)
    .on_press(|s: &mut AppState| s.toggle_dark_theme())
    .build(&p.kit)
    .key("tabbar/theme-toggle");

    let mut right = row().key("tabbar/right").gap(8.0).center_y();
    if let Some(n) = notice {
        right = right.child(n);
    }
    if let Some(rel) = s.update_available.as_ref() {
        right = right.child(
            Button::new(format!("发现新版本 v{}", rel.version))
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| {
                    s.active_rail = RailModule::Settings;
                })
                .build(&p.kit)
                .key("tabbar/update-badge"),
        );
    }
    right = right.child(theme_btn).child(
        text(format!("RustMail v{}", env!("CARGO_PKG_VERSION")))
            .font(p.tiny_font)
            .color(p.text_muted),
    );

    row()
        .key("top-tab-bar")
        .w_full()
        .h(38.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .fill(p.tabbar_bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(tabs_row)
        .child(right)
}

fn content_router(s: &AppState, p: &MailPalette) -> El {
    let body = if s.active_rail != RailModule::Mail {
        secondary_module_view(s, p)
    } else if s.active_tab_kind() == TabKind::Compose {
        compose_view(s, p)
    } else {
        mailbox_split_view(s, p)
    };
    el().key("content-slot")
        .grow(1.0)
        .w_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(body)
}

fn mailbox_split_view(s: &AppState, p: &MailPalette) -> El {
    let inner = SplitPane::horizontal(
        s.split_mid_ratio,
        message_list_pane(s, p),
        reader_pane(s, p),
    )
    .key("split/mid-right")
    .handle_key("split/mid-right/handle")
    .min_sizes(260.0, 350.0)
    .divider_width(1.0)
    .divider_color(p.divider)
    .hover_color(p.accent)
    .on_change(|s: &mut AppState, r| s.split_mid_ratio = r)
    .build(&p.kit);

    let outer = SplitPane::horizontal(s.split_left_ratio, folder_sidebar(s, p), inner)
        .key("split/left-main")
        .handle_key("split/left-main/handle")
        .min_sizes(190.0, 610.0)
        .divider_width(1.0)
        .divider_color(p.divider)
        .hover_color(p.accent)
        .on_change(|s: &mut AppState, r| s.split_left_ratio = r)
        .build(&p.kit);

    el().key("mailbox-shell")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .child(outer)
}

fn folder_sidebar(s: &AppState, p: &MailPalette) -> El {
    let toolbar = row()
        .key("sidebar/actions")
        .w_full()
        .h(42.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(
            Button::new("写邮件")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| s.open_compose_tab("", ""))
                .build(&p.kit)
                .key("sidebar/compose"),
        )
        .child(
            Button::new(if s.syncing { "同步中" } else { "收取" })
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.trigger_sync_all())
                .build(&p.kit)
                .key("sidebar/sync"),
        )
        .child(el().grow(1.0))
        .child(
            Button::new("+ 添加")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.open_account_dialog())
                .build(&p.kit)
                .key("sidebar/add-account"),
        );

    let now_ts = s.now_ts();
    let today_unread_count =
        s.db.list_saved_search(&SavedSearchKind::TodayUnread, now_ts)
            .map(|v| v.len())
            .unwrap_or(0);
    let unreplied_count =
        s.db.list_saved_search(&SavedSearchKind::UnrepliedThreeDays, now_ts)
            .map(|v| v.len())
            .unwrap_or(0);

    let mut search_section = col()
        .gap(2.0)
        .child(
            row()
                .px(10.0)
                .py(5.0)
                .gap(6.0)
                .center_y()
                .child(icon(&rune_kit::glyphs::SEARCH, 13.0).color(p.unread_fg))
                .child(text("搜索邮件夹").font(p.ui_bold).color(p.text_primary)),
        )
        .child(saved_search_row(
            "saved/today-unread",
            "今天未读",
            today_unread_count,
            SavedSearchKind::TodayUnread,
            s.selection == SidebarSelection::SavedSearch(SavedSearchKind::TodayUnread),
            p,
        ))
        .child(saved_search_row(
            "saved/unreplied-3d",
            "三天内未回复",
            unreplied_count,
            SavedSearchKind::UnrepliedThreeDays,
            s.selection == SidebarSelection::SavedSearch(SavedSearchKind::UnrepliedThreeDays),
            p,
        ));

    for ss in &s.saved_searches {
        if matches!(ss.kind, SavedSearchKind::Custom(_)) {
            let count =
                s.db.list_saved_search(&ss.kind, now_ts)
                    .map(|v| v.len())
                    .unwrap_or(0);
            let del_id = ss.id.clone();
            search_section = search_section.child(
                row()
                    .w_full()
                    .center_y()
                    .child(el().grow(1.0).min_w(0.0).child(saved_search_row(
                        format!("saved/custom/{}", ss.id),
                        ss.name.clone(),
                        count,
                        ss.kind.clone(),
                        s.selection == SidebarSelection::SavedSearch(ss.kind.clone()),
                        p,
                    )))
                    // Sibling delete chip avoids nested .on_press handlers.
                    .child(
                        el().key(format!("saved/del/{}", ss.id))
                            .px(6.0)
                            .h(24.0)
                            .center()
                            .on_press(move |s: &mut AppState| s.delete_saved_search(&del_id))
                            .child(text("×").font(p.small_font).color(p.text_muted)),
                    ),
            );
        }
    }

    let mut tags_section = col().gap(2.0).child(
        row()
            .px(10.0)
            .py(5.0)
            .gap(6.0)
            .center_y()
            .child(el().size(8.0, 8.0).radius(4.0).fill(p.accent))
            .child(text("邮件标签").font(p.ui_bold).color(p.text_primary)),
    );
    for tag in &s.tags {
        let tid = tag.id.clone();
        let selected = s.selection == SidebarSelection::Tag(tag.id.clone());
        let count =
            s.db.list_messages_by_tag(&tag.id)
                .map(|v| v.len())
                .unwrap_or(0);
        let dot = parse_hex_color(&tag.color, p.accent);
        tags_section = tags_section.child(
            row()
                .key(format!("sidebar/tag/{}", tag.id))
                .w_full()
                .h(28.0)
                .pl(24.0)
                .pr(10.0)
                .gap(8.0)
                .center_y()
                .radius(4.0)
                .fill(if selected {
                    p.folder_active_bg
                } else {
                    Color::srgba(0x0000_0000)
                })
                .on_press(move |s: &mut AppState| s.select_tag(tid.clone()))
                .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
                .child(
                    text(tag.name.clone())
                        .font(if selected { p.ui_bold } else { p.ui_font })
                        .color(p.text_primary)
                        .grow(1.0)
                        .single_line(),
                )
                .child(
                    text(format!("{count}"))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        );
    }

    let mut accounts_col = col().gap(6.0);
    if s.accounts.is_empty() {
        accounts_col = accounts_col.child(
            col()
                .key("sidebar/empty-accounts")
                .w_full()
                .padding(12.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface)
                .border(1.0, p.divider)
                .child(text("尚未绑定邮箱").font(p.ui_bold).color(p.text_primary))
                .child(
                    text("添加 QQ、163、Gmail、Outlook 或企业邮箱开始收发。")
                        .font(p.small_font)
                        .color(p.text_muted)
                        .wrap(),
                )
                .child(
                    Button::new("添加邮箱账号")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| s.open_account_dialog())
                        .build(&p.kit)
                        .key("sidebar/empty-add-btn"),
                ),
        );
    } else {
        for acc in &s.accounts {
            let acc_id = acc.id.clone();
            let toggle_id = acc.id.clone();
            let expanded = s.expanded_accounts.contains(&acc.id);
            let header = row()
                .key(format!("sidebar/acc/{}", acc.id))
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(6.0)
                .center_y()
                .on_press(move |s: &mut AppState| {
                    if !s.expanded_accounts.remove(&toggle_id) {
                        s.expanded_accounts.insert(toggle_id.clone());
                    }
                })
                .child(
                    text(if expanded { "▾" } else { "▸" })
                        .font(p.small_font)
                        .color(p.text_muted),
                )
                .child(
                    text(acc.name.clone())
                        .font(p.ui_bold)
                        .color(p.unread_fg)
                        .single_line()
                        .grow(1.0)
                        .truncate_fade(),
                )
                .child(
                    text(format!("[{}/{}]", acc.unread_count, acc.total_count))
                        .font(p.tiny_font)
                        .color(p.unread_fg),
                );

            let mut section = col().gap(2.0).child(header);
            if expanded && let Some(folders) = s.folders_by_account.get(&acc_id) {
                for f in folders {
                    let fid = f.id.clone();
                    let selected = s.selection == SidebarSelection::Folder(f.id.clone());
                    let ic = match f.role {
                        FolderRole::Inbox => &ICON_INBOX,
                        FolderRole::Sent | FolderRole::Outbox => &ICON_SEND,
                        _ => &ICON_FOLDER,
                    };
                    let count_label = if f.unread_count > 0 {
                        format!("{}/{}", f.unread_count, f.total_count)
                    } else if f.total_count > 0 {
                        format!("{}", f.total_count)
                    } else {
                        String::new()
                    };
                    let folder_body =
                        row()
                            .key(format!("folder/{}", f.id))
                            .grow(1.0)
                            .min_w(0.0)
                            .h(30.0)
                            .pl(24.0)
                            .pr(if f.role == FolderRole::Custom {
                                4.0
                            } else {
                                10.0
                            })
                            .gap(8.0)
                            .center_y()
                            .on_press(move |s: &mut AppState| s.select_folder(fid.clone()))
                            .child(icon(ic, 14.0).color(if selected {
                                p.unread_fg
                            } else {
                                p.text_secondary
                            }))
                            .child(
                                text(f.name.clone())
                                    .font(if selected || f.unread_count > 0 {
                                        p.ui_bold
                                    } else {
                                        p.ui_font
                                    })
                                    .color(if selected {
                                        p.text_primary
                                    } else {
                                        p.text_secondary
                                    })
                                    .grow(1.0)
                                    .single_line(),
                            )
                            .child(text(count_label).font(p.tiny_font).color(
                                if f.unread_count > 0 {
                                    p.unread_fg
                                } else {
                                    p.text_muted
                                },
                            ));
                    let mut folder_row = row()
                        .w_full()
                        .h(30.0)
                        .center_y()
                        .radius(4.0)
                        .fill(if selected {
                            p.folder_active_bg
                        } else {
                            Color::srgba(0x0000_0000)
                        })
                        .child(folder_body);
                    // Keep delete chip as a sibling so .on_press handlers never nest.
                    if f.role == FolderRole::Custom {
                        let del_fid = f.id.clone();
                        folder_row = folder_row.child(
                            el().key(format!("folder/del/{}", f.id))
                                .px(6.0)
                                .h(24.0)
                                .center()
                                .on_press(move |s: &mut AppState| s.delete_custom_folder(&del_fid))
                                .child(text("×").font(p.small_font).color(p.text_muted)),
                        );
                    }
                    section = section.child(folder_row);
                }
            }
            accounts_col = accounts_col.child(section);
        }
        accounts_col = accounts_col.child(
            row()
                .key("sidebar/new-folder-row")
                .w_full()
                .px(6.0)
                .pt(4.0)
                .gap(6.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        TextInput::new(&s.new_folder_name)
                            .placeholder("新建文件夹")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.new_folder_name)
                            .build(&p.kit)
                            .key("sidebar/new-folder-input"),
                    ),
                )
                .child(
                    Button::new("+")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.create_custom_folder())
                        .build(&p.kit)
                        .key("sidebar/new-folder-add"),
                ),
        );
    }

    let scroll_body = col()
        .key("sidebar/scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .padding(6.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(search_section)
        .child(tags_section)
        .child(accounts_col);

    col()
        .key("folder-sidebar")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.sidebar_bg)
        .child(toolbar)
        .child(scroll_body)
}

fn saved_search_row(
    key: impl Into<String>,
    label: impl Into<String>,
    count: usize,
    kind: SavedSearchKind,
    selected: bool,
    p: &MailPalette,
) -> El {
    row()
        .key(key.into())
        .w_full()
        .h(28.0)
        .pl(24.0)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .radius(4.0)
        .fill(if selected {
            p.folder_active_bg
        } else {
            Color::srgba(0x0000_0000)
        })
        .on_press(move |s: &mut AppState| s.select_saved_search(kind.clone()))
        .child(icon(&ICON_MAIL, 13.0).color(p.unread_fg))
        .child(
            text(label.into())
                .font(if selected { p.ui_bold } else { p.ui_font })
                .color(p.text_primary)
                .grow(1.0)
                .single_line(),
        )
        .child(
            text(format!("{count}"))
                .font(p.tiny_font)
                .color(p.text_muted),
        )
}

fn message_list_pane(s: &AppState, p: &MailPalette) -> El {
    let (messages, total_count) = s.visible_messages_page_with_threads();
    let unread_count = messages.iter().filter(|(m, _)| !m.is_read).count();

    let search_input = TextInput::new(&s.search_edit)
        .placeholder("查找邮件")
        .leading_icon(&rune_kit::glyphs::SEARCH)
        .width(None)
        .on_edit(|s: &mut AppState| &mut s.search_edit)
        .build(&p.kit)
        .key("list/search");

    let top_bar = row()
        .key("list/topbar")
        .w_full()
        .h(42.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(el().grow(1.0).min_w(90.0).child(search_input))
        .child(
            Button::new("存夹")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.save_current_search_as_folder())
                .build(&p.kit)
                .key("list/save-search"),
        )
        .child(
            Button::new("删除")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.delete_selected())
                .build(&p.kit)
                .key("list/action-delete"),
        )
        .child(
            Button::new("已读")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.toggle_read_selected())
                .build(&p.kit)
                .key("list/action-read"),
        )
        .child(
            Button::new("旗标")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.toggle_flag_selected())
                .build(&p.kit)
                .key("list/action-flag"),
        );

    let sort_label = match s.sort {
        rustmail_core::ipc::MessageSort::DateDesc => "↓时间",
        rustmail_core::ipc::MessageSort::DateAsc => "↑时间",
        rustmail_core::ipc::MessageSort::SizeDesc => "↓大小",
    };

    let filter_bar = row()
        .key("list/filters")
        .w_full()
        .h(34.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(filter_chip("全部", MessageFilter::All, s.filter, p))
        .child(filter_chip("未读", MessageFilter::Unread, s.filter, p))
        .child(filter_chip("待办", MessageFilter::Flagged, s.filter, p))
        .child(
            el().key("list/sort-toggle")
                .px(7.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .on_press(|s: &mut AppState| s.cycle_sort())
                .child(text(sort_label).font(p.tiny_font).color(p.text_secondary)),
        )
        .child(
            el().key("list/thread-toggle")
                .px(7.0)
                .py(2.0)
                .radius(4.0)
                .fill(if s.thread_mode {
                    p.badge_bg
                } else {
                    p.surface_alt
                })
                .border(1.0, p.divider)
                .on_press(|s: &mut AppState| s.toggle_thread_mode())
                .child(
                    text(if s.thread_mode { "会话" } else { "列表" })
                        .font(p.tiny_font)
                        .color(if s.thread_mode {
                            p.badge_fg
                        } else {
                            p.text_secondary
                        }),
                ),
        )
        .child(el().grow(1.0))
        .child(
            text(if s.search_edit.text.trim().is_empty() {
                s.folder_display_title()
            } else {
                format!("搜索结果 {total_count}")
            })
            .font(p.tiny_font)
            .color(p.text_muted),
        );

    let checked_count = s.checked_msg_ids.len();
    let in_folder = matches!(s.selection, SidebarSelection::Folder(_));
    let in_trash = match &s.selection {
        SidebarSelection::Folder(fid) => s
            .folders_by_account
            .values()
            .flatten()
            .any(|f| f.id == *fid && f.role == FolderRole::Trash),
        _ => false,
    };
    let mut group_header = row()
        .key("list/group-header")
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(6.0)
        .center_y()
        .fill(p.surface_alt)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(icon(&rune_kit::glyphs::CALENDAR, 13.0).color(p.unread_fg))
        .child(
            text(format!("共{total_count}封 / 未读{unread_count}"))
                .font(p.small_font)
                .color(p.unread_fg)
                .single_line(),
        )
        .child(el().grow(1.0));
    if in_folder && unread_count > 0 {
        group_header = group_header.child(
            el().key("list/mark-all-read")
                .px(6.0)
                .py(2.0)
                .radius(4.0)
                .border(1.0, p.divider)
                .on_press(|s: &mut AppState| s.mark_current_folder_all_read())
                .child(text("全部已读").font(p.tiny_font).color(p.text_secondary)),
        );
    }
    if in_trash && total_count > 0 {
        group_header = group_header.child(
            el().key("list/empty-trash")
                .px(6.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.warn_bg)
                .border(1.0, p.warn_border)
                .on_press(|s: &mut AppState| s.empty_current_trash())
                .child(text("清空废纸篓").font(p.tiny_font).color(p.warn_fg)),
        );
    }
    let group_header = group_header.child(
        el().key("list/select-all")
            .px(7.0)
            .py(2.0)
            .radius(4.0)
            .fill(if checked_count > 0 {
                p.badge_bg
            } else {
                Color::srgba(0x0000_0000)
            })
            .border(1.0, p.divider)
            .on_press(|s: &mut AppState| s.toggle_select_all_visible())
            .child(
                text(if checked_count > 0 {
                    format!("已选 {checked_count}")
                } else {
                    "全选".into()
                })
                .font(p.tiny_font)
                .color(if checked_count > 0 {
                    p.badge_fg
                } else {
                    p.text_secondary
                }),
            ),
    );

    let mut list_col = col().key("list/rows").w_full();
    if messages.is_empty() {
        list_col = list_col.child(
            col()
                .w_full()
                .py(40.0)
                .center()
                .child(text("暂无匹配的邮件").font(p.ui_font).color(p.text_muted)),
        );
    } else {
        for (msg, thread_count) in &messages {
            let selected = s.selected_msg_id.as_deref() == Some(msg.id.as_str());
            let checked = s.checked_msg_ids.contains(&msg.id);
            list_col = list_col.child(message_row(
                msg,
                selected,
                checked,
                *thread_count,
                s.now_ts(),
                p,
            ));
        }
    }

    let scroll = col()
        .key("list/scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(group_header)
        .child(list_col);

    let mut pane = col()
        .key("message-list-pane")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(top_bar)
        .child(filter_bar)
        .child(scroll);

    if total_count > crate::state::LIST_PAGE_SIZE {
        let start = s.list_page_offset.min(total_count.saturating_sub(1)) + 1;
        let end = (s.list_page_offset + messages.len()).min(total_count);
        pane = pane.child(
            row()
                .key("list/pager")
                .w_full()
                .h(34.0)
                .px(10.0)
                .gap(8.0)
                .center_y()
                .fill(p.surface_alt)
                .border_sides([1.0, 0.0, 0.0, 0.0], p.divider)
                .child(
                    Button::new("上一页")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::GhostMuted)
                        .disabled(s.list_page_offset == 0)
                        .on_press(|s: &mut AppState| s.list_prev_page())
                        .build(&p.kit)
                        .key("list/page-prev"),
                )
                .child(el().grow(1.0))
                .child(
                    text(format!("{start}-{end} / {total_count}"))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("下一页")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::GhostMuted)
                        .disabled(end >= total_count)
                        .on_press(move |s: &mut AppState| s.list_next_page(total_count))
                        .build(&p.kit)
                        .key("list/page-next"),
                ),
        );
    }

    pane
}

fn filter_chip(
    label: &'static str,
    kind: MessageFilter,
    current: MessageFilter,
    p: &MailPalette,
) -> El {
    let active = kind == current;
    let slug = match kind {
        MessageFilter::All => "all",
        MessageFilter::Unread => "unread",
        MessageFilter::Flagged => "flagged",
    };
    el().key(format!("filter/{slug}"))
        .px(8.0)
        .py(3.0)
        .radius(4.0)
        .fill(if active {
            p.badge_bg
        } else {
            Color::srgba(0x0000_0000)
        })
        .on_press(move |s: &mut AppState| s.filter = kind)
        .child(
            text(label)
                .font(if active { p.ui_bold } else { p.small_font })
                .color(if active { p.badge_fg } else { p.text_secondary }),
        )
}

fn message_row(
    msg: &MessageSummary,
    selected: bool,
    checked: bool,
    thread_count: usize,
    now_ts: i64,
    p: &MailPalette,
) -> El {
    let id = msg.id.clone();
    let check_id = msg.id.clone();
    let title_color = if selected {
        p.row_selected_fg
    } else if !msg.is_read {
        p.unread_fg
    } else {
        p.text_primary
    };
    let meta_color = if selected {
        p.row_selected_sub
    } else {
        p.text_muted
    };
    let sender = if msg.from_name.is_empty() {
        msg.from_addr.as_str()
    } else {
        msg.from_name.as_str()
    };

    let mut top = row().w_full().gap(6.0).center_y();
    top = top
        .child(icon(&ICON_MAIL, 13.0).color(if selected {
            p.row_selected_fg
        } else if !msg.is_read {
            p.unread_fg
        } else {
            p.text_muted
        }))
        .child(
            text(sender)
                .font(if !msg.is_read || selected {
                    p.ui_bold
                } else {
                    p.ui_font
                })
                .color(title_color)
                .grow(1.0)
                .single_line()
                .truncate_fade(),
        )
        .child(
            text(format_date_compact(msg.sent_at, now_ts))
                .font(p.tiny_font)
                .color(meta_color)
                .single_line(),
        );
    if thread_count > 1 {
        top =
            top.child(
                el().px(5.0)
                    .py(1.0)
                    .radius(3.0)
                    .fill(if selected {
                        Color::srgba(0xFFFF_FF33)
                    } else {
                        p.badge_bg
                    })
                    .child(text(format!("{thread_count}封")).font(p.tiny_font).color(
                        if selected {
                            p.row_selected_fg
                        } else {
                            p.badge_fg
                        },
                    )),
            );
    }
    if msg.is_flagged {
        top = top.child(icon(&ICON_FLAG, 12.0).color(if selected {
            p.row_selected_fg
        } else {
            p.flag_color
        }));
    }

    let mut bottom = row().w_full().gap(6.0).center_y().pl(19.0);
    bottom = bottom.child(
        text(msg.subject.clone())
            .font(if !msg.is_read {
                p.ui_bold
            } else {
                p.small_font
            })
            .color(title_color)
            .grow(1.0)
            .single_line()
            .truncate_fade(),
    );
    for t in msg.tags.iter().take(2) {
        let mut dot = el()
            .size(7.0, 7.0)
            .radius(3.5)
            .fill(parse_hex_color(&t.color, p.accent));
        if selected {
            dot = dot.border(1.0, Color::srgba(0xFFFF_FFCC));
        }
        bottom = bottom.child(dot);
    }
    if msg.track_status != TrackStatusBadge::None {
        bottom =
            bottom.child(
                el().px(5.0)
                    .py(1.0)
                    .radius(3.0)
                    .fill(if selected {
                        Color::srgba(0xFFFF_FF33)
                    } else {
                        p.track_bg
                    })
                    .child(text(msg.track_status.label_zh()).font(p.tiny_font).color(
                        if selected {
                            p.row_selected_fg
                        } else {
                            p.track_fg
                        },
                    )),
            );
    }
    if msg.has_attachments {
        bottom = bottom.child(icon(&ICON_CLIP, 12.0).color(meta_color));
    }
    bottom = bottom.child(
        text(format_size(msg.size_bytes))
            .font(p.tiny_font)
            .color(meta_color)
            .single_line(),
    );

    // Keep checkbox and message row as siblings so neither .on_press nests inside the other.
    let checkbox = el()
        .key(format!("msg/check/{}", msg.id))
        .w(24.0)
        .h_full()
        .center()
        .on_press(move |s: &mut AppState| s.toggle_check_message(&check_id))
        .child(
            el().size(14.0, 14.0)
                .radius(3.0)
                .center()
                .fill(if checked {
                    p.accent
                } else {
                    Color::srgba(0x0000_0000)
                })
                .border(
                    1.0,
                    if checked {
                        p.accent
                    } else if selected {
                        p.row_selected_sub
                    } else {
                        p.divider
                    },
                )
                .child(if checked {
                    text("✓").font(p.tiny_font).color(Color::srgba(0xFFFF_FFFF))
                } else {
                    el()
                }),
        );

    let body = col()
        .key(format!("msg/{}", msg.id))
        .grow(1.0)
        .min_w(0.0)
        .pr(10.0)
        .py(9.0)
        .gap(4.0)
        .on_press(move |s: &mut AppState| s.open_message(&id))
        .child(top)
        .child(bottom);

    row()
        .w_full()
        .pl(6.0)
        .center_y()
        .fill(if selected {
            p.row_selected_bg
        } else {
            p.surface
        })
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(checkbox)
        .child(body)
}

fn reader_pane(s: &AppState, p: &MailPalette) -> El {
    let Some(detail) = s.selected_detail.as_ref() else {
        return col()
            .key("reader-empty")
            .w_full()
            .h_full()
            .center()
            .gap(10.0)
            .fill(p.surface)
            .child(
                text(if s.accounts.is_empty() {
                    "欢迎使用 RustMail · 请先绑定邮箱账号"
                } else {
                    "请选择一封邮件查看详情"
                })
                .font(p.ui_font)
                .color(p.text_muted),
            )
            .child(if s.accounts.is_empty() {
                Button::new("添加邮箱账号")
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::Contrast)
                    .on_press(|s: &mut AppState| s.open_account_dialog())
                    .build(&p.kit)
                    .key("reader/empty-add-account")
            } else {
                el()
            });
    };

    let target_tag = match &s.selection {
        SidebarSelection::Tag(tid) => s.tags.iter().find(|t| &t.id == tid),
        _ => None,
    }
    .or_else(|| s.tags.first());

    let mut toolbar = row()
        .key("reader/toolbar")
        .w_full()
        .h(42.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(
            Button::new("全部回复")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.reply_to_selected(true))
                .build(&p.kit)
                .key("reader/reply-all"),
        )
        .child(
            Button::new("回复")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.reply_to_selected(false))
                .build(&p.kit)
                .key("reader/reply"),
        )
        .child(
            Button::new("转发")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut AppState| s.forward_selected())
                .build(&p.kit)
                .key("reader/forward"),
        )
        .child(el().grow(1.0));

    let pending_sched =
        s.db.find_scheduled_by_outbox_msg(&detail.summary.id)
            .ok()
            .flatten()
            .filter(|sc| sc.status == rustmail_core::model::ScheduledSendStatus::Pending);

    if pending_sched.is_some() {
        toolbar = toolbar.child(
            Button::new("取消定时")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.cancel_selected_scheduled_send())
                .build(&p.kit)
                .key("reader/cancel-scheduled"),
        );
    }

    let is_draft = s
        .folders_by_account
        .values()
        .flatten()
        .any(|f| f.id == detail.summary.folder_id && f.role == FolderRole::Drafts);

    if is_draft {
        toolbar = toolbar.child(
            Button::new("继续编辑")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| s.edit_selected_draft())
                .build(&p.kit)
                .key("reader/edit-draft"),
        );
    }

    if let Some(tag) = target_tag {
        let tid = tag.id.clone();
        let has_tag = detail.summary.tags.iter().any(|t| t.id == tag.id);
        let label = if has_tag {
            format!("去「{}」", tag.name)
        } else {
            format!("标「{}」", tag.name)
        };
        toolbar = toolbar.child(
            Button::new(label)
                .control_size(ControlSize::Regular)
                .variant(if has_tag {
                    ButtonVariant::Outline
                } else {
                    ButtonVariant::GhostMuted
                })
                .on_press(move |s: &mut AppState| s.toggle_tag_on_selected(&tid))
                .build(&p.kit)
                .key("reader/tag-toggle"),
        );
    }

    toolbar = toolbar
        .child(
            Button::new("移动")
                .control_size(ControlSize::Regular)
                .variant(if s.show_move_picker {
                    ButtonVariant::Outline
                } else {
                    ButtonVariant::GhostMuted
                })
                .on_press(|s: &mut AppState| s.show_move_picker = !s.show_move_picker)
                .build(&p.kit)
                .key("reader/move-toggle"),
        )
        .child(
            Button::new(if s.show_raw_view {
                "安全视图"
            } else {
                "原文"
            })
            .control_size(ControlSize::Regular)
            .variant(ButtonVariant::GhostMuted)
            .on_press(|s: &mut AppState| s.show_raw_view = !s.show_raw_view)
            .build(&p.kit)
            .key("reader/raw-toggle"),
        )
        .child(
            Button::new("AI 助手")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.active_rail = RailModule::Ai)
                .build(&p.kit)
                .key("reader/ai-btn"),
        );

    let header = reader_header(detail, p);
    let mut content = col()
        .key("reader/scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    if s.show_move_picker {
        let mut picker = col()
            .key("reader/move-picker")
            .w_full()
            .px(12.0)
            .py(7.0)
            .gap(6.0)
            .radius(5.0)
            .fill(p.surface_alt)
            .border(1.0, p.divider)
            .child(
                text(if s.checked_msg_ids.is_empty() {
                    "移动到：".to_owned()
                } else {
                    format!("批量移动({})：", s.checked_msg_ids.len())
                })
                .font(p.tiny_font)
                .color(p.text_muted),
            );
        if let Some(acc) = s.active_account()
            && let Some(folders) = s.folders_by_account.get(&acc.id)
        {
            let candidates: Vec<_> = folders
                .iter()
                .filter(|f| !s.checked_msg_ids.is_empty() || f.id != detail.summary.folder_id)
                .collect();
            for chunk in candidates.chunks(5) {
                let mut chip_row = row().w_full().gap(6.0).center_y();
                for f in chunk {
                    let fid = f.id.clone();
                    chip_row = chip_row.child(
                        el().key(format!("reader/move-to/{}", f.id))
                            .px(8.0)
                            .py(3.0)
                            .radius(4.0)
                            .fill(p.surface)
                            .border(1.0, p.divider)
                            .on_press(move |s: &mut AppState| s.move_selected_to_folder(&fid))
                            .child(
                                text(f.name.clone())
                                    .font(p.small_font)
                                    .color(p.text_primary),
                            ),
                    );
                }
                picker = picker.child(chip_row);
            }
        }
        content = content.child(picker);
    }
    if let Some(sc) = pending_sched.as_ref() {
        content = content.child(
            row()
                .key("reader/scheduled-banner")
                .w_full()
                .px(12.0)
                .py(7.0)
                .gap(8.0)
                .center_y()
                .radius(5.0)
                .fill(p.warn_bg)
                .border(1.0, p.warn_border)
                .child(
                    text(format!(
                        "定时发送排队中 · 计划投递时间：{}",
                        format_date_full(sc.send_at)
                    ))
                    .font(p.small_font)
                    .color(p.warn_fg),
                ),
        );
    }
    if s.thread_messages.len() >= 2 {
        let now_ts = s.now_ts();
        let mut tbar = col()
            .key("reader/thread-bar")
            .w_full()
            .px(10.0)
            .py(5.0)
            .gap(4.0)
            .radius(5.0)
            .fill(p.surface_alt)
            .border(1.0, p.divider);
        for (chunk_idx, chunk) in s.thread_messages.chunks(4).enumerate() {
            let mut trow = row().w_full().gap(6.0).center_y();
            if chunk_idx == 0 {
                trow = trow.child(
                    text(format!("同一会话（{} 封）", s.thread_messages.len()))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                );
            }
            for tm in chunk {
                let tid = tm.id.clone();
                let active = tm.id == detail.summary.id;
                let who = if tm.from_name.is_empty() {
                    tm.from_addr.as_str()
                } else {
                    tm.from_name.as_str()
                };
                trow = trow.child(
                    el().key(format!("reader/thread-msg/{}", tm.id))
                        .px(8.0)
                        .py(2.0)
                        .radius(4.0)
                        .fill(if active { p.badge_bg } else { p.surface })
                        .border(1.0, p.divider)
                        .on_press(move |s: &mut AppState| s.open_message(&tid))
                        .child(
                            text(format!(
                                "{} · {}",
                                who,
                                format_date_compact(tm.sent_at, now_ts)
                            ))
                            .font(if active { p.ui_bold } else { p.tiny_font })
                            .color(if active {
                                p.badge_fg
                            } else {
                                p.text_primary
                            }),
                        ),
                );
            }
            tbar = tbar.child(trow);
        }
        content = content.child(tbar);
    }
    content = content.child(header);

    if !detail.attachments.is_empty() {
        let mut att_row = row().gap(8.0).center_y();
        for att in &detail.attachments {
            let aid = att.id.clone();
            att_row = att_row.child(
                row()
                    .key(format!("att/{}", att.id))
                    .px(10.0)
                    .py(5.0)
                    .gap(6.0)
                    .center_y()
                    .radius(5.0)
                    .fill(p.surface_alt)
                    .border(1.0, p.divider)
                    .on_press(move |s: &mut AppState| s.export_attachment(&aid))
                    .child(icon(&ICON_CLIP, 13.0).color(p.unread_fg))
                    .child(
                        text(att.filename.clone())
                            .font(p.small_font)
                            .color(p.text_primary),
                    )
                    .child(
                        text(format_size(att.size_bytes))
                            .font(p.tiny_font)
                            .color(p.text_muted),
                    ),
            );
        }
        content = content.child(att_row);
    }

    if !detail.track_events.is_empty() {
        content = content.child(tracking_section(detail, s.show_tracking, p));
    }

    content = content.child(body_section(
        detail,
        s.show_remote_images,
        s.show_raw_view,
        s.show_l2_embedded,
        s.l2_host.slot(),
        s.l2_host.last_error(),
        p,
    ));

    col()
        .key("reader-pane")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(toolbar)
        .child(content)
        .child(correspondence_drawer(s, detail, p))
}

fn reader_header(detail: &MessageDetail, p: &MailPalette) -> El {
    let from_line = if detail.summary.from_name.is_empty() {
        detail.summary.from_addr.clone()
    } else {
        format!(
            "\"{}\" <{}>",
            detail.summary.from_name, detail.summary.from_addr
        )
    };
    let to_line = detail.summary.to_addrs.join(", ");

    let mut tag_row = row().gap(8.0).center_y();
    tag_row = tag_row.child(
        text(detail.summary.subject.clone())
            .font(p.title_font)
            .color(p.text_primary)
            .grow(1.0)
            .wrap(),
    );
    for t in &detail.summary.tags {
        tag_row = tag_row.child(
            el().px(8.0)
                .py(2.0)
                .radius(4.0)
                .fill(p.badge_bg)
                .child(text(t.name.clone()).font(p.tiny_font).color(p.badge_fg)),
        );
    }

    col()
        .w_full()
        .pb(8.0)
        .gap(3.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(tag_row)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("来自：").font(p.small_font).color(p.text_muted))
                .child(
                    text(from_line)
                        .font(p.small_font)
                        .color(p.text_primary)
                        .grow(1.0)
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(format_date_full(detail.summary.sent_at))
                        .font(p.small_font)
                        .color(p.text_muted),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("发到：").font(p.small_font).color(p.text_muted))
                .child(
                    text(to_line)
                        .font(p.small_font)
                        .color(p.text_secondary)
                        .single_line()
                        .truncate_fade(),
                ),
        )
}

fn tracking_section(detail: &MessageDetail, expanded: bool, p: &MailPalette) -> El {
    let summary_row = row()
        .key("reader/tracking-toggle")
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .fill(p.track_bg)
        .border(1.0, p.track_border)
        .on_press(|s: &mut AppState| s.show_tracking = !s.show_tracking)
        .child(icon(&ICON_TRACK, 15.0).color(p.track_fg))
        .child(
            text(format!(
                "邮件追踪：{} · 共 {} 条互动记录",
                detail.summary.track_status.label_zh(),
                detail.track_events.len()
            ))
            .font(p.ui_bold)
            .color(p.track_fg)
            .grow(1.0),
        )
        .child(
            text(if expanded {
                "收起时间线 ▴"
            } else {
                "查看时间线 ▾"
            })
            .font(p.small_font)
            .color(p.track_fg),
        );

    if !expanded {
        return summary_row;
    }

    let mut timeline = col()
        .key("reader/tracking-timeline")
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider);

    for ev in &detail.track_events {
        let dot_color = match ev.kind {
            TrackEventKind::Replied => Color::srgb(0x10B981),
            TrackEventKind::Clicked => Color::srgb(0x2563EB),
            TrackEventKind::Opened => Color::srgb(0x0EA5E9),
            TrackEventKind::Bounced => Color::srgb(0xEF4444),
            TrackEventKind::Sent => p.text_muted,
        };
        let meta = match (&ev.location, &ev.ip) {
            (Some(loc), Some(ip)) => format!("{loc} · {ip}"),
            (Some(loc), None) => loc.clone(),
            (None, Some(ip)) => ip.clone(),
            _ => String::new(),
        };
        let mut title_row = row()
            .gap(8.0)
            .center_y()
            .child(
                text(ev.kind.label_zh())
                    .font(p.ui_bold)
                    .color(p.text_primary),
            )
            .child(text(meta).font(p.tiny_font).color(p.text_muted));
        if ev.is_privacy_proxy {
            title_row = title_row.child(
                el().px(6.0)
                    .py(1.0)
                    .radius(3.0)
                    .fill(p.warn_bg)
                    .border(1.0, p.warn_border)
                    .child(
                        text("可能为隐私代理预加载")
                            .font(p.tiny_font)
                            .color(p.warn_fg),
                    ),
            );
        }
        let mut info = col().grow(1.0).gap(2.0).child(title_row);
        if let Some(d) = ev.detail.as_deref() {
            info = info.child(text(d).font(p.small_font).color(p.text_secondary).wrap());
        }

        timeline = timeline.child(
            row()
                .key(format!("track-ev/{}", ev.id))
                .w_full()
                .gap(10.0)
                .center_y()
                .child(el().size(8.0, 8.0).radius(4.0).fill(dot_color))
                .child(info)
                .child(
                    text(format_time_hm(ev.occurred_at))
                        .font(p.small_font)
                        .color(p.text_muted),
                ),
        );
    }

    col().w_full().gap(6.0).child(summary_row).child(timeline)
}

fn body_section(
    detail: &MessageDetail,
    show_remote_images: bool,
    show_raw: bool,
    show_l2_embedded: bool,
    l2_slot: &rune::NativeView,
    l2_error: Option<&str>,
    p: &MailPalette,
) -> El {
    let mut wrap = col().key("reader/body").w_full().gap(12.0);

    if show_raw {
        let raw_text = detail
            .html_body
            .clone()
            .unwrap_or_else(|| detail.text_body.clone());
        return wrap.child(
            el().w_full()
                .padding(12.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    text(raw_text)
                        .font(p.small_font)
                        .color(p.text_secondary)
                        .wrap(),
                ),
        );
    }

    if let Some(html) = detail.html_body.as_deref()
        && !html.trim().is_empty()
    {
        let sanitized = sanitize_email_html(html, show_remote_images);
        if show_l2_embedded {
            let native_ok = crate::l2_webview::L2WebViewHost::is_native_supported();
            wrap = wrap
                .child(
                    row()
                        .key("reader/l2-active-banner")
                        .w_full()
                        .px(12.0)
                        .py(6.0)
                        .gap(8.0)
                        .center_y()
                        .radius(5.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.divider)
                        .child(
                            text("L2 只读沙箱视图（禁脚本/禁表单/外链交由系统浏览器打开）")
                                .font(p.small_font)
                                .color(p.text_secondary)
                                .grow(1.0),
                        )
                        .child(
                            Button::new("导出 HTML")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::GhostMuted)
                                .on_press(|s: &mut AppState| s.open_l2_sandbox_preview())
                                .build(&p.kit)
                                .key("reader/l2-sandbox-btn"),
                        )
                        .child(
                            Button::new("切回 L1 安全排版")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.toggle_l2_embedded())
                                .build(&p.kit)
                                .key("reader/l2-inline-toggle"),
                        ),
                )
                .child(
                    el().key("reader/l2-native-slot")
                        .w_full()
                        .h(if native_ok { 460.0 } else { 28.0 })
                        .radius(6.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.divider)
                        .native_view(l2_slot),
                );
            if let Some(err) = l2_error {
                wrap = wrap.child(
                    text(format!("L2 原生 WebView 错误：{err}"))
                        .font(p.small_font)
                        .color(p.warn_fg),
                );
            }
            if !native_ok && !sanitized.blocks.is_empty() {
                wrap = wrap
                    .child(
                        text("当前为 Linux/无头环境，已无缝降级至 L1 安全排版（Windows/macOS 自动挂载 WebView2/WKWebView）")
                            .font(p.tiny_font)
                            .color(p.text_muted),
                    )
                    .child(renderer::render_l1_html(
                        &sanitized,
                        show_remote_images,
                        false,
                        p,
                    ));
            }
            return wrap;
        }
        if !sanitized.blocks.is_empty() {
            return wrap.child(renderer::render_l1_html(
                &sanitized,
                show_remote_images,
                true,
                p,
            ));
        }
    }

    for para in detail.text_body.split("\n\n") {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        wrap = wrap.child(text(trimmed).font(p.body_font).color(p.text_primary).wrap());
    }
    wrap
}

fn correspondence_drawer(s: &AppState, detail: &MessageDetail, p: &MailPalette) -> El {
    let peer = if detail.summary.from_name.is_empty() {
        detail.summary.from_addr.as_str()
    } else {
        detail.summary.from_name.as_str()
    };
    let latest_note =
        s.db.find_contact_by_email(&detail.summary.from_addr)
            .ok()
            .flatten()
            .and_then(|c| s.db.list_contact_notes(&c.id).ok()?.into_iter().next());

    let mut toggle = row()
        .key("reader/correspondence-toggle")
        .w_full()
        .h(34.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .fill(p.surface_alt)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.divider)
        .on_press(|s: &mut AppState| s.show_correspondence = !s.show_correspondence)
        .child(text(peer).font(p.ui_bold).color(p.text_primary))
        .child(
            text(format!("点击查看往来邮件（{} 封）", s.correspondence.len()))
                .font(p.small_font)
                .color(p.text_muted),
        );
    if let Some(note) = latest_note.as_ref() {
        toggle = toggle.child(
            text(format!("备注：{}", note.content))
                .font(p.tiny_font)
                .color(p.unread_fg)
                .grow(1.0)
                .min_w(0.0)
                .single_line()
                .truncate_fade(),
        );
    } else {
        toggle = toggle.child(el().grow(1.0));
    }
    toggle = toggle.child(
        text(if s.show_correspondence { "▾" } else { "▴" })
            .font(p.small_font)
            .color(p.text_muted)
            .w(14.0),
    );

    if !s.show_correspondence {
        return toggle;
    }

    let mut drawer_rows = col()
        .key("reader/correspondence-list")
        .w_full()
        .max_h(132.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .fill(p.surface);
    for m in &s.correspondence {
        let mid = m.id.clone();
        drawer_rows = drawer_rows.child(
            row()
                .key(format!("corr/{}", m.id))
                .w_full()
                .px(14.0)
                .py(5.0)
                .gap(10.0)
                .center_y()
                .border_sides([1.0, 0.0, 0.0, 0.0], p.divider)
                .on_press(move |s: &mut AppState| s.open_message(&mid))
                .child(
                    text(m.from_name.clone())
                        .font(p.small_font)
                        .color(p.unread_fg)
                        .w(68.0)
                        .single_line(),
                )
                .child(
                    text(m.subject.clone())
                        .font(p.small_font)
                        .color(p.text_primary)
                        .grow(1.0)
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(format_date_short(m.sent_at))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        );
    }

    col().w_full().child(toggle).child(drawer_rows)
}

fn compose_view(s: &AppState, p: &MailPalette) -> El {
    let active_from = s.effective_compose_account();
    let from_label = active_from
        .map(|a| format!("发件人：{} <{}>", a.name, a.email))
        .unwrap_or_else(|| "未绑定发件账号".into());

    let header = row()
        .w_full()
        .h(46.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(
            Button::new("发送")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Contrast)
                .on_press(|s: &mut AppState| s.send_compose())
                .build(&p.kit)
                .key("compose/send"),
        )
        .child(
            Button::new("存草稿")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.save_compose_draft())
                .build(&p.kit)
                .key("compose/save-draft"),
        )
        .child(
            el().w(48.0).child(
                TextInput::new(&s.compose_schedule_mins)
                    .placeholder("30")
                    .width(None)
                    .on_edit(|s: &mut AppState| &mut s.compose_schedule_mins)
                    .build(&p.kit)
                    .key("compose/schedule-mins"),
            ),
        )
        .child(text("分后").font(p.tiny_font).color(p.text_muted))
        .child(
            Button::new("定时发送")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.schedule_compose_send())
                .build(&p.kit)
                .key("compose/schedule-send"),
        )
        .child(
            Button::new(if s.compose_tracking {
                "✓ 已开启追踪"
            } else {
                "开启追踪"
            })
            .control_size(ControlSize::Regular)
            .variant(if s.compose_tracking {
                ButtonVariant::Outline
            } else {
                ButtonVariant::GhostMuted
            })
            .on_press(|s: &mut AppState| s.compose_tracking = !s.compose_tracking)
            .build(&p.kit)
            .key("compose/track-toggle"),
        )
        .child(el().grow(1.0))
        .child(text(from_label).font(p.small_font).color(p.text_muted));

    let format_bar = row()
        .key("compose/format-bar")
        .w_full()
        .h(38.0)
        .px(16.0)
        .gap(6.0)
        .center_y()
        .fill(p.surface_alt)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(fmt_btn("compose/fmt-bold", "B", Mark::Bold, p))
        .child(fmt_btn("compose/fmt-italic", "I", Mark::Italic, p))
        .child(fmt_btn("compose/fmt-underline", "U", Mark::Underline, p))
        .child(fmt_btn("compose/fmt-strike", "S", Mark::Strike, p))
        .child(fmt_btn("compose/fmt-code", "</>", Mark::Code, p))
        .child(
            Button::new("蓝字")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.set_compose_accent_color(Some("#1570d8")))
                .build(&p.kit)
                .key("compose/fmt-blue"),
        )
        .child(
            Button::new(if s.compose_html_mode {
                "富文本"
            } else {
                "HTML 源码"
            })
            .control_size(ControlSize::Regular)
            .variant(ButtonVariant::Outline)
            .on_press(|s: &mut AppState| s.compose_html_mode = !s.compose_html_mode)
            .build(&p.kit)
            .key("compose/html-mode"),
        )
        .child(el().grow(1.0))
        .child(signature_strip(s, p));

    let to_field = compose_field_row(
        "收件人",
        TextInput::new(&s.compose_to)
            .placeholder("recipient@example.com（多个地址用逗号分隔）")
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.compose_to)
            .build(&p.kit)
            .key("compose/to"),
        p,
    );
    let cc_field = compose_field_row(
        "抄送",
        TextInput::new(&s.compose_cc)
            .placeholder("可选，多个地址用逗号分隔")
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.compose_cc)
            .build(&p.kit)
            .key("compose/cc"),
        p,
    );
    let bcc_field = compose_field_row(
        "密送",
        TextInput::new(&s.compose_bcc)
            .placeholder("可选，仅写入 SMTP 信封，不在邮件头暴露")
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.compose_bcc)
            .build(&p.kit)
            .key("compose/bcc"),
        p,
    );
    let subject_field = compose_field_row(
        "主题",
        TextInput::new(&s.compose_subject)
            .placeholder("请输入邮件主题")
            .width(None)
            .on_edit(|s: &mut AppState| &mut s.compose_subject)
            .build(&p.kit)
            .key("compose/subject"),
        p,
    );

    let attach_input_row = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("附件").font(p.ui_bold).color(p.text_secondary).w(56.0))
        .child(
            el().grow(1.0).child(
                TextInput::new(&s.compose_attach_path)
                    .placeholder("输入本地附件文件路径后点击添加（最大 25 MB）")
                    .width(None)
                    .on_edit(|s: &mut AppState| &mut s.compose_attach_path)
                    .build(&p.kit)
                    .key("compose/attach-path"),
            ),
        )
        .child(
            Button::new("添加附件")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.add_attachment_from_path())
                .build(&p.kit)
                .key("compose/attach-add"),
        );

    let mut attach_chips = row().gap(8.0).center_y();
    for (idx, att) in s.compose_attachments.iter().enumerate() {
        attach_chips = attach_chips.child(
            row()
                .key(format!("compose/att/{idx}"))
                .px(8.0)
                .py(4.0)
                .gap(6.0)
                .center_y()
                .radius(4.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(icon(&ICON_CLIP, 12.0).color(p.unread_fg))
                .child(
                    text(format!(
                        "{} ({})",
                        att.filename,
                        format_size(att.data.len() as i64)
                    ))
                    .font(p.tiny_font)
                    .color(p.text_primary),
                )
                .child(
                    el().key(format!("compose/att-rm/{idx}"))
                        .px(4.0)
                        .on_press(move |s: &mut AppState| s.remove_attachment(idx))
                        .child(text("×").font(p.small_font).color(p.text_muted)),
                ),
        );
    }

    // Explicit return_inserts_newline(true) per Rune TextArea contract.
    let editor = TextArea::new(&s.compose_body)
        .placeholder(if s.compose_html_mode {
            "直接输入或粘贴 HTML 邮件源码…"
        } else {
            "请输入邮件正文…（支持上方粗体/斜体/下划线/代码/蓝字与签名）"
        })
        .rows(12)
        .width(None)
        .return_inserts_newline(true)
        .on_edit(|s: &mut AppState| &mut s.compose_body)
        .build(&p.kit)
        .key("compose/body");

    let mut template_bar = row()
        .key("compose/template-bar")
        .w_full()
        .h(36.0)
        .px(16.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
        .child(text("模板：").font(p.tiny_font).color(p.text_muted));
    for tpl in &s.templates {
        let tid = tpl.id.clone();
        let del_tid = tpl.id.clone();
        template_bar = template_bar.child(
            row()
                .key(format!("compose/tpl-chip/{}", tpl.id))
                .gap(4.0)
                .px(8.0)
                .py(3.0)
                .radius(4.0)
                .center_y()
                .fill(p.badge_bg)
                .child(
                    el().key(format!("compose/tpl/{}", tpl.id))
                        .on_press(move |s: &mut AppState| s.apply_template(&tid))
                        .child(text(tpl.name.clone()).font(p.tiny_font).color(p.badge_fg)),
                )
                .child(
                    el().key(format!("compose/tpl-del/{}", tpl.id))
                        .pl(2.0)
                        .on_press(move |s: &mut AppState| s.delete_template(&del_tid))
                        .child(text("×").font(p.tiny_font).color(p.text_muted)),
                ),
        );
    }
    template_bar = template_bar
        .child(el().grow(1.0))
        .child(
            el().w(140.0).child(
                TextInput::new(&s.template_name_input)
                    .placeholder("模板名（可选）")
                    .width(None)
                    .on_edit(|s: &mut AppState| &mut s.template_name_input)
                    .build(&p.kit)
                    .key("compose/tpl-name"),
            ),
        )
        .child(
            Button::new("存为模板")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut AppState| s.save_compose_as_template())
                .build(&p.kit)
                .key("compose/save-tpl"),
        );

    let mut form = col()
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });

    if s.accounts.len() > 1 {
        let cur_id = active_from.map(|a| a.id.as_str());
        let mut from_row = row().w_full().gap(6.0).center_y().child(
            text("发件箱")
                .font(p.ui_bold)
                .color(p.text_secondary)
                .w(56.0),
        );
        for acc in &s.accounts {
            let aid = acc.id.clone();
            let active = cur_id == Some(acc.id.as_str());
            from_row = from_row.child(
                Button::new(format!("{} <{}>", acc.name, acc.email))
                    .control_size(ControlSize::Regular)
                    .variant(if active {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Outline
                    })
                    .on_press(move |s: &mut AppState| s.set_compose_account(aid.clone()))
                    .build(&p.kit)
                    .key(format!("compose/from/{}", acc.id)),
            );
        }
        form = form.child(from_row);
    }

    form = form
        .child(to_field)
        .child(cc_field)
        .child(bcc_field)
        .child(subject_field)
        .child(attach_input_row);

    if !s.compose_attachments.is_empty() {
        form = form.child(attach_chips);
    }
    form = form.child(editor);

    col()
        .key("compose-view")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(header)
        .child(format_bar)
        .child(template_bar)
        .child(form)
}

fn fmt_btn(key: &'static str, label: &'static str, mark: Mark, p: &MailPalette) -> El {
    Button::new(label)
        .control_size(ControlSize::Regular)
        .variant(ButtonVariant::GhostMuted)
        .on_press(move |s: &mut AppState| s.toggle_compose_mark(mark.clone()))
        .build(&p.kit)
        .key(key)
}

fn signature_strip(s: &AppState, p: &MailPalette) -> El {
    let mut r = row().gap(6.0).center_y();
    for sig in &s.signatures {
        let sid = sig.id.clone();
        let active = s.selected_sig_id.as_deref() == Some(sig.id.as_str());
        r = r.child(
            el().key(format!("compose/sig/{}", sig.id))
                .px(8.0)
                .py(3.0)
                .radius(4.0)
                .fill(if active { p.badge_bg } else { p.surface })
                .border(1.0, p.divider)
                .on_press(move |s: &mut AppState| s.apply_selected_signature(&sid))
                .child(text(sig.name.clone()).font(p.tiny_font).color(if active {
                    p.badge_fg
                } else {
                    p.text_secondary
                })),
        );
    }
    r
}

fn compose_field_row(label: &'static str, input: El, p: &MailPalette) -> El {
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(label).font(p.ui_bold).color(p.text_secondary).w(56.0))
        .child(el().grow(1.0).child(input))
}

fn build_account_dialog(s: &AppState, p: &MailPalette, overlays: &mut Vec<El>) {
    if !s.account_dialog_open {
        return;
    }

    let step = s.acct_wizard_step.clamp(1, 3);
    let effective_provider = s.effective_account_provider();
    let is_editing = s.acct_editing_id.is_some();

    let stepper_items: &[(u8, &'static str, &'static str)] = &[
        (1, "1. 选择邮箱", "acct/step-1"),
        (2, "2. 登录验证", "acct/step-2"),
        (3, "3. 服务器设置", "acct/step-3"),
    ];
    let mut stepper = row().key("acct/stepper").w_full().gap(6.0).center_y();
    for &(st, label, key) in stepper_items {
        let active = st == step;
        let done = st < step;
        let disp = if done {
            format!("✓ {label}")
        } else {
            label.to_owned()
        };
        stepper = stepper.child(
            el().key(key)
                .grow(1.0)
                .h(30.0)
                .px(8.0)
                .radius(5.0)
                .center()
                .fill(if active {
                    p.accent
                } else if done {
                    p.badge_bg
                } else {
                    p.surface
                })
                .border(1.0, if active { p.accent } else { p.divider })
                .on_press(move |s: &mut AppState| s.set_account_wizard_step(st))
                .child(
                    text(disp)
                        .font(if active { p.ui_bold } else { p.small_font })
                        .color(if active {
                            Color::srgb(0xFFFFFF)
                        } else if done {
                            p.badge_fg
                        } else {
                            p.text_muted
                        })
                        .single_line(),
                ),
        );
    }

    let status_banner = s.acct_test_status.as_ref().map(|(ok, msg)| {
        el().w_full()
            .px(10.0)
            .py(7.0)
            .radius(5.0)
            .fill(if *ok { p.track_bg } else { p.warn_bg })
            .border(1.0, if *ok { p.track_border } else { p.warn_border })
            .child(
                text(msg.clone())
                    .font(p.small_font)
                    .color(if *ok { p.track_fg } else { p.warn_fg })
                    .wrap(),
            )
    });

    let mut form = col().w_full().padding(14.0).gap(8.0).child(stepper);

    if step == 1 {
        let providers: &[&[(&'static str, &'static str, &'static str)]] = &[
            &[
                ("qq", "QQ 邮箱", "@qq / foxmail"),
                ("netease_163", "网易邮箱", "@163 / 126 / yeah"),
                ("gmail", "Gmail", "Google 邮箱"),
                ("outlook", "Outlook", "Hotmail / 365"),
            ],
            &[
                ("tencent_exmail", "腾讯企业邮", "支持企业自有域名"),
                ("aliyun_mail", "阿里企业邮", "支持企业自有域名"),
                ("netease_qiye", "网易企业邮", "支持企业自有域名"),
                ("custom", "其他 / 自建", "手动 IMAP/SMTP"),
            ],
        ];
        let mut grid = col().w_full().gap(6.0).child(
            text("选择邮箱类型（企业自有域名请直接点选对应企业邮服务商）")
                .font(p.tiny_font)
                .color(p.text_muted),
        );
        for items in providers {
            let mut prow = row().w_full().gap(6.0);
            for &(pid, title, sub) in *items {
                let selected = effective_provider == Some(pid);
                prow = prow.child(
                    col()
                        .key(format!("acct/provider/{pid}"))
                        .grow(1.0)
                        .min_w(0.0)
                        .px(8.0)
                        .py(8.0)
                        .gap(2.0)
                        .radius(6.0)
                        .fill(if selected { p.badge_bg } else { p.surface_alt })
                        .border(
                            if selected { 1.5 } else { 1.0 },
                            if selected { p.accent } else { p.divider },
                        )
                        .on_press(move |s: &mut AppState| s.select_account_provider(pid))
                        .child(
                            text(title)
                                .font(p.ui_bold)
                                .color(if selected { p.badge_fg } else { p.text_primary })
                                .single_line(),
                        )
                        .child(
                            text(sub)
                                .font(p.tiny_font)
                                .color(if selected { p.badge_fg } else { p.text_muted })
                                .single_line()
                                .truncate_fade(),
                        ),
                );
            }
            grid = grid.child(prow);
        }

        let email_placeholder = match effective_provider {
            Some("qq") => "例如：123456@qq.com",
            Some("netease_163") => "例如：name@163.com",
            Some("gmail") => "例如：name@gmail.com",
            Some("outlook") => "例如：name@outlook.com",
            Some("tencent_exmail" | "aliyun_mail" | "netease_qiye") => "例如：name@yourcompany.com",
            _ => "name@qq.com / 163.com / 企业域名",
        };

        form = form
            .child(grid)
            .child(
                row()
                    .w_full()
                    .pt(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("邮箱地址")
                            .font(p.ui_bold)
                            .color(p.text_secondary)
                            .w(78.0),
                    )
                    .child(
                        el().grow(1.0).child(
                            TextInput::new(&s.acct_email)
                                .placeholder(email_placeholder)
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.acct_email)
                                .build(&p.kit)
                                .key("acct/email"),
                        ),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("显示名称")
                            .font(p.ui_bold)
                            .color(p.text_secondary)
                            .w(78.0),
                    )
                    .child(
                        el().grow(1.0).child(
                            TextInput::new(&s.acct_name)
                                .placeholder("选填，例如：工作邮箱（留空默认使用邮箱地址）")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.acct_name)
                                .build(&p.kit)
                                .key("acct/name"),
                        ),
                    ),
            );
        if let Some(banner) = status_banner {
            form = form.child(banner);
        }
        form = form.child(
            row()
                .w_full()
                .pt(6.0)
                .gap(8.0)
                .center_y()
                .child(el().grow(1.0))
                .child(
                    Button::new("取消")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.close_account_dialog())
                        .build(&p.kit)
                        .key("acct/cancel"),
                )
                .child(
                    Button::new("下一步 →")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| s.advance_account_wizard_step1())
                        .build(&p.kit)
                        .key("acct/autofill"),
                ),
        );
    } else if step == 2 {
        let server_summary = if !s.acct_in_host.text.trim().is_empty() {
            format!(
                "{} {} / SMTP {}",
                if s.acct_protocol == AccountProtocol::Imap {
                    "IMAP"
                } else {
                    "POP3"
                },
                s.acct_in_port.text.trim(),
                s.acct_smtp_port.text.trim()
            )
        } else {
            "待第 3 步配置服务器".to_owned()
        };
        let summary_strip = row()
            .w_full()
            .px(10.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .radius(5.0)
            .fill(p.surface_alt)
            .border(1.0, p.divider)
            .child(
                text(format!("{} · {server_summary}", s.acct_email.text.trim()))
                    .font(p.small_font)
                    .color(p.text_primary)
                    .grow(1.0)
                    .min_w(0.0)
                    .single_line()
                    .truncate_fade(),
            )
            .child(
                Button::new("修改邮箱")
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::GhostMuted)
                    .on_press(|s: &mut AppState| s.set_account_wizard_step(1))
                    .build(&p.kit)
                    .key("acct/change-email"),
            );

        let guide_lines: &[&'static str] = match effective_provider {
            Some("qq") => &[
                "1. 网页登录 mail.qq.com → 进入「设置 - 账号」",
                "2. 开启「IMAP/SMTP 服务」",
                "3. 按提示生成 16 位「授权码」填入下方（非 QQ 登录密码）",
            ],
            Some("netease_163") => &[
                "1. 网页登录 mail.163.com →「设置 - POP3/SMTP/IMAP」",
                "2. 开启「IMAP/SMTP 服务」并新增授权密码",
                "3. 将 16 位授权码填入下方（非网页登录密码）",
            ],
            Some("tencent_exmail" | "aliyun_mail" | "netease_qiye") => &[
                "• 若企业开启了安全登录/客户端专用密码，请在网页端「设置 - 客户端设置」生成专用密码。",
                "• 未开启客户端专用密码则直接输入邮箱登录密码。",
            ],
            Some("gmail") => &[
                "• 方式 A（OAuth2）：填写桌面端 Client ID 后点击「浏览器授权」。",
                "• 方式 B（授权码）：切到「密码 / 授权码」，填入两步验证生成的 16 位「应用专用密码」。",
            ],
            Some("outlook") => &[
                "• 推荐使用 OAuth2 Client ID 完成浏览器授权；或切到密码模式填入微软账号「应用密码」。",
            ],
            _ => {
                &["• 请输入邮箱登录密码或授权码，下一步将填写收发服务器（IMAP/POP3 与 SMTP）地址。"]
            }
        };
        let mut guide_box = col()
            .key("acct/guide-box")
            .w_full()
            .px(12.0)
            .py(9.0)
            .gap(4.0)
            .radius(6.0)
            .fill(p.badge_bg)
            .border(1.0, p.divider)
            .child(text("授权码 / 登录引导").font(p.ui_bold).color(p.badge_fg));
        for line in guide_lines {
            guide_box =
                guide_box.child(text(*line).font(p.small_font).color(p.text_primary).wrap());
        }

        let auth_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text("认证方式")
                    .font(p.ui_bold)
                    .color(p.text_secondary)
                    .w(78.0),
            )
            .child(
                Button::new("密码 / 授权码")
                    .control_size(ControlSize::Regular)
                    .variant(if s.acct_auth_mode == AccountAuthMode::Password {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Outline
                    })
                    .on_press(|s: &mut AppState| s.acct_auth_mode = AccountAuthMode::Password)
                    .build(&p.kit)
                    .key("acct/auth-password"),
            )
            .child(
                Button::new("OAuth2")
                    .control_size(ControlSize::Regular)
                    .variant(if s.acct_auth_mode == AccountAuthMode::OAuth2 {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Outline
                    })
                    .on_press(|s: &mut AppState| s.acct_auth_mode = AccountAuthMode::OAuth2)
                    .build(&p.kit)
                    .key("acct/auth-oauth2"),
            );

        form = form.child(summary_strip).child(guide_box).child(auth_row);

        if s.acct_auth_mode == AccountAuthMode::Password {
            form = form.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        text("密码/授权码")
                            .font(p.ui_bold)
                            .color(p.text_secondary)
                            .w(78.0),
                    )
                    .child(
                        el().grow(1.0).child(
                            TextInput::new(&s.acct_password)
                                .placeholder("客户端授权码或密码（AES-256-GCM 加密存储）")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.acct_password)
                                .build(&p.kit)
                                .key("acct/password"),
                        ),
                    ),
            );
        } else {
            let authorized = s
                .acct_oauth_access_token
                .as_deref()
                .is_some_and(|t| !t.is_empty());
            form = form
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("提供商")
                                .font(p.ui_bold)
                                .color(p.text_secondary)
                                .w(78.0),
                        )
                        .child(
                            Button::new("Gmail")
                                .control_size(ControlSize::Regular)
                                .variant(if s.acct_oauth_provider == "gmail" {
                                    ButtonVariant::Contrast
                                } else {
                                    ButtonVariant::Outline
                                })
                                .on_press(|s: &mut AppState| s.acct_oauth_provider = "gmail".into())
                                .build(&p.kit)
                                .key("acct/oauth-gmail"),
                        )
                        .child(
                            Button::new("Outlook")
                                .control_size(ControlSize::Regular)
                                .variant(if s.acct_oauth_provider == "outlook" {
                                    ButtonVariant::Contrast
                                } else {
                                    ButtonVariant::Outline
                                })
                                .on_press(|s: &mut AppState| {
                                    s.acct_oauth_provider = "outlook".into()
                                })
                                .build(&p.kit)
                                .key("acct/oauth-outlook"),
                        )
                        .child(el().grow(1.0))
                        .child(
                            text(if authorized {
                                "已获取令牌"
                            } else {
                                "待授权"
                            })
                            .font(p.tiny_font)
                            .color(if authorized {
                                p.track_fg
                            } else {
                                p.text_muted
                            }),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("Client ID")
                                .font(p.ui_bold)
                                .color(p.text_secondary)
                                .w(78.0),
                        )
                        .child(
                            el().grow(1.0).min_w(0.0).child(
                                TextInput::new(&s.acct_oauth_client_id)
                                    .placeholder("OAuth2 Desktop Client ID")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.acct_oauth_client_id)
                                    .build(&p.kit)
                                    .key("acct/oauth-client-id"),
                            ),
                        )
                        .child(
                            Button::new("浏览器授权")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .disabled(s.acct_busy)
                                .on_press(|s: &mut AppState| s.start_oauth_login())
                                .build(&p.kit)
                                .key("acct/oauth-start"),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("Secret")
                                .font(p.ui_bold)
                                .color(p.text_secondary)
                                .w(78.0),
                        )
                        .child(
                            el().grow(1.0).min_w(0.0).child(
                                TextInput::new(&s.acct_oauth_client_secret)
                                    .placeholder("桌面应用可选 Client Secret（AES-256-GCM 加密）")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.acct_oauth_client_secret)
                                    .build(&p.kit)
                                    .key("acct/oauth-client-secret"),
                            ),
                        ),
                );
        }

        if let Some(banner) = status_banner {
            form = form.child(banner);
        }

        let has_servers = !s.acct_in_host.text.trim().is_empty();
        let mut actions = row().w_full().pt(6.0).gap(6.0).center_y().child(
            Button::new("← 上一步")
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| s.set_account_wizard_step(1))
                .build(&p.kit)
                .key("acct/prev"),
        );
        if has_servers {
            actions = actions
                .child(
                    Button::new("服务器设置")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::GhostMuted)
                        .on_press(|s: &mut AppState| s.set_account_wizard_step(3))
                        .build(&p.kit)
                        .key("acct/to-step3"),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("测试连接")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .disabled(s.acct_busy)
                        .on_press(|s: &mut AppState| s.submit_test_connection())
                        .build(&p.kit)
                        .key("acct/test"),
                )
                .child(
                    Button::new("取消")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.close_account_dialog())
                        .build(&p.kit)
                        .key("acct/cancel"),
                )
                .child(
                    Button::new(if is_editing {
                        "保存修改"
                    } else {
                        "完成添加"
                    })
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::Contrast)
                    .disabled(s.acct_busy)
                    .on_press(|s: &mut AppState| s.submit_save_account())
                    .build(&p.kit)
                    .key("acct/save"),
                );
        } else {
            actions = actions
                .child(el().grow(1.0))
                .child(
                    Button::new("取消")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.close_account_dialog())
                        .build(&p.kit)
                        .key("acct/cancel"),
                )
                .child(
                    Button::new("下一步：服务器设置 →")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| s.set_account_wizard_step(3))
                        .build(&p.kit)
                        .key("acct/to-step3"),
                );
        }
        form = form.child(actions);
    } else {
        let proto_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text("收信协议")
                    .font(p.ui_bold)
                    .color(p.text_secondary)
                    .w(78.0),
            )
            .child(
                Button::new("IMAP")
                    .control_size(ControlSize::Regular)
                    .variant(if s.acct_protocol == AccountProtocol::Imap {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Outline
                    })
                    .on_press(|s: &mut AppState| {
                        s.set_account_protocol(AccountProtocol::Imap);
                    })
                    .build(&p.kit)
                    .key("acct/proto-imap"),
            )
            .child(
                Button::new("POP3")
                    .control_size(ControlSize::Regular)
                    .variant(if s.acct_protocol == AccountProtocol::Pop3 {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Outline
                    })
                    .on_press(|s: &mut AppState| {
                        s.set_account_protocol(AccountProtocol::Pop3);
                    })
                    .build(&p.kit)
                    .key("acct/proto-pop3"),
            )
            .child(el().grow(1.0))
            .child(
                Button::new(match s.acct_tls {
                    TlsSecurity::ImplicitTls => "SSL/TLS",
                    TlsSecurity::StartTls => "STARTTLS",
                    TlsSecurity::Plain => "明文(测试)",
                })
                .control_size(ControlSize::Regular)
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut AppState| {
                    s.acct_tls = match s.acct_tls {
                        TlsSecurity::ImplicitTls => TlsSecurity::StartTls,
                        TlsSecurity::StartTls => TlsSecurity::ImplicitTls,
                        TlsSecurity::Plain => TlsSecurity::ImplicitTls,
                    };
                })
                .build(&p.kit)
                .key("acct/tls-toggle"),
            );

        let in_server_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text(if s.acct_protocol == AccountProtocol::Imap {
                    "IMAP 服务器"
                } else {
                    "POP3 服务器"
                })
                .font(p.ui_bold)
                .color(p.text_secondary)
                .w(78.0),
            )
            .child(
                el().grow(1.0).child(
                    TextInput::new(&s.acct_in_host)
                        .placeholder("imap.qq.com")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.acct_in_host)
                        .build(&p.kit)
                        .key("acct/in-host"),
                ),
            )
            .child(
                el().w(80.0).child(
                    TextInput::new(&s.acct_in_port)
                        .placeholder("993")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.acct_in_port)
                        .build(&p.kit)
                        .key("acct/in-port"),
                ),
            );

        let smtp_row = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text("SMTP 服务器")
                    .font(p.ui_bold)
                    .color(p.text_secondary)
                    .w(78.0),
            )
            .child(
                el().grow(1.0).child(
                    TextInput::new(&s.acct_smtp_host)
                        .placeholder("smtp.qq.com")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.acct_smtp_host)
                        .build(&p.kit)
                        .key("acct/smtp-host"),
                ),
            )
            .child(
                el().w(80.0).child(
                    TextInput::new(&s.acct_smtp_port)
                        .placeholder("465")
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.acct_smtp_port)
                        .build(&p.kit)
                        .key("acct/smtp-port"),
                ),
            );

        form = form
            .child(
                text(format!(
                    "邮箱：{} · 收发服务器与加密端口",
                    s.acct_email.text.trim()
                ))
                .font(p.small_font)
                .color(p.text_secondary),
            )
            .child(proto_row)
            .child(in_server_row)
            .child(smtp_row);
        if let Some(banner) = status_banner {
            form = form.child(banner);
        }
        form = form.child(
            row()
                .w_full()
                .pt(6.0)
                .gap(8.0)
                .center_y()
                .child(
                    Button::new("← 上一步")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.set_account_wizard_step(2))
                        .build(&p.kit)
                        .key("acct/prev"),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("测试连接")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .disabled(s.acct_busy)
                        .on_press(|s: &mut AppState| s.submit_test_connection())
                        .build(&p.kit)
                        .key("acct/test"),
                )
                .child(
                    Button::new("取消")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Ghost)
                        .on_press(|s: &mut AppState| s.close_account_dialog())
                        .build(&p.kit)
                        .key("acct/cancel"),
                )
                .child(
                    Button::new(if is_editing {
                        "保存修改"
                    } else {
                        "完成添加"
                    })
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::Contrast)
                    .disabled(s.acct_busy)
                    .on_press(|s: &mut AppState| s.submit_save_account())
                    .build(&p.kit)
                    .key("acct/save"),
                ),
        );
    }

    let dlg_title = if is_editing {
        "编辑邮箱账号"
    } else {
        "添加邮箱账号"
    };
    Dialog::new("add-account", dlg_title)
        .description("按向导选择服务商并完成授权，常见邮箱免填服务器参数。")
        .width(560.0)
        .fit()
        .open(true)
        .on_close(|s: &mut AppState| s.close_account_dialog())
        .child(form)
        .build(&p.kit, overlays);
}

fn secondary_module_view(s: &AppState, p: &MailPalette) -> El {
    if s.active_rail == RailModule::Contacts {
        return crm_module_view(s, p);
    }
    if s.active_rail == RailModule::Campaigns {
        return campaigns_module_view(s, p);
    }
    if s.active_rail == RailModule::Tracking {
        return tracking_module_view(s, p);
    }
    if s.active_rail == RailModule::Ai {
        return ai_module_view(s, p);
    }

    let (title, desc) = match s.active_rail {
        RailModule::Todo => ("待办邮件", "汇总已标旗与三天内未回复的待处理邮件"),
        RailModule::Contacts => ("客户管理 (CRM)", ""),
        RailModule::Campaigns => (
            "客户群发中心",
            "群发单显与 CSV/Excel 精准分发、逐封预览与限流队列",
        ),
        RailModule::Tracking => (
            "邮件追踪动态",
            "实时聚合打开、链接点击、回复与 DSN 退信事件",
        ),
        RailModule::Ai => (
            "外部 AI 接入（MCP）",
            "安全暴露本地 MCP 工具，所有发信请求必须经人工审批",
        ),
        RailModule::Attachments => (
            "附件管理中心",
            "内容寻址去重存储（SHA-256 + zstd），支持检索与导出",
        ),
        RailModule::Settings => (
            "系统设置与账号管理",
            "管理已绑定邮箱、邮件规则、导入导出、一键备份还原与 AES-256-GCM 密钥库",
        ),
        RailModule::Mail => ("邮箱", ""),
    };

    let mut content = col()
        .key("secondary-scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .padding(24.0)
        .gap(14.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(text(title).font(p.title_font).color(p.text_primary))
        .child(text(desc).font(p.ui_font).color(p.text_secondary).wrap());

    match s.active_rail {
        RailModule::Settings => {
            content = content.child(
                col()
                    .w_full()
                    .padding(14.0)
                    .gap(8.0)
                    .radius(6.0)
                    .fill(p.surface_alt)
                    .border(1.0, p.divider)
                    .child(text("数据目录、凭据加密与自动同步").font(p.ui_bold).color(p.text_primary))
                    .child(
                        text(if s.is_portable_storage {
                            format!("存储路径：{}（绿色便携模式 · 随程序目录迁移）", s.data_dir_display)
                        } else {
                            format!("存储路径：{}", s.data_dir_display)
                        })
                        .font(p.small_font)
                        .color(p.text_secondary),
                    )
                    .child(
                        text(format!("密钥模式：{}", s.key_store_mode.label_zh()))
                            .font(p.small_font)
                            .color(p.text_secondary),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                el().grow(1.0).min_w(160.0).child(
                                    TextInput::new(&s.vault_new_password)
                                        .placeholder("设置主密码（至少 6 位，启用 Argon2id + AES-256-GCM 锁定）")
                                        .width(None)
                                        .on_edit(|s: &mut AppState| &mut s.vault_new_password)
                                        .build(&p.kit)
                                        .key("settings/vault-pw"),
                                ),
                            )
                            .child(
                                Button::new("启用主密码")
                                    .control_size(ControlSize::Regular)
                                    .variant(ButtonVariant::Outline)
                                    .on_press(|s: &mut AppState| s.enable_vault_master_password())
                                    .build(&p.kit)
                                    .key("settings/vault-enable"),
                            )
                            .child(
                                Button::new("切回系统凭据")
                                    .control_size(ControlSize::Regular)
                                    .variant(ButtonVariant::GhostMuted)
                                    .on_press(|s: &mut AppState| s.disable_vault_master_password())
                                    .build(&p.kit)
                                    .key("settings/vault-disable"),
                            ),
                    )
                    .child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                text("自动定时同步间隔（分钟，0 为关闭）：")
                                    .font(p.small_font)
                                    .color(p.text_secondary),
                            )
                            .child(
                                el().w(72.0).child(
                                    TextInput::new(&s.auto_sync_mins)
                                        .placeholder("5")
                                        .width(None)
                                        .on_edit(|s: &mut AppState| &mut s.auto_sync_mins)
                                        .build(&p.kit)
                                        .key("settings/sync-mins"),
                                ),
                            )
                            .child(
                                Button::new("保存间隔")
                                    .control_size(ControlSize::Regular)
                                    .variant(ButtonVariant::Outline)
                                    .on_press(|s: &mut AppState| s.save_auto_sync_interval())
                                    .build(&p.kit)
                                    .key("settings/sync-save"),
                            ),
                    ),
            );
            content = content.child(
                row()
                    .w_full()
                    .center_y()
                    .child(
                        text("已绑定邮箱账号")
                            .font(p.ui_bold)
                            .color(p.text_primary)
                            .grow(1.0),
                    )
                    .child(
                        Button::new("+ 添加邮箱")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| s.open_account_dialog())
                            .build(&p.kit)
                            .key("settings/add-account"),
                    ),
            );
            for acc in &s.accounts {
                let edit_id = acc.id.clone();
                let sync_id = acc.id.clone();
                let del_id = acc.id.clone();
                content = content.child(
                    row()
                        .key(format!("settings/acc/{}", acc.id))
                        .w_full()
                        .padding(12.0)
                        .gap(10.0)
                        .center_y()
                        .radius(6.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.divider)
                        .child(
                            col()
                                .grow(1.0)
                                .gap(2.0)
                                .child(text(acc.name.clone()).font(p.ui_bold).color(p.text_primary))
                                .child(
                                    text(format!(
                                        "{} · {}",
                                        acc.email,
                                        acc.protocol.to_ascii_uppercase()
                                    ))
                                    .font(p.small_font)
                                    .color(p.text_muted),
                                ),
                        )
                        .child(
                            Button::new("编辑")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(move |s: &mut AppState| {
                                    s.open_edit_account_dialog(&edit_id)
                                })
                                .build(&p.kit)
                                .key(format!("settings/edit/{}", acc.id)),
                        )
                        .child(
                            Button::new("同步")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(move |s: &mut AppState| {
                                    s.trigger_sync_account(sync_id.clone())
                                })
                                .build(&p.kit)
                                .key(format!("settings/sync/{}", acc.id)),
                        )
                        .child(
                            Button::new("删除")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::GhostMuted)
                                .on_press(move |s: &mut AppState| s.delete_account(del_id.clone()))
                                .build(&p.kit)
                                .key(format!("settings/del/{}", acc.id)),
                        ),
                );
            }

            let mut sigs_card = col()
                .key("settings/sigs-card")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(text("邮件签名管理").font(p.ui_bold).color(p.text_primary));
            for sig in &s.signatures {
                let sid = sig.id.clone();
                let def_id = sig.id.clone();
                let preview = crate::state::strip_html_tags(&sig.html_body).replace('\n', " ");
                let def_ctrl = if sig.is_default {
                    el().px(7.0)
                        .py(2.0)
                        .radius(4.0)
                        .fill(p.badge_bg)
                        .child(text("默认").font(p.tiny_font).color(p.badge_fg))
                } else {
                    Button::new("设为默认")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut AppState| s.set_default_signature(&def_id))
                        .build(&p.kit)
                        .key(format!("settings/sig-default/{}", sig.id))
                };
                sigs_card = sigs_card.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(text(sig.name.clone()).font(p.ui_bold).color(p.text_primary))
                        .child(
                            text(crate::state::truncate_chars(&preview, 44))
                                .font(p.tiny_font)
                                .color(p.text_muted)
                                .grow(1.0)
                                .single_line(),
                        )
                        .child(def_ctrl)
                        .child(
                            Button::new("删除")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::GhostMuted)
                                .on_press(move |s: &mut AppState| s.delete_signature(&sid))
                                .build(&p.kit)
                                .key(format!("settings/sig-del/{}", sig.id)),
                        ),
                );
            }
            sigs_card = sigs_card.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().w(140.0).child(
                            TextInput::new(&s.sig_new_name)
                                .placeholder("签名名称")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.sig_new_name)
                                .build(&p.kit)
                                .key("settings/sig-name"),
                        ),
                    )
                    .child(
                        el().grow(1.0).min_w(160.0).child(
                            TextInput::new(&s.sig_new_body)
                                .placeholder("签名正文（例如：周明 | 商务拓展）")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.sig_new_body)
                                .build(&p.kit)
                                .key("settings/sig-body"),
                        ),
                    )
                    .child(
                        Button::new("新增签名")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppState| s.create_signature())
                            .build(&p.kit)
                            .key("settings/sig-add"),
                    ),
            );
            content = content.child(sigs_card);

            let mut tags_card = col()
                .key("settings/tags-card")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(text("邮件标签管理").font(p.ui_bold).color(p.text_primary));
            for chunk in s.tags.chunks(5) {
                let mut tag_list_row = row().w_full().gap(8.0).center_y();
                for tag in chunk {
                    let tid = tag.id.clone();
                    let dot = parse_hex_color(&tag.color, p.accent);
                    tag_list_row = tag_list_row.child(
                        row()
                            .px(8.0)
                            .py(3.0)
                            .gap(6.0)
                            .center_y()
                            .radius(4.0)
                            .fill(p.surface)
                            .border(1.0, p.divider)
                            .child(el().size(8.0, 8.0).radius(4.0).fill(dot))
                            .child(
                                text(tag.name.clone())
                                    .font(p.small_font)
                                    .color(p.text_primary),
                            )
                            .child(
                                el().key(format!("settings/tag-del/{}", tag.id))
                                    .px(4.0)
                                    .on_press(move |s: &mut AppState| s.delete_tag(&tid))
                                    .child(text("×").font(p.small_font).color(p.text_muted)),
                            ),
                    );
                }
                tags_card = tags_card.child(tag_list_row);
            }
            tags_card = tags_card.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().grow(1.0).min_w(160.0).child(
                            TextInput::new(&s.tag_new_name)
                                .placeholder("新标签名称（例如：重要客户 / 财务发票）")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.tag_new_name)
                                .build(&p.kit)
                                .key("settings/tag-name"),
                        ),
                    )
                    .child(
                        Button::new("新增标签")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppState| s.create_tag())
                            .build(&p.kit)
                            .key("settings/tag-add"),
                    ),
            );
            content = content.child(tags_card);

            let mut rules_card = col()
                .key("settings/rules-card")
                .w_full()
                .padding(14.0)
                .gap(10.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(format!("邮件规则引擎（{} 条）", s.rules.len()))
                                .font(p.ui_bold)
                                .color(p.text_primary)
                                .grow(1.0),
                        )
                        .child(
                            Button::new("立即执行收件箱规则")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.run_rules_on_inbox())
                                .build(&p.kit)
                                .key("settings/rules-run"),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(140.0).child(
                                TextInput::new(&s.rule_name)
                                    .placeholder("规则名称（可选）")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.rule_name)
                                    .build(&p.kit)
                                    .key("settings/rule-name"),
                            ),
                        )
                        .child(
                            el().grow(1.0).min_w(140.0).child(
                                TextInput::new(&s.rule_keyword)
                                    .placeholder("主题或发件人包含关键词")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.rule_keyword)
                                    .build(&p.kit)
                                    .key("settings/rule-keyword"),
                            ),
                        )
                        .child(
                            Button::new(format!("动作：{}", s.rule_action_label()))
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.cycle_rule_action_kind())
                                .build(&p.kit)
                                .key("settings/rule-action-cycle"),
                        )
                        .child(
                            Button::new("新建规则")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Contrast)
                                .on_press(|s: &mut AppState| s.create_quick_rule())
                                .build(&p.kit)
                                .key("settings/rule-add"),
                        ),
                );
            for rule in &s.rules {
                let toggle_id = rule.id.clone();
                let del_id = rule.id.clone();
                let cond_summary = rule
                    .conditions
                    .iter()
                    .map(|c| c.value.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                rules_card = rules_card.child(
                    row()
                        .key(format!("settings/rule/{}", rule.id))
                        .w_full()
                        .px(10.0)
                        .py(8.0)
                        .gap(8.0)
                        .center_y()
                        .radius(4.0)
                        .fill(p.surface)
                        .border(1.0, p.divider)
                        .child(
                            col()
                                .grow(1.0)
                                .gap(2.0)
                                .child(
                                    text(rule.name.clone())
                                        .font(p.ui_bold)
                                        .color(p.text_primary),
                                )
                                .child(
                                    text(format!("关键词：{cond_summary}"))
                                        .font(p.tiny_font)
                                        .color(p.text_muted),
                                ),
                        )
                        .child(
                            Button::new(if rule.enabled {
                                "已启用"
                            } else {
                                "已停用"
                            })
                            .control_size(ControlSize::Regular)
                            .variant(if rule.enabled {
                                ButtonVariant::Outline
                            } else {
                                ButtonVariant::GhostMuted
                            })
                            .on_press(move |s: &mut AppState| s.toggle_rule(&toggle_id))
                            .build(&p.kit)
                            .key(format!("settings/rule-toggle/{}", rule.id)),
                        )
                        .child(
                            Button::new("删除")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::GhostMuted)
                                .on_press(move |s: &mut AppState| s.delete_rule(&del_id))
                                .build(&p.kit)
                                .key(format!("settings/rule-del/{}", rule.id)),
                        ),
                );
            }
            content = content.child(rules_card);

            let mut update_card = col()
                .key("settings/update-card")
                .w_full()
                .padding(12.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(format!(
                                "软件更新策略（当前 v{}）",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .font(p.ui_bold)
                            .color(p.text_primary)
                            .grow(1.0),
                        )
                        .child(
                            Button::new(format!("策略：{}", s.update_settings.policy.label_zh()))
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.cycle_update_policy())
                                .build(&p.kit)
                                .key("settings/update-policy"),
                        )
                        .child(
                            Button::new(format!("通道：{}", s.update_settings.channel.label_zh()))
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.toggle_update_channel())
                                .build(&p.kit)
                                .key("settings/update-channel"),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(0.0).child(
                                TextInput::new(&s.update_feed_input)
                                    .placeholder(
                                        "https://api.github.com/repos/HeLingQi/rustmail/releases",
                                    )
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.update_feed_input)
                                    .build(&p.kit)
                                    .key("settings/update-feed"),
                            ),
                        )
                        .child(
                            Button::new("保存策略")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| { let _ = s.save_update_settings(); })
                                .build(&p.kit)
                                .key("settings/update-save"),
                        )
                        .child(
                            Button::new(if s.update_checking {
                                "检查中…"
                            } else {
                                "立即检查更新"
                            })
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| s.trigger_check_update())
                            .build(&p.kit)
                            .key("settings/update-check"),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(0.0).child(
                                TextInput::new(&s.update_pubkey_input)
                                    .placeholder(
                                        if rustmail_proto::update::builtin_update_pubkey().is_some()
                                        {
                                            "Ed25519 公钥（已内置编译期公钥，留空即使用内置公钥）"
                                        } else {
                                            "Ed25519 公钥（64 位十六进制，填后自动验证 SHA256SUMS.txt.sig）"
                                        },
                                    )
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.update_pubkey_input)
                                    .build(&p.kit)
                                    .key("settings/update-pubkey"),
                            ),
                        )
                        .child(
                            Button::new(if s.update_settings.require_signature {
                                "强制验签：开"
                            } else {
                                "强制验签：关"
                            })
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppState| s.toggle_update_require_signature())
                            .build(&p.kit)
                            .key("settings/update-require-sig"),
                        ),
                );
            if let Some(skipped) = s.update_settings.skipped_version.as_deref() {
                update_card = update_card.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(format!("已忽略版本：v{skipped}"))
                                .font(p.tiny_font)
                                .color(p.text_muted)
                                .grow(1.0),
                        )
                        .child(
                            Button::new("清除已忽略版本")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::GhostMuted)
                                .on_press(|s: &mut AppState| s.clear_skipped_update())
                                .build(&p.kit)
                                .key("settings/update-clear-skip"),
                        ),
                );
            }
            if let Some(rel) = s.update_available.as_ref() {
                let sha_label = if rel.signature_verified && rel.asset_sha256.is_some() {
                    "Ed25519 签名 + SHA-256 已验证"
                } else if rel.asset_sha256.is_some() {
                    "仅 SHA-256（未配置验签公钥）"
                } else {
                    "无匹配校验文件"
                };
                update_card = update_card.child(
                    col()
                        .w_full()
                        .padding(10.0)
                        .gap(6.0)
                        .radius(5.0)
                        .fill(p.surface)
                        .border(1.0, p.accent)
                        .child(
                            row()
                                .w_full()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    text(format!("发现新版本 v{} · {sha_label}", rel.version))
                                        .font(p.ui_bold)
                                        .color(p.text_primary)
                                        .grow(1.0),
                                )
                                .child(
                                    Button::new(if s.update_downloading {
                                        "下载校验中…"
                                    } else {
                                        "下载并校验"
                                    })
                                    .control_size(ControlSize::Regular)
                                    .variant(ButtonVariant::Contrast)
                                    .on_press(|s: &mut AppState| s.download_available_update())
                                    .build(&p.kit)
                                    .key("settings/update-download"),
                                )
                                .child(
                                    Button::new("打开 Release 页")
                                        .control_size(ControlSize::Regular)
                                        .variant(ButtonVariant::Outline)
                                        .on_press(|s: &mut AppState| s.open_available_update_page())
                                        .build(&p.kit)
                                        .key("settings/update-open-url"),
                                )
                                .child(
                                    Button::new("忽略此版本")
                                        .control_size(ControlSize::Regular)
                                        .variant(ButtonVariant::GhostMuted)
                                        .on_press(|s: &mut AppState| s.skip_available_update())
                                        .build(&p.kit)
                                        .key("settings/update-skip"),
                                ),
                        )
                        .child(
                            text(if rel.notes.trim().is_empty() {
                                "暂无更新说明。".to_owned()
                            } else {
                                rel.notes.clone()
                            })
                            .font(p.small_font)
                            .color(p.text_secondary)
                            .wrap(),
                        ),
                );
            } else if let Some(msg) = s.update_status_text.as_deref() {
                update_card =
                    update_card.child(text(msg).font(p.small_font).color(p.text_secondary).wrap());
            }
            content = content.child(update_card);

            let io_card = col()
                .key("settings/io-card")
                .w_full()
                .padding(14.0)
                .gap(10.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    text("导入导出、便携打包与备份还原")
                        .font(p.ui_bold)
                        .color(p.text_primary),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(160.0).child(
                                TextInput::new(&s.io_file_path)
                                    .placeholder("EML / MBOX / Foxmail .box 文件路径")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.io_file_path)
                                    .build(&p.kit)
                                    .key("settings/io-path"),
                            ),
                        )
                        .child(
                            Button::new("导入邮件")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.import_mail_file())
                                .build(&p.kit)
                                .key("settings/io-import"),
                        )
                        .child(
                            Button::new("导出当前夹")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.export_current_folder_mbox())
                                .build(&p.kit)
                                .key("settings/io-export"),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(160.0).child(
                                TextInput::new(&s.backup_zip_path)
                                    .placeholder("目标 ZIP 路径（留空打包到程序目录/rustmail-portable.zip）")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.backup_zip_path)
                                    .build(&p.kit)
                                    .key("settings/backup-path"),
                            ),
                        )
                        .child(
                            Button::new("打包程序+数据")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Contrast)
                                .on_press(|s: &mut AppState| s.create_portable_bundle())
                                .build(&p.kit)
                                .key("settings/portable-pack"),
                        )
                        .child(
                            Button::new("仅备份数据")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.create_backup())
                                .build(&p.kit)
                                .key("settings/backup-create"),
                        )
                        .child(
                            Button::new("从备份还原")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.restore_backup())
                                .build(&p.kit)
                                .key("settings/backup-restore"),
                        ),
                )
                .child(
                    text("提示：程序旁存在 data/ 目录或 data/.portable 时自动启用绿色便携模式，换电脑直接解压整个目录即可保留邮件、附件与账号。")
                        .font(p.tiny_font)
                        .color(p.text_muted)
                        .wrap(),
                );
            content = content.child(io_card);
        }
        RailModule::Tracking => {
            for ev in s.db.list_recent_track_events(20).unwrap_or_default() {
                content = content.child(
                    row()
                        .key(format!("sec-ev/{}", ev.id))
                        .padding(12.0)
                        .gap(10.0)
                        .radius(6.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.divider)
                        .child(text(ev.kind.label_zh()).font(p.ui_bold).color(p.unread_fg))
                        .child(
                            text(ev.detail.unwrap_or_default())
                                .font(p.ui_font)
                                .color(p.text_primary)
                                .grow(1.0),
                        )
                        .child(
                            text(format_date_full(ev.occurred_at))
                                .font(p.tiny_font)
                                .color(p.text_muted),
                        ),
                );
            }
        }
        RailModule::Attachments => {
            let q = s.attach_search.text.trim();
            let search_opt = (!q.is_empty()).then_some(q);
            content = content.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().grow(1.0).min_w(160.0).child(
                            TextInput::new(&s.attach_search)
                                .placeholder("搜索附件名、主题或发件人")
                                .leading_icon(&rune_kit::glyphs::SEARCH)
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.attach_search)
                                .build(&p.kit)
                                .key("attach/search"),
                        ),
                    )
                    .child(
                        el().w(260.0).child(
                            TextInput::new(&s.attach_export_dir)
                                .placeholder("导出目录（留空默认临时目录）")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.attach_export_dir)
                                .build(&p.kit)
                                .key("attach/export-dir"),
                        ),
                    ),
            );
            for item in s.db.list_attachment_items(search_opt).unwrap_or_default() {
                let aid = item.meta.id.clone();
                content = content.child(
                    row()
                        .key(format!("sec-att/{}", item.meta.id))
                        .w_full()
                        .padding(12.0)
                        .gap(10.0)
                        .center_y()
                        .radius(6.0)
                        .fill(p.surface_alt)
                        .border(1.0, p.divider)
                        .child(icon(&ICON_CLIP, 14.0).color(p.unread_fg))
                        .child(
                            col()
                                .grow(1.0)
                                .gap(2.0)
                                .child(
                                    text(item.meta.filename)
                                        .font(p.ui_bold)
                                        .color(p.text_primary),
                                )
                                .child(
                                    text(format!(
                                        "{} · {} · {}",
                                        item.from_name,
                                        item.subject,
                                        format_date_short(item.sent_at)
                                    ))
                                    .font(p.tiny_font)
                                    .color(p.text_muted),
                                ),
                        )
                        .child(
                            text(item.meta.content_type)
                                .font(p.small_font)
                                .color(p.text_muted),
                        )
                        .child(
                            text(format_size(item.meta.size_bytes))
                                .font(p.small_font)
                                .color(p.text_secondary),
                        )
                        .child(
                            Button::new("导出")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(move |s: &mut AppState| s.export_attachment(&aid))
                                .build(&p.kit)
                                .key(format!("attach/export/{}", item.meta.id)),
                        ),
                );
            }
        }
        RailModule::Todo => {
            let flagged = s.db.list_flagged_messages().unwrap_or_default();
            let mut flagged_sec = col()
                .key("todo/flagged-section")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    text(format!("已标旗待办（{}）", flagged.len()))
                        .font(p.ui_bold)
                        .color(p.text_primary),
                );
            if flagged.is_empty() {
                flagged_sec = flagged_sec.child(
                    text("暂无已标旗邮件")
                        .font(p.small_font)
                        .color(p.text_muted),
                );
            } else {
                for m in flagged {
                    let open_id = m.id.clone();
                    let done_id = m.id.clone();
                    flagged_sec = flagged_sec.child(
                        row()
                            .w_full()
                            .gap(8.0)
                            .center_y()
                            .child(
                                row()
                                    .key(format!("todo/open/{}", m.id))
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .padding(8.0)
                                    .gap(8.0)
                                    .radius(5.0)
                                    .fill(p.surface)
                                    .border(1.0, p.divider)
                                    .on_press(move |s: &mut AppState| {
                                        s.active_rail = RailModule::Mail;
                                        s.active_tab_id = "tab-mailbox".into();
                                        s.open_message(&open_id);
                                    })
                                    .child(
                                        text(m.from_name)
                                            .font(p.ui_bold)
                                            .color(p.unread_fg)
                                            .w(80.0),
                                    )
                                    .child(
                                        text(m.subject)
                                            .font(p.ui_font)
                                            .color(p.text_primary)
                                            .grow(1.0)
                                            .single_line(),
                                    )
                                    .child(
                                        text(format_date_short(m.sent_at))
                                            .font(p.tiny_font)
                                            .color(p.text_muted),
                                    ),
                            )
                            .child(
                                Button::new("完成")
                                    .control_size(ControlSize::Regular)
                                    .variant(ButtonVariant::Outline)
                                    .on_press(move |s: &mut AppState| s.unflag_message(&done_id))
                                    .build(&p.kit)
                                    .key(format!("todo/unflag/{}", m.id)),
                            ),
                    );
                }
            }
            content = content.child(flagged_sec);

            let unreplied =
                s.db.list_saved_search(&SavedSearchKind::UnrepliedThreeDays, s.now_ts())
                    .unwrap_or_default();
            let mut unrep_sec = col()
                .key("todo/unreplied-section")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    text(format!("三天内未回复（{}）", unreplied.len()))
                        .font(p.ui_bold)
                        .color(p.text_primary),
                );
            for m in unreplied {
                let open_id = m.id.clone();
                let reply_id = m.id.clone();
                unrep_sec = unrep_sec.child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            row()
                                .key(format!("sec-todo/{}", m.id))
                                .grow(1.0)
                                .min_w(0.0)
                                .padding(8.0)
                                .gap(8.0)
                                .radius(5.0)
                                .fill(p.surface)
                                .border(1.0, p.divider)
                                .on_press(move |s: &mut AppState| {
                                    s.active_rail = RailModule::Mail;
                                    s.active_tab_id = "tab-mailbox".into();
                                    s.open_message(&open_id);
                                })
                                .child(text(m.from_name).font(p.ui_bold).color(p.unread_fg).w(80.0))
                                .child(
                                    text(m.subject)
                                        .font(p.ui_font)
                                        .color(p.text_primary)
                                        .grow(1.0)
                                        .single_line(),
                                )
                                .child(
                                    text(format_date_short(m.sent_at))
                                        .font(p.tiny_font)
                                        .color(p.text_muted),
                                ),
                        )
                        .child(
                            Button::new("回复")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(move |s: &mut AppState| s.quick_reply_message(&reply_id))
                                .build(&p.kit)
                                .key(format!("todo/reply/{}", m.id)),
                        ),
                );
            }
            content = content.child(unrep_sec);

            let scheduled = s.db.list_pending_scheduled_sends().unwrap_or_default();
            let mut sched_sec = col()
                .key("todo/scheduled-section")
                .w_full()
                .padding(14.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface_alt)
                .border(1.0, p.divider)
                .child(
                    text(format!("定时待发队列（{}）", scheduled.len()))
                        .font(p.ui_bold)
                        .color(p.text_primary),
                );
            if scheduled.is_empty() {
                sched_sec = sched_sec.child(
                    text("暂无排队中的定时邮件")
                        .font(p.small_font)
                        .color(p.text_muted),
                );
            } else {
                for sc in scheduled {
                    let cancel_id = sc.id.clone();
                    let to_label = sc
                        .draft
                        .to_addrs
                        .first()
                        .map(|(_, a)| a.as_str())
                        .unwrap_or("(无收件人)");
                    sched_sec = sched_sec.child(
                        row()
                            .w_full()
                            .padding(8.0)
                            .gap(8.0)
                            .center_y()
                            .radius(5.0)
                            .fill(p.surface)
                            .border(1.0, p.divider)
                            .child(
                                col()
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .gap(2.0)
                                    .child(
                                        text(sc.draft.subject)
                                            .font(p.ui_bold)
                                            .color(p.text_primary)
                                            .single_line(),
                                    )
                                    .child(
                                        text(format!(
                                            "发往 {to_label} · 计划 {}",
                                            format_date_full(sc.send_at)
                                        ))
                                        .font(p.tiny_font)
                                        .color(p.text_muted),
                                    ),
                            )
                            .child(
                                Button::new("取消定时")
                                    .control_size(ControlSize::Regular)
                                    .variant(ButtonVariant::Outline)
                                    .on_press(move |s: &mut AppState| {
                                        s.cancel_scheduled_send_by_id(&cancel_id)
                                    })
                                    .build(&p.kit)
                                    .key(format!("todo/cancel-sched/{}", sc.id)),
                            ),
                    );
                }
            }
            content = content.child(sched_sec);
        }
        _ => {
            content = content.child(
                Button::new("返回收件箱")
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppState| {
                        s.active_rail = RailModule::Mail;
                        s.active_tab_id = "tab-mailbox".into();
                    })
                    .build(&p.kit)
                    .key("secondary/back-mail"),
            );
        }
    }

    el().key("secondary-view")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(content)
}

fn crm_module_view(s: &AppState, p: &MailPalette) -> El {
    let q = s.crm_search.text.trim().to_ascii_lowercase();
    let filtered: Vec<_> = s
        .contacts
        .iter()
        .filter(|c| {
            let group_ok = match s.crm_group_filter.as_deref() {
                None => true,
                Some(gid) => c.group_id.as_deref() == Some(gid),
            };
            let text_ok = q.is_empty()
                || c.name.to_ascii_lowercase().contains(&q)
                || c.email.to_ascii_lowercase().contains(&q)
                || c.company
                    .as_deref()
                    .is_some_and(|co| co.to_ascii_lowercase().contains(&q));
            group_ok && text_ok
        })
        .collect();

    let group_name = |gid: Option<&str>| -> Option<&str> {
        let id = gid?;
        s.contact_groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.name.as_str())
    };

    let mut list_col = col().w_full();
    for c in &filtered {
        let cid = c.id.clone();
        let selected = s.selected_contact_id.as_deref() == Some(c.id.as_str());
        let meta = [c.company.as_deref(), group_name(c.group_id.as_deref())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
        list_col = list_col.child(
            col()
                .key(format!("crm/contact/{}", c.id))
                .w_full()
                .px(12.0)
                .py(9.0)
                .gap(2.0)
                .fill(if selected {
                    p.row_selected_bg
                } else {
                    p.surface
                })
                .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
                .on_press(move |s: &mut AppState| s.select_contact(cid.clone()))
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(c.name.clone())
                                .font(p.ui_bold)
                                .color(if selected {
                                    p.row_selected_fg
                                } else {
                                    p.text_primary
                                })
                                .grow(1.0)
                                .single_line(),
                        )
                        .child(
                            text(meta)
                                .font(p.tiny_font)
                                .color(if selected {
                                    p.row_selected_sub
                                } else {
                                    p.text_muted
                                })
                                .single_line(),
                        ),
                )
                .child(
                    text(c.email.clone())
                        .font(p.small_font)
                        .color(if selected {
                            p.row_selected_sub
                        } else {
                            p.text_secondary
                        })
                        .single_line()
                        .truncate_fade(),
                ),
        );
    }

    let left = col()
        .key("crm/left")
        .w(370.0)
        .h_full()
        .min_h(0.0)
        .fill(p.sidebar_bg)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.divider)
        .child(
            row()
                .w_full()
                .h(42.0)
                .px(12.0)
                .gap(8.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
                .child(
                    text("客户管理 (CRM)")
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0),
                )
                .child(
                    text(format!("{} 位", filtered.len()))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        )
        .child(
            col()
                .w_full()
                .padding(10.0)
                .gap(6.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
                .child(
                    TextInput::new(&s.crm_search)
                        .placeholder("搜索客户姓名、邮箱或公司")
                        .leading_icon(&rune_kit::glyphs::SEARCH)
                        .width(None)
                        .on_edit(|s: &mut AppState| &mut s.crm_search)
                        .build(&p.kit)
                        .key("crm/search"),
                )
                .child({
                    let mut grp_col = col().w_full().gap(4.0);
                    let mut first_row = row().w_full().gap(4.0).center_y().child(
                        el().key("crm/group-all")
                            .px(6.0)
                            .py(2.0)
                            .radius(4.0)
                            .fill(if s.crm_group_filter.is_none() {
                                p.badge_bg
                            } else {
                                p.surface
                            })
                            .border(1.0, p.divider)
                            .on_press(|s: &mut AppState| s.crm_group_filter = None)
                            .child(text("全部").font(p.tiny_font).color(
                                if s.crm_group_filter.is_none() {
                                    p.badge_fg
                                } else {
                                    p.text_secondary
                                },
                            )),
                    );
                    for g in s.contact_groups.iter().take(3) {
                        let gid = g.id.clone();
                        let active = s.crm_group_filter.as_deref() == Some(g.id.as_str());
                        first_row = first_row.child(
                            el().key(format!("crm/group/{}", g.id))
                                .px(6.0)
                                .py(2.0)
                                .radius(4.0)
                                .fill(if active { p.badge_bg } else { p.surface })
                                .border(1.0, p.divider)
                                .on_press(move |s: &mut AppState| {
                                    s.crm_group_filter = Some(gid.clone())
                                })
                                .child(text(g.name.clone()).font(p.tiny_font).color(if active {
                                    p.badge_fg
                                } else {
                                    p.text_secondary
                                })),
                        );
                    }
                    grp_col = grp_col.child(first_row);
                    if s.contact_groups.len() > 3 {
                        for chunk in s.contact_groups[3..].chunks(4) {
                            let mut extra_row = row().w_full().gap(4.0).center_y();
                            for g in chunk {
                                let gid = g.id.clone();
                                let active = s.crm_group_filter.as_deref() == Some(g.id.as_str());
                                extra_row = extra_row.child(
                                    el().key(format!("crm/group/{}", g.id))
                                        .px(6.0)
                                        .py(2.0)
                                        .radius(4.0)
                                        .fill(if active { p.badge_bg } else { p.surface })
                                        .border(1.0, p.divider)
                                        .on_press(move |s: &mut AppState| {
                                            s.crm_group_filter = Some(gid.clone())
                                        })
                                        .child(text(g.name.clone()).font(p.tiny_font).color(
                                            if active { p.badge_fg } else { p.text_secondary },
                                        )),
                                );
                            }
                            grp_col = grp_col.child(extra_row);
                        }
                    }
                    grp_col
                })
                .child(
                    col()
                        .w_full()
                        .pt(6.0)
                        .gap(6.0)
                        .border_sides([1.0, 0.0, 0.0, 0.0], p.divider)
                        .child(
                            text(if s.crm_editing_contact_id.is_some() {
                                "编辑客户资料"
                            } else {
                                "快速新增客户"
                            })
                            .font(p.tiny_font)
                            .color(p.text_muted),
                        )
                        .child(
                            row()
                                .w_full()
                                .gap(6.0)
                                .child(
                                    el().grow(1.0).child(
                                        TextInput::new(&s.new_contact_name)
                                            .placeholder("姓名")
                                            .width(None)
                                            .on_edit(|s: &mut AppState| &mut s.new_contact_name)
                                            .build(&p.kit)
                                            .key("crm/new-name"),
                                    ),
                                )
                                .child(
                                    el().grow(1.0).child(
                                        TextInput::new(&s.new_contact_email)
                                            .placeholder("邮箱")
                                            .width(None)
                                            .on_edit(|s: &mut AppState| &mut s.new_contact_email)
                                            .build(&p.kit)
                                            .key("crm/new-email"),
                                    ),
                                ),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            el().grow(1.0).child(
                                TextInput::new(&s.new_contact_company)
                                    .placeholder("公司")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.new_contact_company)
                                    .build(&p.kit)
                                    .key("crm/new-company"),
                            ),
                        )
                        .child(
                            el().grow(1.0).child(
                                TextInput::new(&s.new_contact_group)
                                    .placeholder("分组")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.new_contact_group)
                                    .build(&p.kit)
                                    .key("crm/new-group"),
                            ),
                        )
                        .child(
                            Button::new(if s.crm_editing_contact_id.is_some() {
                                "更新"
                            } else {
                                "保存"
                            })
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| s.create_contact())
                            .build(&p.kit)
                            .key("crm/contact-save"),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            el().grow(1.0).child(
                                TextInput::new(&s.crm_csv_path)
                                    .placeholder("通讯录 CSV 路径")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.crm_csv_path)
                                    .build(&p.kit)
                                    .key("crm/csv-path"),
                            ),
                        )
                        .child(
                            Button::new("导入")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.import_contacts_from_csv())
                                .build(&p.kit)
                                .key("crm/csv-import"),
                        )
                        .child(
                            Button::new("导出")
                                .control_size(ControlSize::Regular)
                                .variant(ButtonVariant::Outline)
                                .on_press(|s: &mut AppState| s.export_contacts_to_csv())
                                .build(&p.kit)
                                .key("crm/csv-export"),
                        ),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .w_full()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list_col),
        );

    let selected = s
        .selected_contact_id
        .as_deref()
        .and_then(|id| s.contacts.iter().find(|c| c.id == id));

    let right = if let Some(contact) = selected {
        let email = contact.email.clone();
        let meta = [
            contact.company.as_deref(),
            group_name(contact.group_id.as_deref()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");

        let mut detail_col = col()
            .grow(1.0)
            .w_full()
            .min_h(0.0)
            .padding(20.0)
            .gap(14.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                row()
                    .w_full()
                    .pb(12.0)
                    .gap(10.0)
                    .center_y()
                    .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
                    .child(
                        col()
                            .grow(1.0)
                            .gap(4.0)
                            .child(
                                text(contact.name.clone())
                                    .font(p.title_font)
                                    .color(p.text_primary),
                            )
                            .child(
                                text(if meta.is_empty() {
                                    contact.email.clone()
                                } else {
                                    format!("{} · {meta}", contact.email)
                                })
                                .font(p.small_font)
                                .color(p.text_secondary),
                            ),
                    )
                    .child({
                        let edit_cid = contact.id.clone();
                        Button::new("编辑")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(move |s: &mut AppState| s.start_edit_contact(&edit_cid))
                            .build(&p.kit)
                            .key("crm/contact-edit")
                    })
                    .child(
                        Button::new("删除")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::GhostMuted)
                            .on_press(|s: &mut AppState| s.delete_selected_contact())
                            .build(&p.kit)
                            .key("crm/contact-delete"),
                    )
                    .child(
                        Button::new("写邮件")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(move |s: &mut AppState| s.open_compose_tab(&email, ""))
                            .build(&p.kit)
                            .key("crm/compose-btn"),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().grow(1.0).child(
                            TextInput::new(&s.new_contact_note)
                                .placeholder("添加客户跟进备注…")
                                .width(None)
                                .on_edit(|s: &mut AppState| &mut s.new_contact_note)
                                .build(&p.kit)
                                .key("crm/note-input"),
                        ),
                    )
                    .child(
                        Button::new("添加备注")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppState| s.add_note_to_selected_contact())
                            .build(&p.kit)
                            .key("crm/note-add"),
                    ),
            )
            .child(
                text(format!("跟进备注（{} 条）", s.contact_notes.len()))
                    .font(p.ui_bold)
                    .color(p.text_primary),
            );

        for note in &s.contact_notes {
            detail_col = detail_col.child(
                row()
                    .key(format!("crm/note/{}", note.id))
                    .w_full()
                    .px(12.0)
                    .py(8.0)
                    .gap(10.0)
                    .radius(5.0)
                    .fill(p.surface_alt)
                    .border(1.0, p.divider)
                    .child(
                        text(note.content.clone())
                            .font(p.ui_font)
                            .color(p.text_primary)
                            .grow(1.0)
                            .wrap(),
                    )
                    .child(
                        text(format_date_full(note.created_at))
                            .font(p.tiny_font)
                            .color(p.text_muted),
                    ),
            );
        }

        detail_col = detail_col.child(
            text(format!("往来邮件（{} 封）", s.contact_correspondence.len()))
                .font(p.ui_bold)
                .color(p.text_primary),
        );
        for m in &s.contact_correspondence {
            let mid = m.id.clone();
            detail_col = detail_col.child(
                row()
                    .key(format!("crm/mail/{}", m.id))
                    .w_full()
                    .px(12.0)
                    .py(8.0)
                    .gap(10.0)
                    .center_y()
                    .radius(5.0)
                    .fill(p.surface_alt)
                    .border(1.0, p.divider)
                    .on_press(move |s: &mut AppState| {
                        s.active_rail = RailModule::Mail;
                        s.active_tab_id = "tab-mailbox".into();
                        s.open_message(&mid);
                    })
                    .child(
                        text(m.from_name.clone())
                            .font(p.small_font)
                            .color(p.unread_fg)
                            .w(80.0)
                            .single_line(),
                    )
                    .child(
                        text(m.subject.clone())
                            .font(p.ui_font)
                            .color(p.text_primary)
                            .grow(1.0)
                            .single_line()
                            .truncate_fade(),
                    )
                    .child(
                        text(format_date_short(m.sent_at))
                            .font(p.tiny_font)
                            .color(p.text_muted),
                    ),
            );
        }

        detail_col
    } else {
        col().grow(1.0).h_full().center().child(
            text("请选择或新建一位客户")
                .font(p.ui_font)
                .color(p.text_muted),
        )
    };

    row()
        .key("crm-view")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(left)
        .child(right)
}

fn campaigns_module_view(s: &AppState, p: &MailPalette) -> El {
    let mut list_col = col().w_full();
    if s.campaigns.is_empty() {
        list_col = list_col.child(
            col()
                .w_full()
                .py(32.0)
                .center()
                .child(text("暂无群发任务").font(p.small_font).color(p.text_muted)),
        );
    } else {
        for c in &s.campaigns {
            let cid = c.id.clone();
            let selected = s.selected_campaign_id.as_deref() == Some(c.id.as_str());
            let pct = if c.stats.total == 0 {
                0.0
            } else {
                (c.stats.sent as f32 / c.stats.total as f32).clamp(0.0, 1.0)
            };
            let status_color = if selected {
                p.row_selected_fg
            } else {
                match c.status {
                    CampaignStatus::Completed => Color::srgb(0x059669),
                    CampaignStatus::Running => p.accent,
                    CampaignStatus::Failed | CampaignStatus::Aborted => Color::srgb(0xDC2626),
                    _ => p.text_muted,
                }
            };
            let bar_fill_w = (276.0 * pct).max(if c.stats.sent > 0 { 4.0 } else { 0.0 });
            let sub_meta = if c.stats.failed > 0 {
                format!(
                    "{} · {}/{} · 失败{}",
                    c.mode.label_zh(),
                    c.stats.sent,
                    c.stats.total,
                    c.stats.failed
                )
            } else {
                format!(
                    "{} · 已发 {}/{}",
                    c.mode.label_zh(),
                    c.stats.sent,
                    c.stats.total
                )
            };
            list_col = list_col.child(
                col()
                    .key(format!("camp/item/{}", c.id))
                    .w_full()
                    .px(12.0)
                    .py(10.0)
                    .gap(5.0)
                    .fill(if selected {
                        p.row_selected_bg
                    } else {
                        p.surface
                    })
                    .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
                    .on_press(move |s: &mut AppState| s.select_campaign(cid.clone()))
                    .child(
                        row()
                            .w_full()
                            .gap(6.0)
                            .center_y()
                            .child(
                                text(c.name.clone())
                                    .font(p.ui_bold)
                                    .color(if selected {
                                        p.row_selected_fg
                                    } else {
                                        p.text_primary
                                    })
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .single_line()
                                    .truncate_fade(),
                            )
                            .child(
                                text(c.status.label_zh())
                                    .font(p.tiny_font)
                                    .color(status_color)
                                    .single_line(),
                            ),
                    )
                    .child(
                        text(sub_meta)
                            .font(p.tiny_font)
                            .color(if selected {
                                p.row_selected_sub
                            } else {
                                p.text_muted
                            })
                            .single_line(),
                    )
                    .child(
                        el().w_full()
                            .h(4.0)
                            .radius(2.0)
                            .fill(if selected {
                                Color::srgba(0xFFFF_FF44)
                            } else {
                                p.divider
                            })
                            .child(el().w(bar_fill_w).h(4.0).radius(2.0).fill(if selected {
                                Color::srgb(0xFFFFFF)
                            } else {
                                p.accent
                            })),
                    ),
            );
        }
    }

    let left = col()
        .key("camp/left")
        .w(310.0)
        .h_full()
        .min_h(0.0)
        .fill(p.sidebar_bg)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.divider)
        .child(
            row()
                .w_full()
                .h(42.0)
                .px(12.0)
                .gap(8.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], p.divider)
                .child(
                    text("客户群发中心")
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0),
                )
                .child(
                    text(format!("{} 个任务", s.campaigns.len()))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        )
        .child(
            col()
                .grow(1.0)
                .w_full()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list_col),
        );

    let mut config_card = col()
        .key("camp/config-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    Button::new("群发单显")
                        .control_size(ControlSize::Regular)
                        .variant(if s.campaign_mode == CampaignMode::Individual {
                            ButtonVariant::Contrast
                        } else {
                            ButtonVariant::Outline
                        })
                        .on_press(|s: &mut AppState| s.campaign_mode = CampaignMode::Individual)
                        .build(&p.kit)
                        .key("camp/mode-individual"),
                )
                .child(
                    Button::new("精准分发")
                        .control_size(ControlSize::Regular)
                        .variant(if s.campaign_mode == CampaignMode::PrecisionDispatch {
                            ButtonVariant::Contrast
                        } else {
                            ButtonVariant::Outline
                        })
                        .on_press(|s: &mut AppState| {
                            s.campaign_mode = CampaignMode::PrecisionDispatch
                        })
                        .build(&p.kit)
                        .key("camp/mode-precision"),
                )
                .child(
                    Button::new(if s.campaign_multi_account {
                        "多账号轮询：开"
                    } else {
                        "多账号轮询：关"
                    })
                    .control_size(ControlSize::Regular)
                    .variant(ButtonVariant::Outline)
                    .on_press(|s: &mut AppState| {
                        s.campaign_multi_account = !s.campaign_multi_account
                    })
                    .build(&p.kit)
                    .key("camp/multi-acc"),
                )
                .child(el().grow(1.0))
                .child(text("封/分").font(p.tiny_font).color(p.text_muted))
                .child(
                    el().w(62.0).child(
                        TextInput::new(&s.campaign_rate_per_min)
                            .placeholder("20")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.campaign_rate_per_min)
                            .build(&p.kit)
                            .key("camp/rate"),
                    ),
                )
                .child(text("日配额").font(p.tiny_font).color(p.text_muted))
                .child(
                    el().w(74.0).child(
                        TextInput::new(&s.campaign_daily_quota)
                            .placeholder("1000")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.campaign_daily_quota)
                            .build(&p.kit)
                            .key("camp/quota"),
                    ),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    el().w(240.0).child(
                        TextInput::new(&s.campaign_name)
                            .placeholder("群发任务名称")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.campaign_name)
                            .build(&p.kit)
                            .key("camp/name"),
                    ),
                )
                .child(
                    el().grow(1.0).min_w(140.0).child(
                        TextInput::new(&s.campaign_data_path)
                            .placeholder("CSV / TSV / Excel (.xlsx/.xls) 文件路径")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.campaign_data_path)
                            .build(&p.kit)
                            .key("camp/file-path"),
                    ),
                )
                .child(
                    Button::new("导入表格")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.load_campaign_file())
                        .build(&p.kit)
                        .key("camp/import-file"),
                )
                .child(
                    Button::new("从客户导入")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.load_campaign_from_crm())
                        .build(&p.kit)
                        .key("camp/import-crm"),
                ),
        );

    if s.campaign_mode == CampaignMode::Individual {
        config_card = config_card.child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(160.0).child(
                        TextInput::new(&s.campaign_manual_recipients)
                            .placeholder("手工收件人：张三 <a@example.com>, b@example.com")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.campaign_manual_recipients)
                            .build(&p.kit)
                            .key("camp/manual-input"),
                    ),
                )
                .child(
                    Button::new("解析收件人")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.load_campaign_from_manual())
                        .build(&p.kit)
                        .key("camp/parse-manual"),
                ),
        );
    }

    let mut vars_row = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(text("插入变量：").font(p.tiny_font).color(p.text_muted));
    for col_name in s.campaign_loaded_dataset.headers.iter().take(6) {
        let cname = col_name.clone();
        vars_row = vars_row.child(
            el().key(format!("camp/var/{col_name}"))
                .px(8.0)
                .py(3.0)
                .radius(4.0)
                .fill(p.badge_bg)
                .on_press(move |s: &mut AppState| s.insert_campaign_var(&cname))
                .child(
                    text(format!("{{{{{col_name}}}}}"))
                        .font(p.tiny_font)
                        .color(p.badge_fg),
                ),
        );
    }
    vars_row = vars_row.child(el().grow(1.0)).child(
        Button::new("+ 随机变量")
            .control_size(ControlSize::Regular)
            .variant(ButtonVariant::GhostMuted)
            .on_press(|s: &mut AppState| s.insert_campaign_spintax())
            .build(&p.kit)
            .key("camp/insert-spintax"),
    );
    config_card = config_card.child(vars_row);

    let total_preview = s.campaign_loaded_dataset.rows.len();
    let cur_preview = if total_preview == 0 {
        0
    } else {
        s.campaign_preview_idx.min(total_preview - 1) + 1
    };
    let preview_box = if let Some(mail) = s.preview_current_campaign_mail() {
        let mut pcol = col()
            .key("camp/preview-box")
            .w_full()
            .padding(10.0)
            .gap(4.0)
            .radius(5.0)
            .fill(p.surface)
            .border(1.0, p.divider)
            .child(
                text(format!(
                    "收件人：{} <{}>",
                    if mail.to_name.is_empty() {
                        "-"
                    } else {
                        &mail.to_name
                    },
                    mail.to_email
                ))
                .font(p.small_font)
                .color(p.unread_fg),
            )
            .child(
                text(format!("主题：{}", mail.subject))
                    .font(p.ui_bold)
                    .color(p.text_primary)
                    .wrap(),
            )
            .child(
                text(mail.text_body)
                    .font(p.small_font)
                    .color(p.text_secondary)
                    .wrap(),
            );
        if !mail.attachment_paths.is_empty() {
            pcol = pcol.child(
                text(format!("附件：{}", mail.attachment_paths.join("，")))
                    .font(p.tiny_font)
                    .color(p.text_muted),
            );
        }
        if !mail.missing_vars.is_empty() {
            pcol = pcol.child(
                text(format!("缺失变量：{}", mail.missing_vars.join(", ")))
                    .font(p.tiny_font)
                    .color(p.warn_fg),
            );
        }
        pcol
    } else {
        col()
            .key("camp/preview-box")
            .w_full()
            .padding(10.0)
            .radius(5.0)
            .fill(p.surface)
            .border(1.0, p.divider)
            .child(
                text("导入数据或解析收件人后，可在此逐封预览变量与随机文案效果")
                    .font(p.small_font)
                    .color(p.text_muted),
            )
    };

    let editor_card = col()
        .key("camp/editor-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(text("主题").font(p.ui_bold).color(p.text_secondary).w(38.0))
                .child(
                    el().grow(1.0).child(
                        TextInput::new(&s.campaign_subject)
                            .placeholder("支持 {{变量}} 与 {随机1|随机2}")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.campaign_subject)
                            .build(&p.kit)
                            .key("camp/subject"),
                    ),
                ),
        )
        .child(
            TextArea::new(&s.campaign_body)
                .placeholder("输入邮件正文模板，支持 {{姓名}} / {{公司|贵司}} 与 {您好|你好}")
                .rows(4)
                .width(None)
                .return_inserts_newline(true)
                .on_edit(|s: &mut AppState| &mut s.campaign_body)
                .build(&p.kit)
                .key("camp/body"),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    text(format!("逐封预览（{cur_preview}/{total_preview}）"))
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0),
                )
                .child(
                    Button::new("上一封")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.preview_prev())
                        .build(&p.kit)
                        .key("camp/preview-prev"),
                )
                .child(
                    Button::new("下一封")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.preview_next())
                        .build(&p.kit)
                        .key("camp/preview-next"),
                )
                .child(
                    Button::new("创建并入队")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| s.create_campaign_from_editor())
                        .build(&p.kit)
                        .key("camp/create-queue"),
                ),
        )
        .child(preview_box);

    let mut right_scroll = col()
        .key("camp/right-scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .padding(16.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(config_card)
        .child(editor_card);

    if let Some(camp) = s
        .selected_campaign_id
        .as_deref()
        .and_then(|id| s.campaigns.iter().find(|c| c.id == id))
    {
        let mut queue_card = col()
            .key("camp/queue-card")
            .w_full()
            .padding(14.0)
            .gap(8.0)
            .radius(6.0)
            .fill(p.surface_alt)
            .border(1.0, p.divider)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        col()
                            .grow(1.0)
                            .gap(2.0)
                            .child(
                                text(format!("{}（{}）", camp.name, camp.status.label_zh()))
                                    .font(p.ui_bold)
                                    .color(p.text_primary),
                            )
                            .child(
                                text(format!(
                                    "总计 {} · 待发 {} · 已发 {} · 待重试 {} · 失败 {}",
                                    camp.stats.total,
                                    camp.stats.pending,
                                    camp.stats.sent,
                                    camp.stats.retry_scheduled,
                                    camp.stats.failed
                                ))
                                .font(p.tiny_font)
                                .color(p.text_muted),
                            ),
                    )
                    .child(
                        Button::new("开始 / 续发")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(|s: &mut AppState| s.start_or_resume_campaign())
                            .build(&p.kit)
                            .key("camp/start"),
                    )
                    .child(
                        Button::new("暂停")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppState| s.pause_selected_campaign())
                            .build(&p.kit)
                            .key("camp/pause"),
                    )
                    .child(
                        Button::new("重试失败项")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(|s: &mut AppState| s.retry_failed_selected_campaign())
                            .build(&p.kit)
                            .key("camp/retry-failed"),
                    )
                    .child(
                        Button::new("删除")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::GhostMuted)
                            .on_press(|s: &mut AppState| s.delete_selected_campaign())
                            .build(&p.kit)
                            .key("camp/delete"),
                    ),
            );

        for r in &s.campaign_recipients_view {
            let rid = r.id.clone();
            let badge_color = match r.status {
                RecipientStatus::Sent => Color::srgb(0x059669),
                RecipientStatus::Failed => Color::srgb(0xDC2626),
                RecipientStatus::RetryScheduled => Color::srgb(0xD97706),
                RecipientStatus::Sending => p.accent,
                _ => p.text_muted,
            };
            let err_or_acc = r
                .last_error
                .clone()
                .or_else(|| r.assigned_account_id.clone())
                .unwrap_or_default();
            let mut rrow = row()
                .key(format!("camp/rcpt/{}", r.id))
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .radius(4.0)
                .fill(p.surface)
                .border(1.0, p.divider)
                .child(
                    text(r.status.label_zh())
                        .font(p.tiny_font)
                        .color(badge_color)
                        .w(44.0),
                )
                .child(
                    text(r.email.clone())
                        .font(p.small_font)
                        .color(p.text_primary)
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(format!("尝试 {}", r.attempts))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                )
                .child(
                    text(err_or_acc)
                        .font(p.tiny_font)
                        .color(p.text_muted)
                        .w(130.0)
                        .single_line()
                        .truncate_fade(),
                );
            if matches!(
                r.status,
                RecipientStatus::Failed
                    | RecipientStatus::RetryScheduled
                    | RecipientStatus::Skipped
            ) {
                rrow = rrow.child(
                    Button::new("重试")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(move |s: &mut AppState| s.retry_single_campaign_recipient(&rid))
                        .build(&p.kit)
                        .key(format!("camp/rcpt-retry/{}", r.id)),
                );
            }
            queue_card = queue_card.child(rrow);
        }
        right_scroll = right_scroll.child(queue_card);
    }

    row()
        .key("campaigns-view")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(left)
        .child(right_scroll)
}

fn tracking_module_view(s: &AppState, p: &MailPalette) -> El {
    let tracked = s.db.list_tracked_messages(20).unwrap_or_default();
    let events = s.db.list_recent_track_events(30).unwrap_or_default();
    let opens = events
        .iter()
        .filter(|e| e.kind == TrackEventKind::Opened)
        .count();
    let clicks = events
        .iter()
        .filter(|e| e.kind == TrackEventKind::Clicked)
        .count();
    let replies = events
        .iter()
        .filter(|e| e.kind == TrackEventKind::Replied)
        .count();
    let bounces = events
        .iter()
        .filter(|e| e.kind == TrackEventKind::Bounced)
        .count();
    let mpp = events.iter().filter(|e| e.is_privacy_proxy).count();

    let cfg_card = col()
        .key("track/cfg-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("自建追踪服务端配置（rustmail-tracker）")
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0),
                )
                .child(
                    Button::new(if s.tracker_enabled {
                        "已启用追踪改写"
                    } else {
                        "未启用"
                    })
                    .control_size(ControlSize::Regular)
                    .variant(if s.tracker_enabled {
                        ButtonVariant::Contrast
                    } else {
                        ButtonVariant::Outline
                    })
                    .on_press(|s: &mut AppState| s.tracker_enabled = !s.tracker_enabled)
                    .build(&p.kit)
                    .key("track/enabled"),
                )
                .child(
                    Button::new("保存配置")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.save_tracker_config())
                        .build(&p.kit)
                        .key("track/save-cfg"),
                )
                .child(
                    Button::new("同步追踪事件")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| s.trigger_sync_tracking())
                        .build(&p.kit)
                        .key("track/sync-now"),
                ),
        )
        .child(
            col()
                .w_full()
                .gap(8.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(160.0).child(
                                TextInput::new(&s.tracker_base_url)
                                    .placeholder("追踪域名，如 https://track.example.com")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.tracker_base_url)
                                    .build(&p.kit)
                                    .key("track/base-url"),
                            ),
                        )
                        .child(text("自打开忽略(秒)").font(p.tiny_font).color(p.text_muted))
                        .child(
                            el().w(64.0).child(
                                TextInput::new(&s.tracker_grace_secs)
                                    .placeholder("10")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.tracker_grace_secs)
                                    .build(&p.kit)
                                    .key("track/grace"),
                            ),
                        ),
                )
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            el().grow(1.0).min_w(140.0).child(
                                TextInput::new(&s.tracker_api_token)
                                    .placeholder("API Bearer Token")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.tracker_api_token)
                                    .build(&p.kit)
                                    .key("track/api-token"),
                            ),
                        )
                        .child(
                            el().grow(1.0).min_w(140.0).child(
                                TextInput::new(&s.tracker_secret)
                                    .placeholder("HMAC 签名密钥")
                                    .width(None)
                                    .on_edit(|s: &mut AppState| &mut s.tracker_secret)
                                    .build(&p.kit)
                                    .key("track/secret"),
                            ),
                        ),
                ),
        );

    let stats_row = row()
        .key("track/stats-row")
        .w_full()
        .gap(10.0)
        .child(stat_tile("已追踪邮件", tracked.len(), p.text_primary, p))
        .child(stat_tile("打开", opens, Color::srgb(0x0EA5E9), p))
        .child(stat_tile("链接点击", clicks, Color::srgb(0x2563EB), p))
        .child(stat_tile("客户回复", replies, Color::srgb(0x10B981), p))
        .child(stat_tile("DSN 退信", bounces, Color::srgb(0xEF4444), p))
        .child(stat_tile("隐私代理预加载", mpp, p.warn_fg, p));

    let mut tracked_card = col()
        .key("track/messages-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            text(format!("已追踪邮件（{} 封）", tracked.len()))
                .font(p.ui_bold)
                .color(p.text_primary),
        );
    for m in &tracked {
        let mid = m.id.clone();
        tracked_card = tracked_card.child(
            row()
                .key(format!("track/msg/{}", m.id))
                .w_full()
                .px(10.0)
                .py(7.0)
                .gap(10.0)
                .center_y()
                .radius(4.0)
                .fill(p.surface)
                .border(1.0, p.divider)
                .on_press(move |s: &mut AppState| {
                    s.active_rail = RailModule::Mail;
                    s.active_tab_id = "tab-mailbox".into();
                    s.show_tracking = true;
                    s.open_message(&mid);
                })
                .child(
                    el().px(6.0).py(2.0).radius(3.0).fill(p.track_bg).child(
                        text(m.track_status.label_zh())
                            .font(p.tiny_font)
                            .color(p.track_fg),
                    ),
                )
                .child(
                    text(m.subject.clone())
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(m.to_addrs.join(", "))
                        .font(p.small_font)
                        .color(p.text_secondary)
                        .w(190.0)
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(format_date_full(m.sent_at))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        );
    }

    let mut timeline_card = col()
        .key("track/events-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            text(format!("实时互动时间线（{} 条）", events.len()))
                .font(p.ui_bold)
                .color(p.text_primary),
        );
    for ev in &events {
        let dot_color = match ev.kind {
            TrackEventKind::Replied => Color::srgb(0x10B981),
            TrackEventKind::Clicked => Color::srgb(0x2563EB),
            TrackEventKind::Opened => Color::srgb(0x0EA5E9),
            TrackEventKind::Bounced => Color::srgb(0xEF4444),
            TrackEventKind::Sent => p.text_muted,
        };
        let meta = match (&ev.location, &ev.ip) {
            (Some(loc), Some(ip)) => format!("{loc} · {ip}"),
            (Some(loc), None) => loc.clone(),
            (None, Some(ip)) => ip.clone(),
            _ => String::new(),
        };
        let mut r = row()
            .key(format!("track/ev/{}", ev.id))
            .w_full()
            .px(10.0)
            .py(7.0)
            .gap(8.0)
            .center_y()
            .radius(4.0)
            .fill(p.surface)
            .border(1.0, p.divider)
            .child(el().size(8.0, 8.0).radius(4.0).fill(dot_color))
            .child(
                text(ev.kind.label_zh())
                    .font(p.ui_bold)
                    .color(p.text_primary),
            );
        if ev.is_privacy_proxy {
            r = r.child(
                el().px(6.0)
                    .py(1.0)
                    .radius(3.0)
                    .fill(p.warn_bg)
                    .border(1.0, p.warn_border)
                    .child(
                        text("可能为隐私代理预加载")
                            .font(p.tiny_font)
                            .color(p.warn_fg),
                    ),
            );
        }
        r = r
            .child(
                text(ev.detail.clone().unwrap_or_default())
                    .font(p.small_font)
                    .color(p.text_secondary)
                    .grow(1.0)
                    .min_w(0.0)
                    .single_line()
                    .truncate_fade(),
            )
            .child(text(meta).font(p.tiny_font).color(p.text_muted))
            .child(
                text(format_date_full(ev.occurred_at))
                    .font(p.tiny_font)
                    .color(p.text_muted),
            );
        timeline_card = timeline_card.child(r);
    }

    let scroll = col()
        .key("track/scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .padding(20.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text("邮件追踪动态")
                .font(p.title_font)
                .color(p.text_primary),
        )
        .child(cfg_card)
        .child(stats_row)
        .child(tracked_card)
        .child(timeline_card);

    el().key("tracking-view")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(scroll)
}

fn stat_tile(label: &'static str, value: usize, value_color: Color, p: &MailPalette) -> El {
    col()
        .grow(1.0)
        .padding(12.0)
        .gap(4.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(text(label).font(p.tiny_font).color(p.text_muted))
        .child(
            text(format!("{value}"))
                .font(p.title_font)
                .color(value_color),
        )
}

fn ai_module_view(s: &AppState, p: &MailPalette) -> El {
    let pending_count = s
        .ai_approvals
        .iter()
        .filter(|a| a.status == AiApprovalStatus::Pending)
        .count();

    let mcp_card = col()
        .key("ai/mcp-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("本地 MCP 服务（仅限 127.0.0.1 环回）")
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0),
                )
                .child(
                    Button::new("保存配置")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| s.save_ai_settings())
                        .build(&p.kit)
                        .key("ai/save-cfg"),
                )
                .child(
                    Button::new(if s.mcp_http_running {
                        "停止 HTTP 服务"
                    } else {
                        "启动 HTTP 服务"
                    })
                    .control_size(ControlSize::Regular)
                    .variant(if s.mcp_http_running {
                        ButtonVariant::Outline
                    } else {
                        ButtonVariant::Contrast
                    })
                    .on_press(|s: &mut AppState| s.toggle_mcp_http_server())
                    .build(&p.kit)
                    .key("ai/mcp-toggle"),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    el().w(200.0).child(
                        TextInput::new(&s.mcp_bind_addr)
                            .placeholder("127.0.0.1:8787")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.mcp_bind_addr)
                            .build(&p.kit)
                            .key("ai/mcp-bind"),
                    ),
                )
                .child(
                    el().grow(1.0).min_w(160.0).child(
                        TextInput::new(&s.mcp_bearer_token)
                            .placeholder("MCP Bearer Token（必填，常量时间校验）")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.mcp_bearer_token)
                            .build(&p.kit)
                            .key("ai/mcp-token"),
                    ),
                ),
        )
        .child(
            text("stdio 接入命令：rustmail-mcp --stdio   |   暴露 7 个工具（零凭据泄露，发信强制入审批队列）")
                .font(p.tiny_font)
                .color(p.text_muted),
        );

    let mut approval_card = col()
        .key("ai/approval-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            text(format!("待人工审批发信队列（待审批 {pending_count} 条）"))
                .font(p.ui_bold)
                .color(p.text_primary),
        );
    if s.ai_approvals.is_empty() {
        approval_card = approval_card.child(
            text("暂无 AI 发信申请")
                .font(p.small_font)
                .color(p.text_muted),
        );
    } else {
        for appr in &s.ai_approvals {
            let aid_ok = appr.id.clone();
            let aid_no = appr.id.clone();
            let status_color = match appr.status {
                AiApprovalStatus::Pending => p.warn_fg,
                AiApprovalStatus::Sent => Color::srgb(0x059669),
                AiApprovalStatus::Rejected | AiApprovalStatus::Failed => Color::srgb(0xDC2626),
                AiApprovalStatus::Approved => p.accent,
            };
            let rcpts = appr
                .draft
                .to_addrs
                .iter()
                .map(|(_, a)| a.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let mut head = row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    el().px(6.0)
                        .py(2.0)
                        .radius(3.0)
                        .fill(if appr.status == AiApprovalStatus::Pending {
                            p.warn_bg
                        } else {
                            p.surface
                        })
                        .border(1.0, p.divider)
                        .child(
                            text(appr.status.label_zh())
                                .font(p.tiny_font)
                                .color(status_color),
                        ),
                )
                .child(
                    text(format!("{} · {}", appr.client_name, appr.draft.subject))
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                );
            if appr.status == AiApprovalStatus::Pending {
                head = head
                    .child(
                        Button::new("批准并发送")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Contrast)
                            .on_press(move |s: &mut AppState| s.approve_ai_send(&aid_ok))
                            .build(&p.kit)
                            .key(format!("ai/approve/{}", appr.id)),
                    )
                    .child(
                        Button::new("拒绝")
                            .control_size(ControlSize::Regular)
                            .variant(ButtonVariant::Outline)
                            .on_press(move |s: &mut AppState| s.reject_ai_send(&aid_no))
                            .build(&p.kit)
                            .key(format!("ai/reject/{}", appr.id)),
                    );
            }
            approval_card = approval_card.child(
                col()
                    .key(format!("ai/appr/{}", appr.id))
                    .w_full()
                    .padding(10.0)
                    .gap(4.0)
                    .radius(5.0)
                    .fill(p.surface)
                    .border(1.0, p.divider)
                    .child(head)
                    .child(
                        text(format!(
                            "收件人：{rcpts}{}",
                            appr.reason
                                .as_deref()
                                .map(|r| format!("  |  原因：{r}"))
                                .unwrap_or_default()
                        ))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                    )
                    .child(
                        text(appr.draft.text_body.clone())
                            .font(p.small_font)
                            .color(p.text_secondary)
                            .wrap(),
                    ),
            );
        }
    }

    let mut assist_card = col()
        .key("ai/assist-card")
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("内置 AI 邮件助手（未配置远程 Key 时自动降级本地离线辅助）")
                        .font(p.ui_bold)
                        .color(p.text_primary)
                        .grow(1.0),
                )
                .child(
                    text(s.ai_assist_model.clone())
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(160.0).child(
                        TextInput::new(&s.llm_base_url)
                            .placeholder("OpenAI 兼容 Base URL（如 https://api.openai.com/v1）")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.llm_base_url)
                            .build(&p.kit)
                            .key("ai/llm-url"),
                    ),
                )
                .child(
                    el().w(140.0).child(
                        TextInput::new(&s.llm_model)
                            .placeholder("模型名")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.llm_model)
                            .build(&p.kit)
                            .key("ai/llm-model"),
                    ),
                )
                .child(
                    el().w(180.0).child(
                        TextInput::new(&s.llm_api_key)
                            .placeholder("API Key")
                            .width(None)
                            .on_edit(|s: &mut AppState| &mut s.llm_api_key)
                            .build(&p.kit)
                            .key("ai/llm-key"),
                    ),
                ),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    Button::new("生成摘要")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| {
                            s.run_ai_assist_on_selected(AiAssistKind::Summarize)
                        })
                        .build(&p.kit)
                        .key("ai/assist-summary"),
                )
                .child(
                    Button::new("回复草稿")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| {
                            s.run_ai_assist_on_selected(AiAssistKind::ReplyDraft)
                        })
                        .build(&p.kit)
                        .key("ai/assist-reply"),
                )
                .child(
                    Button::new("中英互译")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| {
                            s.run_ai_assist_on_selected(AiAssistKind::TranslateZhEn)
                        })
                        .build(&p.kit)
                        .key("ai/assist-translate"),
                )
                .child(
                    Button::new("商务润色")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Outline)
                        .on_press(|s: &mut AppState| {
                            s.run_ai_assist_on_selected(AiAssistKind::PolishBusiness)
                        })
                        .build(&p.kit)
                        .key("ai/assist-polish"),
                )
                .child(el().grow(1.0))
                .child(
                    Button::new("插入写邮件")
                        .control_size(ControlSize::Regular)
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut AppState| s.insert_ai_output_into_compose())
                        .build(&p.kit)
                        .key("ai/assist-to-compose"),
                ),
        );
    if !s.ai_assist_output.is_empty() {
        assist_card = assist_card.child(
            el().key("ai/assist-output")
                .w_full()
                .padding(10.0)
                .radius(5.0)
                .fill(p.surface)
                .border(1.0, p.divider)
                .child(
                    text(s.ai_assist_output.clone())
                        .font(p.small_font)
                        .color(p.text_primary)
                        .wrap(),
                ),
        );
    }

    let mut audit_card = col()
        .key("ai/audit-card")
        .w_full()
        .padding(14.0)
        .gap(6.0)
        .radius(6.0)
        .fill(p.surface_alt)
        .border(1.0, p.divider)
        .child(
            text(format!(
                "AI 工具调用审计日志（{} 条）",
                s.ai_audit_logs.len()
            ))
            .font(p.ui_bold)
            .color(p.text_primary),
        );
    for log in &s.ai_audit_logs {
        audit_card = audit_card.child(
            row()
                .key(format!("ai/audit/{}", log.id))
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .radius(4.0)
                .fill(p.surface)
                .border(1.0, p.divider)
                .child(
                    text(log.tool_name.clone())
                        .font(p.ui_bold)
                        .color(p.unread_fg)
                        .w(150.0)
                        .single_line(),
                )
                .child(
                    text(log.client_name.clone())
                        .font(p.tiny_font)
                        .color(p.text_muted)
                        .w(105.0)
                        .single_line(),
                )
                .child(
                    text(log.result_summary.clone())
                        .font(p.small_font)
                        .color(p.text_secondary)
                        .grow(1.0)
                        .min_w(0.0)
                        .single_line()
                        .truncate_fade(),
                )
                .child(
                    text(format_date_full(log.created_at))
                        .font(p.tiny_font)
                        .color(p.text_muted),
                ),
        );
    }

    let scroll = col()
        .key("ai/scroll")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .padding(20.0)
        .gap(12.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            text("AI 邮件助手与外部接入（MCP）")
                .font(p.title_font)
                .color(p.text_primary),
        )
        .child(mcp_card)
        .child(approval_card)
        .child(assist_card)
        .child(audit_card);

    el().key("ai-view")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(p.surface)
        .child(scroll)
}

fn parse_hex_color(hex: &str, fallback: Color) -> Color {
    let raw = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if raw.len() == 6
        && let Ok(rgb) = u32::from_str_radix(raw, 16)
    {
        Color::srgb(rgb)
    } else {
        fallback
    }
}

fn cst_datetime(ts: i64) -> Option<DateTime<FixedOffset>> {
    let offset = FixedOffset::east_opt(8 * 3600)?;
    DateTime::from_timestamp(ts, 0).map(|dt| dt.with_timezone(&offset))
}

fn weekday_zh(w: Weekday) -> &'static str {
    match w {
        Weekday::Mon => "周一",
        Weekday::Tue => "周二",
        Weekday::Wed => "周三",
        Weekday::Thu => "周四",
        Weekday::Fri => "周五",
        Weekday::Sat => "周六",
        Weekday::Sun => "周日",
    }
}

fn format_date_compact(ts: i64, now_ts: i64) -> String {
    match (cst_datetime(ts), cst_datetime(now_ts)) {
        (Some(dt), Some(now)) if dt.date_naive() == now.date_naive() => {
            dt.format("%H:%M").to_string()
        }
        (Some(dt), Some(now)) if dt.year() == now.year() => dt.format("%m-%d").to_string(),
        (Some(dt), _) => dt.format("%Y-%m-%d").to_string(),
        _ => "-".into(),
    }
}

fn format_date_short(ts: i64) -> String {
    cst_datetime(ts)
        .map(|dt| format!("{} ({})", dt.format("%Y-%m-%d"), weekday_zh(dt.weekday())))
        .unwrap_or_else(|| "-".into())
}

fn format_date_full(ts: i64) -> String {
    cst_datetime(ts)
        .map(|dt| {
            format!(
                "{} ({}) {}",
                dt.format("%Y-%m-%d"),
                weekday_zh(dt.weekday()),
                dt.format("%H:%M")
            )
        })
        .unwrap_or_else(|| "-".into())
}

fn format_time_hm(ts: i64) -> String {
    cst_datetime(ts)
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_else(|| "-".into())
}

fn format_size(bytes: i64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} M", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{} K", (bytes + 512) / 1024)
    } else {
        format!("{bytes} B")
    }
}
