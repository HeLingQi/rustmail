#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod l2_webview;
mod renderer;
mod state;
mod theme;
mod view;
mod worker;

use rune::{AppSpec, Key, KeyEvent, Tx, Waker};
use state::AppState;

fn init_state() -> AppState {
    let args: Vec<String> = std::env::args().collect();
    let use_demo = args.iter().any(|a| a == "--demo" || a == "--snap");
    if use_demo {
        AppState::new_demo()
    } else {
        AppState::open_persistent()
    }
}

fn setup(s: &mut AppState, waker: Waker) {
    s.worker.set_waker(waker);
}

fn is_safe_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn poll(s: &mut AppState, _dt: f64, tx: &mut Tx) -> bool {
    let changed = s.drain_worker_events();
    if let Some(url) = s.pending_open_url.take()
        && is_safe_external_url(&url)
    {
        let _ = tx.open_url(&url);
    }
    if s.show_l2_embedded {
        s.l2_host.sync_native();
    }
    for url in s.l2_host.drain_external_links() {
        if is_safe_external_url(&url) {
            let _ = tx.open_url(&url);
        }
    }
    changed
}

fn on_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.account_dialog_open {
        if matches!(ev.key, Key::Enter) && s.acct_wizard_step == 1 {
            s.advance_account_wizard_step1();
            return true;
        }
        return false;
    }
    let in_mailbox =
        s.active_rail == state::RailModule::Mail && s.active_tab_kind() == state::TabKind::Mailbox;
    let in_compose =
        s.active_rail == state::RailModule::Mail && s.active_tab_kind() == state::TabKind::Compose;
    match &ev.key {
        Key::Command('n') => {
            s.open_compose_tab("", "");
            true
        }
        Key::Command('r') => {
            s.trigger_sync_all();
            true
        }
        Key::Command('f') => {
            s.active_rail = state::RailModule::Mail;
            s.active_tab_id = "tab-mailbox".into();
            tx.focus("list/search", true);
            true
        }
        Key::Enter if ev.mods.cmd && in_compose => {
            s.send_compose();
            true
        }
        Key::Delete if in_mailbox => {
            s.delete_selected();
            true
        }
        Key::Text(t) if in_mailbox && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt => {
            match t.as_str() {
                "m" | "M" => {
                    s.toggle_read_selected();
                    true
                }
                "s" | "S" => {
                    s.toggle_flag_selected();
                    true
                }
                "j" | "J" => {
                    s.select_adjacent_message(1);
                    true
                }
                "k" | "K" => {
                    s.select_adjacent_message(-1);
                    true
                }
                _ => false,
            }
        }
        _ => false,
    }
}

const APP_ICON_PNG: &[u8] = include_bytes!("../../../packaging/icons/icon-256.png");
const DEFAULT_HEADLESS_SIZE: (f32, f32) = (1280.0, 740.0);
const MIN_WINDOW_SIZE: (f32, f32) = (900.0, 500.0);
const MAX_DEFAULT_WINDOW_SIZE: (f32, f32) = (1680.0, 1040.0);
// Reserve native titlebar/frame border and outer breathing margin so the full frame fits in work area.
const NATIVE_CHROME_RESERVE: (f32, f32) = (32.0, 52.0);
const WINDOW_STATE_SETTING_KEY: &str = "ui.window_state";

#[derive(Clone, Copy, Debug, PartialEq)]
struct SavedWindowState {
    width: f32,
    height: f32,
    maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct InitialWindowPlan {
    size: (f32, f32),
    maximized: bool,
}

fn parse_saved_window_state(raw: &str) -> Option<SavedWindowState> {
    let mut parts = raw.trim().split(',');
    let width: f32 = parts.next()?.trim().parse().ok()?;
    let height: f32 = parts.next()?.trim().parse().ok()?;
    let max_raw = parts.next()?.trim();
    if parts.next().is_some() {
        return None;
    }
    if !width.is_finite() || !height.is_finite() || width < 400.0 || height < 300.0 {
        return None;
    }
    let maximized = match max_raw {
        "1" | "true" => true,
        "0" | "false" => false,
        _ => return None,
    };
    Some(SavedWindowState {
        width,
        height,
        maximized,
    })
}

fn format_saved_window_state(w: u32, h: u32, maximized: bool) -> String {
    format!("{w},{h},{}", u8::from(maximized))
}

fn load_saved_window_state(s: &AppState) -> Option<SavedWindowState> {
    if !s.persistent_mode {
        return None;
    }
    s.db.get_setting(WINDOW_STATE_SETTING_KEY)
        .ok()
        .flatten()
        .as_deref()
        .and_then(parse_saved_window_state)
}

fn logical_work_area_from_displays(displays: &[rune::Display]) -> Option<(f32, f32)> {
    let d = displays
        .iter()
        .find(|d| d.primary)
        .or_else(|| displays.first())?;
    let scale = if d.scale.is_finite() && d.scale > 0.0 {
        d.scale
    } else {
        1.0
    };
    let (_, (work_w_px, work_h_px)) = d.work_area();
    if work_w_px == 0 || work_h_px == 0 {
        return None;
    }
    let work_w = (work_w_px as f64 / scale) as f32;
    let mut work_h = (work_h_px as f64 / scale) as f32;
    // Platforms without a work-area API (e.g. Wayland) return full display size; reserve bar height.
    if (work_w_px, work_h_px) == d.size {
        work_h = (work_h - 48.0).max(360.0).min(work_h);
    }
    (work_w.is_finite() && work_h.is_finite() && work_w > 0.0 && work_h > 0.0)
        .then_some((work_w, work_h))
}

fn work_area_max_fit((work_w, work_h): (f32, f32)) -> (f32, f32) {
    (
        (work_w - NATIVE_CHROME_RESERVE.0).max(640.0),
        (work_h - NATIVE_CHROME_RESERVE.1).max(420.0),
    )
}

fn resolve_initial_window_plan(
    work_area: Option<(f32, f32)>,
    saved: Option<SavedWindowState>,
    headless: bool,
) -> InitialWindowPlan {
    if headless {
        return InitialWindowPlan {
            size: DEFAULT_HEADLESS_SIZE,
            maximized: false,
        };
    }
    let Some((work_w, work_h)) = work_area else {
        return match saved {
            Some(sv) => InitialWindowPlan {
                size: (
                    sv.width.round().clamp(MIN_WINDOW_SIZE.0, 3840.0),
                    sv.height.round().clamp(MIN_WINDOW_SIZE.1, 2160.0),
                ),
                maximized: sv.maximized,
            },
            None => InitialWindowPlan {
                size: DEFAULT_HEADLESS_SIZE,
                maximized: false,
            },
        };
    };
    let (max_fit_w, max_fit_h) = work_area_max_fit((work_w, work_h));
    let floor_w = MIN_WINDOW_SIZE.0.min(max_fit_w);
    let floor_h = MIN_WINDOW_SIZE.1.min(max_fit_h);
    if let Some(sv) = saved {
        return InitialWindowPlan {
            size: (
                sv.width.round().clamp(floor_w, max_fit_w),
                sv.height.round().clamp(floor_h, max_fit_h),
            ),
            maximized: sv.maximized,
        };
    }
    let auto_maximize = work_w < 1160.0 || work_h < 600.0;
    let (raw_w, raw_h) = if work_w <= 1380.0 || work_h <= 740.0 {
        (work_w * 0.90, max_fit_h * 0.95)
    } else if work_w <= 1720.0 {
        (work_w * 0.85, work_h * 0.86)
    } else {
        (work_w * 0.78, work_h * 0.82)
    };
    let cap_w = MAX_DEFAULT_WINDOW_SIZE.0.min(max_fit_w).max(floor_w);
    let cap_h = MAX_DEFAULT_WINDOW_SIZE.1.min(max_fit_h).max(floor_h);
    InitialWindowPlan {
        size: (
            raw_w.round().clamp(floor_w, cap_w),
            raw_h.round().clamp(floor_h, cap_h),
        ),
        maximized: auto_maximize,
    }
}

fn on_window_placement(s: &mut AppState, placement: rune::WindowPlacement, tx: &mut Tx) -> bool {
    if placement.minimized {
        return false;
    }
    let mut fitted_now = false;
    if !s.window_initial_fit_checked {
        s.window_initial_fit_checked = true;
        if !placement.maximized
            && !placement.full_screen
            && let Some((_, (lw, lh))) = placement.logical_work_area()
            && lw > 0.0
            && lh > 0.0
        {
            let (cw, ch) = placement.logical_content_size();
            let (limit_w, limit_h) = work_area_max_fit((lw, lh));
            if cw > limit_w + 2.0 || ch > limit_h + 2.0 {
                let fitted = (cw.min(limit_w).round(), ch.min(limit_h).round());
                s.window_normal_size = fitted;
                s.window_last_saved = Some((
                    fitted.0.round() as u32,
                    fitted.1.round() as u32,
                    placement.maximized,
                ));
                tx.resize_window_instant(fitted);
                tx.center_window();
                fitted_now = true;
            }
        }
    }
    if !fitted_now {
        if !placement.maximized && !placement.full_screen {
            let (cw, ch) = placement.logical_content_size();
            if (400.0..=16384.0).contains(&cw) && (300.0..=16384.0).contains(&ch) {
                s.window_normal_size = (cw, ch);
            }
        } else if let Some((_, (rw, rh))) = placement.restore
            && rw > 0
            && rh > 0
        {
            let scale = if placement.scale.is_finite() && placement.scale > 0.0 {
                placement.scale
            } else {
                1.0
            };
            let (lw, lh) = ((rw as f64 / scale) as f32, (rh as f64 / scale) as f32);
            if (400.0..=16384.0).contains(&lw) && (300.0..=16384.0).contains(&lh) {
                s.window_normal_size = (lw, lh);
            }
        }
    }
    if s.persistent_mode && !fitted_now {
        let snapshot = (
            s.window_normal_size.0.round() as u32,
            s.window_normal_size.1.round() as u32,
            placement.maximized,
        );
        if snapshot.0 >= 400 && snapshot.1 >= 300 && s.window_last_saved != Some(snapshot) {
            let _ = s.db.set_setting(
                WINDOW_STATE_SETTING_KEY,
                &format_saved_window_state(snapshot.0, snapshot.1, snapshot.2),
            );
            s.window_last_saved = Some(snapshot);
        }
    }
    false
}

type SceneEntry = (&'static str, fn(&mut AppState));

const SCENES: &[SceneEntry] = &[
    ("default", |_| {}),
    ("dark", |s| s.dark = true),
    ("tracking", |s| s.show_tracking = true),
    ("correspondence", |s| s.show_correspondence = true),
    ("account_dialog", |s| {
        s.open_account_dialog();
        s.select_account_provider("qq");
        s.acct_email.replace_text("sales@qq.com");
    }),
    ("account_step2", |s| {
        s.open_account_dialog();
        s.acct_name.replace_text("工作 QQ 邮箱");
        s.acct_email.replace_text("sales@qq.com");
        s.advance_account_wizard_step1();
    }),
    ("oauth_dialog", |s| {
        s.open_account_dialog();
        s.acct_name.replace_text("Gmail 外贸邮箱");
        s.acct_email.replace_text("alex@gmail.com");
        s.advance_account_wizard_step1();
        s.acct_oauth_client_id
            .replace_text("1234567890-demo.apps.googleusercontent.com");
    }),
    ("account_step3", |s| {
        s.open_account_dialog();
        s.acct_email.replace_text("sales@qq.com");
        s.advance_account_wizard_step1();
        s.set_account_wizard_step(3);
    }),
    ("compose", |s| {
        s.open_compose_tab("sales@example.com", "回复：春季选品会邀请");
        s.compose_body
            .replace_text("沈禾，您好！\n\n已确认周四下午 2 点到场，请协助预留春季新品报价单。\n");
        s.apply_selected_signature("sig-cn");
    }),
    ("crm", |s| {
        s.active_rail = state::RailModule::Contacts;
        s.reload_contacts();
    }),
    ("rules_settings", |s| {
        s.active_rail = state::RailModule::Settings;
    }),
    ("campaigns", |s| {
        s.active_rail = state::RailModule::Campaigns;
        s.load_campaign_from_crm();
        s.campaign_name.replace_text("华东春季报价精准分发");
    }),
    ("tracking_center", |s| {
        s.active_rail = state::RailModule::Tracking;
        s.tracker_enabled = true;
        s.tracker_base_url.replace_text("https://track.example.com");
        s.tracker_api_token.replace_text("demo-bearer-token");
        let _ = s.db.upsert_track_event(&rustmail_tracking::TrackEvent {
            id: "demo-mpp-open".into(),
            track_id: "trk-spring-01".into(),
            kind: rustmail_tracking::TrackEventKind::Opened,
            occurred_at: state::DEMO_NOW_TS - 120,
            ip: Some("17.58.1.9".into()),
            location: Some("Apple 隐私代理".into()),
            user_agent: Some("Apple-MPP".into()),
            detail: Some("通过 Apple MPP 预加载".into()),
            is_privacy_proxy: true,
        });
    }),
    ("todo_center", |s| {
        s.active_rail = state::RailModule::Todo;
    }),
    ("l2_sandbox", |s| {
        s.toggle_l2_embedded();
    }),
    ("ai_center", |s| {
        s.active_rail = state::RailModule::Ai;
        s.mcp_bearer_token.replace_text("local-mcp-demo-token");
        s.run_ai_assist_on_selected(rustmail_ai::assistant::AiAssistKind::Summarize);
    }),
];

fn main() {
    let _ = rune::set_app_icon(APP_ICON_PNG);
    rune::run_windows(|displays| {
        if rune::is_headless() {
            let spec = AppSpec {
                min_size: Some(MIN_WINDOW_SIZE),
                setup: Some(setup),
                poll: Some(poll),
                on_key: Some(on_key),
                scenes: SCENES,
                ..AppSpec::new("RustMail", DEFAULT_HEADLESS_SIZE, init_state, view::view)
            };
            return vec![rune::WindowSpec::new("main", spec)];
        }
        let mut initial_state = init_state();
        let saved = load_saved_window_state(&initial_state);
        let work_area = logical_work_area_from_displays(displays);
        let plan = resolve_initial_window_plan(work_area, saved, false);
        initial_state.window_normal_size = plan.size;
        // Seed baseline so unchanged adaptive launches skip writing ui.window_state and stay adaptive across monitors.
        initial_state.window_last_saved = Some((
            plan.size.0.round() as u32,
            plan.size.1.round() as u32,
            plan.maximized,
        ));
        let spec = AppSpec {
            min_size: Some(MIN_WINDOW_SIZE),
            setup: Some(setup),
            poll: Some(poll),
            on_key: Some(on_key),
            scenes: SCENES,
            ..AppSpec::new("RustMail", plan.size, init_state, view::view)
        };
        let app = rune::App::new(spec)
            .init(move || initial_state)
            .centered()
            .maximized(plan.maximized)
            .on_placement(on_window_placement);
        vec![rune::WindowSpec::from_app("main", app)]
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mark, Runtime};

    fn tap(rt: &mut Runtime<AppState>, key: &str) {
        let (x, y) = rt
            .find(key)
            .unwrap_or_else(|| panic!("element key not found: {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn switches_folders_marks_read_and_expands_correspondence() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        assert_eq!(rt.state.selected_msg_id.as_deref(), Some("msg-1"));
        assert!(!rt.state.selected_detail.as_ref().unwrap().summary.is_read);

        tap(&mut rt, "msg/msg-2");
        assert_eq!(rt.state.selected_msg_id.as_deref(), Some("msg-2"));
        assert!(rt.state.selected_detail.as_ref().unwrap().summary.is_read);
        assert_eq!(rt.state.active_account().unwrap().unread_count, 3);

        tap(&mut rt, "reader/correspondence-toggle");
        assert!(rt.state.show_correspondence);
        assert!(rt.find("reader/correspondence-list").is_some());

        tap(&mut rt, "folder/fld-sent");
        assert_eq!(rt.state.selected_msg_id.as_deref(), Some("msg-7"));
        assert!(rt.find("reader/tracking-toggle").is_some());

        tap(&mut rt, "reader/tracking-toggle");
        assert!(rt.find("reader/tracking-timeline").is_some());
    }

    #[test]
    fn chinese_search_and_compose_tab_lifecycle() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        rt.state.search_edit.replace_text("报价");
        rt.frame(1.0 / 60.0);
        let hits = rt.state.visible_messages();
        assert!(hits.len() >= 2);
        rt.state.search_edit.replace_text("");
        rt.frame(1.0 / 60.0);

        tap(&mut rt, "sidebar/compose");
        assert_eq!(rt.state.tabs.len(), 2);
        assert!(rt.find("compose-view").is_some());
        let close_key = format!("tab/close/{}", rt.state.active_tab_id);
        tap(&mut rt, &close_key);
        assert_eq!(rt.state.tabs.len(), 1);
        assert_eq!(rt.state.active_tab_id, "tab-mailbox");
    }

    #[test]
    fn account_dialog_autofills_qq_preset() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        tap(&mut rt, "sidebar/add-account");
        assert!(rt.state.account_dialog_open);
        assert!(rt.find("acct/email").is_some());

        rt.state.acct_email.replace_text("sales@qq.com");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "acct/autofill");

        assert_eq!(rt.state.acct_in_host.text, "imap.qq.com");
        assert_eq!(rt.state.acct_in_port.text, "993");
        assert_eq!(rt.state.acct_smtp_host.text, "smtp.qq.com");
        assert_eq!(rt.state.acct_smtp_port.text, "465");
        assert!(rt.state.acct_preset_hint.as_deref().unwrap().contains("QQ"));
    }

    #[test]
    fn rich_compose_formats_html_saves_draft_and_reply_quotes() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        tap(&mut rt, "reader/reply");
        assert_eq!(
            rt.state.compose_in_reply_to.as_deref(),
            Some("<spring-invite@example.com>")
        );
        assert!(rt.state.compose_body.text.contains("原始邮件"));

        rt.state.compose_body.replace_text("BoldItalic");
        rt.state.compose_body.anchor = 0;
        rt.state.compose_body.focus = 4;
        rt.state.toggle_compose_mark(Mark::Bold);
        rt.state.compose_body.anchor = 4;
        rt.state.compose_body.focus = 10;
        rt.state.toggle_compose_mark(Mark::Italic);

        let html = rt.state.compose_body.to_html();
        assert!(html.contains("<b>Bold</b>") || html.contains("<strong>Bold</strong>"));
        assert!(html.contains("<i>Italic</i>") || html.contains("<em>Italic</em>"));

        rt.state.compose_subject.replace_text("富文本草稿");
        tap(&mut rt, "compose/save-draft");
        let drafts = rt
            .state
            .db
            .list_messages_in_folder(
                "fld-drafts",
                rustmail_core::ipc::MessageFilter::All,
                rustmail_core::ipc::MessageSort::DateDesc,
            )
            .unwrap();
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].subject, "富文本草稿");
    }

    #[test]
    fn crm_notes_tags_rules_and_l1_edm_rendering() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // Complex EDM message renders schedule table & remote-image banner through L1 sanitizer.
        assert!(rt.find("reader/l1-html").is_some());
        assert!(rt.find("reader/remote-img-banner").is_some());
        assert!(rt.find("l1/table/4").is_some() || rt.find("reader/l2-sandbox-btn").is_some());

        // Tag filter and toggle.
        tap(&mut rt, "sidebar/tag/tag-vip");
        assert!(!rt.state.visible_messages().is_empty());
        tap(&mut rt, "reader/tag-toggle");
        tap(&mut rt, "folder/fld-inbox");

        // CRM: select contact and add follow-up note.
        tap(&mut rt, "rail/contacts");
        assert!(rt.find("crm-view").is_some());
        tap(&mut rt, "crm/contact/ct-1");
        rt.state
            .new_contact_note
            .replace_text("已发送报价单，待客户确认");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "crm/note-add");
        assert!(
            rt.state
                .contact_notes
                .iter()
                .any(|n| n.content.contains("已发送报价单"))
        );

        // Rules settings: run rules on inbox.
        tap(&mut rt, "rail/settings");
        assert!(rt.find("settings/rules-run").is_some());
        tap(&mut rt, "settings/rules-run");
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|m| m.contains("规则执行完成"))
        );
    }

    #[test]
    fn campaign_studio_import_preview_enqueue_and_demo_run() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        tap(&mut rt, "rail/campaigns");
        assert!(rt.find("campaigns-view").is_some());

        // Import from CRM and verify 1/N preview navigation.
        tap(&mut rt, "camp/import-crm");
        assert_eq!(rt.state.campaign_loaded_dataset.rows.len(), 3);
        let p0 = rt.state.preview_current_campaign_mail().unwrap();
        tap(&mut rt, "camp/preview-next");
        let p1 = rt.state.preview_current_campaign_mail().unwrap();
        assert_ne!(p0.to_email, p1.to_email);

        // Enqueue and execute in demo mode.
        rt.state.campaign_name.replace_text("UI 测试群发");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "camp/create-queue");
        let camp_id = rt.state.selected_campaign_id.clone().unwrap();
        let created = rt.state.db.get_campaign(&camp_id).unwrap().unwrap();
        assert_eq!(created.name, "UI 测试群发");
        assert_eq!(created.stats.total, 3);
        assert_eq!(created.stats.pending, 3);

        tap(&mut rt, "camp/start");
        let after = rt.state.db.get_campaign(&camp_id).unwrap().unwrap();
        assert_eq!(
            after.status,
            rustmail_core::campaign::CampaignStatus::Completed
        );
        assert_eq!(after.stats.sent, 3);
    }

    #[test]
    fn tracking_center_saves_config_and_renders_privacy_proxy_events() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        rt.state
            .db
            .upsert_track_event(&rustmail_tracking::TrackEvent {
                id: "test-mpp-1".into(),
                track_id: "trk-spring-01".into(),
                kind: rustmail_tracking::TrackEventKind::Opened,
                occurred_at: state::DEMO_NOW_TS - 60,
                ip: Some("17.58.0.1".into()),
                location: None,
                user_agent: Some("Apple-MPP".into()),
                detail: Some("通过 Apple MPP 预加载".into()),
                is_privacy_proxy: true,
            })
            .unwrap();

        tap(&mut rt, "rail/tracking");
        assert!(rt.find("tracking-view").is_some());
        assert!(rt.find("track/ev/test-mpp-1").is_some());

        tap(&mut rt, "track/enabled");
        rt.state
            .tracker_base_url
            .replace_text("https://track.example.com");
        rt.state.tracker_api_token.replace_text("tok-1");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "track/save-cfg");

        let saved = rt.state.db.load_tracker_config().unwrap();
        assert!(saved.enabled);
        assert_eq!(saved.base_url, "https://track.example.com");
        assert_eq!(saved.api_token, "tok-1");
    }

    #[test]
    fn ai_center_approves_rejects_and_runs_offline_assistant() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        tap(&mut rt, "rail/ai");
        assert!(rt.find("ai-view").is_some());
        assert!(rt.find("ai/approve/appr-demo-1").is_some());

        tap(&mut rt, "ai/assist-summary");
        assert!(rt.state.ai_assist_output.contains("离线摘要"));

        tap(&mut rt, "ai/approve/appr-demo-1");
        let appr = rt.state.db.get_ai_approval("appr-demo-1").unwrap().unwrap();
        assert_eq!(appr.status, rustmail_core::model::AiApprovalStatus::Sent);
        assert!(
            rt.state
                .ai_audit_logs
                .iter()
                .any(|l| l.tool_name == "approve_send")
        );
    }

    #[test]
    fn keyboard_shortcuts_and_virtual_list_pagination() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut state = AppState::new_demo();
        for i in 0..150 {
            let id = format!("bulk-{i}");
            let mid = format!("<bulk-{i}@example.com>");
            let subj = format!("批量分页邮件 {i}");
            state
                .db
                .insert_message(&rustmail_core::db::NewMessage {
                    id: &id,
                    account_id: "acc-work",
                    folder_id: "fld-inbox",
                    message_id: &mid,
                    thread_id: &mid,
                    in_reply_to: None,
                    from_name: "发件人",
                    from_addr: "bulk@example.com",
                    to_addrs: &["ming@example.com".into()],
                    cc_addrs: &[],
                    subject: &subj,
                    snippet: &subj,
                    text_body: &subj,
                    html_body: None,
                    raw_blob_hash: None,
                    sent_at: state::DEMO_NOW_TS - 2000 + i as i64,
                    size_bytes: 512,
                    is_read: true,
                    is_flagged: false,
                    track_id: None,
                    attachments: &[],
                })
                .unwrap();
        }
        state.refresh_counts();
        let mut rt = Runtime::new(state, view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // 6 seeded + 150 inserted = 156 messages in Inbox -> pager appears.
        let (p1, total) = rt.state.visible_messages_page();
        assert_eq!(total, 156);
        assert_eq!(p1.len(), state::LIST_PAGE_SIZE);
        assert!(rt.find("list/pager").is_some());

        tap(&mut rt, "list/page-next");
        let (p2, _) = rt.state.visible_messages_page();
        assert_eq!(p2.len(), 56);
        tap(&mut rt, "list/page-prev");
        assert_eq!(rt.state.list_page_offset, 0);

        // Exercise on_key shortcuts directly through a Rune Tx.
        let initial_read = rt.state.selected_detail.as_ref().unwrap().summary.is_read;
        let initial_flag = rt
            .state
            .selected_detail
            .as_ref()
            .unwrap()
            .summary
            .is_flagged;
        let mut tx = Tx::default();
        assert!(on_key(
            &mut rt.state,
            &KeyEvent::from(Key::Text("m".into())),
            &mut tx
        ));
        assert_ne!(
            rt.state.selected_detail.as_ref().unwrap().summary.is_read,
            initial_read
        );
        assert!(on_key(
            &mut rt.state,
            &KeyEvent::from(Key::Text("s".into())),
            &mut tx
        ));
        assert_ne!(
            rt.state
                .selected_detail
                .as_ref()
                .unwrap()
                .summary
                .is_flagged,
            initial_flag
        );
        assert!(on_key(
            &mut rt.state,
            &KeyEvent::from(Key::Command('n')),
            &mut tx
        ));
        assert_eq!(rt.state.active_tab_kind(), state::TabKind::Compose);
    }

    #[test]
    fn templates_draft_resume_and_sync_interval_ui() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // Apply seeded template, save as new template, save as draft, then resume draft from Drafts folder.
        tap(&mut rt, "sidebar/compose");
        tap(&mut rt, "compose/tpl/tpl-quote");
        assert!(rt.state.compose_body.text.contains("阶梯报价"));

        rt.state.template_name_input.replace_text("自定义模板");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "compose/save-tpl");
        assert!(rt.state.templates.iter().any(|t| t.name == "自定义模板"));

        rt.state.compose_subject.replace_text("待续草稿主题");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "compose/save-draft");

        let close_key = format!("tab/close/{}", rt.state.active_tab_id);
        tap(&mut rt, &close_key);
        tap(&mut rt, "folder/fld-drafts");
        assert!(rt.find("reader/edit-draft").is_some());
        tap(&mut rt, "reader/edit-draft");
        assert_eq!(rt.state.compose_subject.text, "待续草稿主题");

        // Update auto-sync interval in Settings.
        tap(&mut rt, "rail/settings");
        rt.state.auto_sync_mins.replace_text("15");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "settings/sync-save");
        assert_eq!(rt.state.db.get_auto_sync_interval_mins().unwrap(), 15);
    }

    #[test]
    fn sort_multiselect_batch_move_custom_folder_and_oauth_dialog() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // Sort toggle cycles DateDesc -> DateAsc -> SizeDesc and reorders the list.
        let desc_first = rt.state.visible_messages()[0].id.clone();
        tap(&mut rt, "list/sort-toggle");
        assert_eq!(rt.state.sort, rustmail_core::ipc::MessageSort::DateAsc);
        let asc_first = rt.state.visible_messages()[0].id.clone();
        assert_ne!(desc_first, asc_first);
        tap(&mut rt, "list/sort-toggle");
        assert_eq!(rt.state.sort, rustmail_core::ipc::MessageSort::SizeDesc);
        tap(&mut rt, "list/sort-toggle");
        assert_eq!(rt.state.sort, rustmail_core::ipc::MessageSort::DateDesc);

        // Multi-select checkboxes + batch flag/read + select-all toggle.
        tap(&mut rt, "msg/check/msg-1");
        tap(&mut rt, "msg/check/msg-2");
        assert_eq!(rt.state.checked_msg_ids.len(), 2);
        let f1_before = rt
            .state
            .db
            .get_message_detail("msg-1")
            .unwrap()
            .unwrap()
            .summary
            .is_flagged;
        let f2_before = rt
            .state
            .db
            .get_message_detail("msg-2")
            .unwrap()
            .unwrap()
            .summary
            .is_flagged;
        tap(&mut rt, "list/action-flag");
        assert_ne!(
            rt.state
                .db
                .get_message_detail("msg-1")
                .unwrap()
                .unwrap()
                .summary
                .is_flagged,
            f1_before
        );
        assert_ne!(
            rt.state
                .db
                .get_message_detail("msg-2")
                .unwrap()
                .unwrap()
                .summary
                .is_flagged,
            f2_before
        );
        tap(&mut rt, "list/action-read");
        assert!(
            rt.state
                .db
                .get_message_detail("msg-1")
                .unwrap()
                .unwrap()
                .summary
                .is_read
        );
        assert!(
            rt.state
                .db
                .get_message_detail("msg-2")
                .unwrap()
                .unwrap()
                .summary
                .is_read
        );

        tap(&mut rt, "list/select-all");
        assert!(rt.state.checked_msg_ids.len() >= 4);
        tap(&mut rt, "list/select-all");
        assert!(rt.state.checked_msg_ids.is_empty());

        // Create custom folder and batch-move two messages into it.
        rt.state.new_folder_name.replace_text("重要合同");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "sidebar/new-folder-add");
        let custom_fid = rt
            .state
            .folders_by_account
            .values()
            .flatten()
            .find(|f| f.name == "重要合同")
            .expect("custom folder created")
            .id
            .clone();

        tap(&mut rt, "msg/check/msg-1");
        tap(&mut rt, "msg/check/msg-2");
        tap(&mut rt, "reader/move-toggle");
        assert!(rt.find("reader/move-picker").is_some());
        tap(&mut rt, &format!("reader/move-to/{custom_fid}"));
        assert!(rt.state.checked_msg_ids.is_empty());
        assert_eq!(
            rt.state
                .db
                .count_messages_in_folder(&custom_fid, rustmail_core::ipc::MessageFilter::All)
                .unwrap(),
            2
        );

        // OAuth2 dialog auto-switch, demo login, and config validation.
        tap(&mut rt, "sidebar/add-account");
        rt.state.acct_email.replace_text("alex@gmail.com");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "acct/autofill");
        assert_eq!(
            rt.state.acct_auth_mode,
            rustmail_core::model::AccountAuthMode::OAuth2
        );
        assert_eq!(rt.state.acct_oauth_provider, "gmail");
        rt.state.acct_oauth_client_id.replace_text("demo-client-id");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "acct/oauth-start");
        let (cfg, secret) = rt.state.build_account_config().unwrap();
        assert_eq!(cfg.auth_mode, rustmail_core::model::AccountAuthMode::OAuth2);
        assert_eq!(cfg.oauth_client_id.as_deref(), Some("demo-client-id"));
        assert!(secret.oauth_access_token.is_some());
    }

    #[test]
    fn scheduled_send_bcc_folder_hygiene_and_settings_crud() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // Compose with BCC + Scheduled Send -> queued in Outbox -> cancel.
        tap(&mut rt, "sidebar/compose");
        rt.state.compose_to.replace_text("to@example.com");
        rt.state.compose_bcc.replace_text("bcc@example.com");
        rt.state.compose_subject.replace_text("定时密送测试");
        rt.state.compose_schedule_mins.replace_text("30");
        rt.frame(1.0 / 60.0);
        let built = rt.state.build_compose_draft();
        assert_eq!(built.bcc_addrs.len(), 1);
        tap(&mut rt, "compose/schedule-send");
        assert!(rt.find("reader/cancel-scheduled").is_some());
        tap(&mut rt, "reader/cancel-scheduled");
        assert!(rt.find("reader/cancel-scheduled").is_none());

        // Mark all read in Inbox, delete one, empty Trash.
        tap(&mut rt, "folder/fld-inbox");
        assert!(rt.find("list/mark-all-read").is_some());
        tap(&mut rt, "list/mark-all-read");
        assert_eq!(
            rt.state
                .db
                .count_messages_in_folder("fld-inbox", rustmail_core::ipc::MessageFilter::Unread)
                .unwrap(),
            0
        );
        tap(&mut rt, "list/action-delete");
        tap(&mut rt, "folder/fld-trash");
        assert!(rt.find("list/empty-trash").is_some());
        tap(&mut rt, "list/empty-trash");
        assert_eq!(
            rt.state
                .db
                .count_messages_in_folder("fld-trash", rustmail_core::ipc::MessageFilter::All)
                .unwrap(),
            0
        );

        // Custom folder delete safely relocates messages back to Inbox.
        tap(&mut rt, "folder/fld-inbox");
        let inbox_before = rt
            .state
            .db
            .count_messages_in_folder("fld-inbox", rustmail_core::ipc::MessageFilter::All)
            .unwrap();
        rt.state.new_folder_name.replace_text("归档测试");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "sidebar/new-folder-add");
        let custom_fid = rt
            .state
            .folders_by_account
            .values()
            .flatten()
            .find(|f| f.name == "归档测试")
            .unwrap()
            .id
            .clone();
        tap(&mut rt, "reader/move-toggle");
        tap(&mut rt, &format!("reader/move-to/{custom_fid}"));
        tap(&mut rt, &format!("folder/del/{custom_fid}"));
        assert_eq!(
            rt.state
                .db
                .count_messages_in_folder("fld-inbox", rustmail_core::ipc::MessageFilter::All)
                .unwrap(),
            inbox_before
        );

        // Settings: Signature CRUD, Tag CRUD, and Edit Account dialog.
        tap(&mut rt, "rail/settings");
        rt.state.sig_new_name.replace_text("外贸签名");
        rt.state.sig_new_body.replace_text("Alex | Sales");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "settings/sig-add");
        assert!(rt.state.signatures.iter().any(|s| s.name == "外贸签名"));

        rt.state.tag_new_name.replace_text("财务发票");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "settings/tag-add");
        assert!(rt.state.tags.iter().any(|t| t.name == "财务发票"));

        tap(&mut rt, "settings/edit/acc-work");
        assert!(rt.state.account_dialog_open);
        assert_eq!(rt.state.acct_editing_id.as_deref(), Some("acc-work"));
        assert_eq!(rt.state.acct_email.text, "ming@example.com");
    }

    #[test]
    fn thread_mode_forward_attachments_reply_all_todo_center_and_saved_search_del() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // Reader thread bar appears on msg-1 (thr-spring has 3 messages).
        assert!(rt.find("reader/thread-bar").is_some());
        assert_eq!(rt.state.thread_messages.len(), 3);
        let other_tid = rt
            .state
            .thread_messages
            .iter()
            .find(|m| m.id != "msg-1")
            .unwrap()
            .id
            .clone();
        tap(&mut rt, &format!("reader/thread-msg/{other_tid}"));
        assert_eq!(
            rt.state.selected_msg_id.as_deref(),
            Some(other_tid.as_str())
        );

        // Toggle conversation/thread mode in message list.
        tap(&mut rt, "list/thread-toggle");
        assert!(rt.state.thread_mode);
        let (grouped, _) = rt.state.visible_messages_page_with_threads();
        assert!(!grouped.is_empty());
        tap(&mut rt, "list/thread-toggle");
        assert!(!rt.state.thread_mode);

        // Forward msg-1 carries its original PDF attachment.
        tap(&mut rt, "folder/fld-inbox");
        tap(&mut rt, "msg/msg-1");
        tap(&mut rt, "reader/forward");
        assert_eq!(rt.state.compose_attachments.len(), 1);
        let close_fwd = format!("tab/close/{}", rt.state.active_tab_id);
        tap(&mut rt, &close_fwd);

        // Reply-All merges to_addrs + cc_addrs excluding self and sender.
        rt.state
            .db
            .insert_message(&rustmail_core::db::NewMessage {
                id: "msg-rall",
                account_id: "acc-work",
                folder_id: "fld-inbox",
                message_id: "<rall@example.com>",
                thread_id: "<rall@example.com>",
                in_reply_to: None,
                from_name: "Boss",
                from_addr: "boss@example.com",
                to_addrs: &["ming@example.com".into(), "peer@example.com".into()],
                cc_addrs: &["team@example.com".into(), "boss@example.com".into()],
                subject: "项目评审",
                snippet: "请参加评审",
                text_body: "请参加评审",
                html_body: None,
                raw_blob_hash: None,
                sent_at: state::DEMO_NOW_TS + 10,
                size_bytes: 256,
                is_read: true,
                is_flagged: false,
                track_id: None,
                attachments: &[],
            })
            .unwrap();
        rt.state.refresh_counts();
        rt.state.open_message("msg-rall");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "reader/reply-all");
        assert!(rt.state.compose_cc.text.contains("peer@example.com"));
        assert!(rt.state.compose_cc.text.contains("team@example.com"));
        assert!(!rt.state.compose_cc.text.contains("ming@example.com"));
        assert!(!rt.state.compose_cc.text.contains("boss@example.com"));
        let close_rall = format!("tab/close/{}", rt.state.active_tab_id);
        tap(&mut rt, &close_rall);

        // Custom saved search creation and deletion via sidebar ×.
        rt.state.search_edit.replace_text("选品");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "list/save-search");
        let custom_ss_id = rt
            .state
            .saved_searches
            .iter()
            .find(|ss| matches!(ss.kind, rustmail_core::model::SavedSearchKind::Custom(_)))
            .unwrap()
            .id
            .clone();
        tap(&mut rt, &format!("saved/del/{custom_ss_id}"));
        assert!(
            rt.state
                .saved_searches
                .iter()
                .all(|ss| ss.id != custom_ss_id)
        );

        // 3-section Todo Center: Flagged + Unreplied + Scheduled.
        tap(&mut rt, "rail/todo");
        assert!(rt.find("todo/flagged-section").is_some());
        assert!(rt.find("todo/unreplied-section").is_some());
        assert!(rt.find("todo/scheduled-section").is_some());
        let flagged_id = rt.state.db.list_flagged_messages().unwrap()[0].id.clone();
        tap(&mut rt, &format!("todo/unflag/{flagged_id}"));
        assert!(
            !rt.state
                .db
                .get_message_detail(&flagged_id)
                .unwrap()
                .unwrap()
                .summary
                .is_flagged
        );

        // Settings default signature toggle auto-inserts into fresh compose.
        tap(&mut rt, "rail/settings");
        tap(&mut rt, "settings/sig-default/sig-en");
        assert!(
            rt.state
                .signatures
                .iter()
                .any(|s| s.id == "sig-en" && s.is_default)
        );
        tap(&mut rt, "rail/mail");
        tap(&mut rt, "sidebar/compose");
        assert!(rt.state.compose_body.text.contains("Best regards"));
    }

    #[test]
    fn v1_5_crm_edit_delete_group_filter_rule_action_theme_and_jk_nav() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // J / K navigation moves down and back up across visible messages.
        let mut tx = Tx::default();
        let first_id = rt.state.selected_msg_id.clone().unwrap();
        assert!(on_key(
            &mut rt.state,
            &KeyEvent::from(Key::Text("j".into())),
            &mut tx
        ));
        let second_id = rt.state.selected_msg_id.clone().unwrap();
        assert_ne!(first_id, second_id);
        assert!(on_key(
            &mut rt.state,
            &KeyEvent::from(Key::Text("k".into())),
            &mut tx
        ));
        assert_eq!(rt.state.selected_msg_id.as_deref(), Some(first_id.as_str()));

        // Persistent dark theme toggle.
        assert!(!rt.state.dark);
        tap(&mut rt, "tabbar/theme-toggle");
        assert!(rt.state.dark);
        assert!(rt.state.db.get_dark_theme().unwrap());

        // CRM group filter + edit in place + delete.
        tap(&mut rt, "rail/contacts");
        let gid = rt.state.contact_groups[0].id.clone();
        tap(&mut rt, &format!("crm/group/{gid}"));
        assert_eq!(rt.state.crm_group_filter.as_deref(), Some(gid.as_str()));
        tap(&mut rt, "crm/group-all");
        assert!(rt.state.crm_group_filter.is_none());

        let count_before = rt.state.contacts.len();
        tap(&mut rt, "crm/contact/ct-1");
        tap(&mut rt, "crm/contact-edit");
        rt.state.new_contact_name.replace_text("沈禾（已更新）");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "crm/contact-save");
        assert_eq!(rt.state.contacts.len(), count_before);
        assert!(rt.state.contacts.iter().any(|c| c.name == "沈禾（已更新）"));

        tap(&mut rt, "crm/contact-delete");
        assert_eq!(rt.state.contacts.len(), count_before - 1);

        // Settings flexible rule action: cycle to MarkRead and create.
        tap(&mut rt, "rail/settings");
        rt.state.cycle_rule_action_kind();
        assert_eq!(rt.state.rule_action_label(), "标为已读");
        rt.state.rule_keyword.replace_text("周报");
        rt.state.create_quick_rule();
        assert!(rt.state.rules.iter().any(|r| {
            r.name.contains("周报")
                && r.actions
                    .iter()
                    .any(|a| matches!(a, rustmail_core::rules::RuleAction::MarkRead))
        }));
    }

    #[test]
    fn l2_native_view_mounts_and_hides_behind_modal() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        assert!(!rt.state.show_l2_embedded);
        assert!(rt.native_views().is_empty());

        tap(&mut rt, "reader/l2-inline-toggle");
        assert!(rt.state.show_l2_embedded);
        assert!(rt.find("reader/l2-native-slot").is_some());
        assert_eq!(rt.native_views().len(), 1);

        // Rune automatically omits/hides native view behind an active modal.
        tap(&mut rt, "sidebar/add-account");
        assert!(rt.state.account_dialog_open);
        assert!(rt.native_views().is_empty());

        tap(&mut rt, "acct/cancel");
        assert!(!rt.state.account_dialog_open);
        assert_eq!(rt.native_views().len(), 1);

        // Switching messages exits embedded L2 cleanly.
        tap(&mut rt, "msg/msg-2");
        assert!(!rt.state.show_l2_embedded);
        assert!(rt.native_views().is_empty());
    }

    #[test]
    fn update_policy_settings_badge_and_skip_version() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        tap(&mut rt, "rail/settings");
        assert!(rt.find("settings/update-card").is_some());

        // Policy cycles AutoCheck -> ManualOnly -> Disabled and persists.
        assert_eq!(
            rt.state.update_settings.policy,
            rustmail_core::update::UpdatePolicy::AutoCheck
        );
        rt.state.cycle_update_policy();
        assert_eq!(
            rt.state.db.load_update_settings().unwrap().policy,
            rustmail_core::update::UpdatePolicy::ManualOnly
        );
        rt.state.cycle_update_policy();
        assert_eq!(
            rt.state.db.load_update_settings().unwrap().policy,
            rustmail_core::update::UpdatePolicy::Disabled
        );

        // Channel toggles Stable -> PreRelease and persists.
        rt.state.toggle_update_channel();
        assert_eq!(
            rt.state.db.load_update_settings().unwrap().channel,
            rustmail_core::update::UpdateChannel::PreRelease
        );

        // Custom feed URL and Ed25519 pubkey validation & persistence.
        rt.state
            .update_feed_input
            .replace_text("https://mirror.example.com/rustmail/releases");
        rt.state.update_pubkey_input.replace_text("not-valid-hex");
        rt.state.save_update_settings();
        assert!(
            rt.state
                .db
                .load_update_settings()
                .unwrap()
                .signing_public_key
                .is_none()
        );

        let valid_pk = "a1".repeat(32);
        rt.state.update_pubkey_input.replace_text(valid_pk.clone());
        rt.state.save_update_settings();
        let saved_u = rt.state.db.load_update_settings().unwrap();
        assert_eq!(
            saved_u.feed_url,
            "https://mirror.example.com/rustmail/releases"
        );
        assert_eq!(
            saved_u.signing_public_key.as_deref(),
            Some(valid_pk.as_str())
        );

        rt.state.toggle_update_require_signature();
        assert!(
            rt.state
                .db
                .load_update_settings()
                .unwrap()
                .require_signature
        );

        // Mock available update shows top-bar badge and skip persists.
        rt.state.update_available = Some(rustmail_core::update::UpdateReleaseInfo {
            version: "9.9.9".into(),
            tag_name: "v9.9.9".into(),
            notes: "测试更新说明".into(),
            html_url: "https://github.com/HeLingQi/rustmail/releases/tag/v9.9.9".into(),
            published_at: None,
            asset_name: Some("rustmail-windows-x86_64.zip".into()),
            asset_url: Some("https://example.com/rustmail-windows-x86_64.zip".into()),
            checksums_url: None,
            checksums_sig_url: None,
            asset_sha256: Some("a".repeat(64)),
            signature_verified: true,
            is_prerelease: false,
        });
        tap(&mut rt, "rail/settings");
        assert!(rt.find("tabbar/update-badge").is_some());
        assert!(rt.find("settings/update-skip").is_some());

        rt.state.skip_available_update();
        tap(&mut rt, "rail/settings");
        assert!(rt.find("tabbar/update-badge").is_none());
        assert_eq!(
            rt.state
                .db
                .load_update_settings()
                .unwrap()
                .skipped_version
                .as_deref(),
            Some("9.9.9")
        );
    }

    #[test]
    fn active_module_tab_rail_theme_and_portable_bundle_button() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        // Mail view has no extra module tab chip; non-Mail rail shows active module tab chip.
        assert!(rt.find("tab/active-module").is_none());
        tap(&mut rt, "rail/contacts");
        assert!(rt.find("tab/active-module").is_some());

        // Left rail moon/sun button toggles dark theme.
        assert!(!rt.state.dark);
        tap(&mut rt, "rail/theme");
        assert!(rt.state.dark);
        tap(&mut rt, "rail/theme");
        assert!(!rt.state.dark);

        // Settings portable pack button creates a valid portable ZIP and cleans up.
        let tmp_zip =
            std::env::temp_dir().join(format!("rustmail-ui-portable-{}.zip", uuid::Uuid::new_v4()));
        rt.state
            .backup_zip_path
            .replace_text(tmp_zip.display().to_string());
        tap(&mut rt, "rail/settings");
        assert!(rt.find("tab/active-module").is_some());
        rt.state.create_portable_bundle();
        assert!(tmp_zip.is_file());
        assert!(
            rt.state
                .status_notice
                .as_deref()
                .is_some_and(|m| m.contains("便携包已生成"))
        );
        let _ = std::fs::remove_file(&tmp_zip);
    }

    #[test]
    fn embedded_app_icon_is_valid_png_and_loads() {
        assert!(APP_ICON_PNG.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(rune::set_app_icon(APP_ICON_PNG).is_ok());
    }

    #[test]
    fn account_wizard_step_by_step_and_enterprise_custom_domain() {
        let env = Env {
            system_dark: false,
            scale: 1.0,
        };
        let mut rt = Runtime::new(AppState::new_demo(), view::view, (1280.0, 740.0), env);
        rt.frame(0.0);

        tap(&mut rt, "sidebar/add-account");
        assert_eq!(rt.state.acct_wizard_step, 1);
        assert!(rt.find("acct/provider/tencent_exmail").is_some());
        assert!(rt.find("acct/password").is_none());

        // Empty email stays on Step 1 with validation banner.
        tap(&mut rt, "acct/autofill");
        assert_eq!(rt.state.acct_wizard_step, 1);
        assert!(
            rt.state
                .acct_test_status
                .as_ref()
                .is_some_and(|(ok, _)| !ok)
        );

        // Selecting Tencent Exmail preserves corporate preset for custom domains.
        tap(&mut rt, "acct/provider/tencent_exmail");
        rt.state.acct_email.replace_text("ceo@mycompany.cn");
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "acct/autofill");
        assert_eq!(rt.state.acct_wizard_step, 2);
        assert_eq!(rt.state.acct_in_host.text, "imap.exmail.qq.com");
        assert_eq!(rt.state.acct_smtp_host.text, "smtp.exmail.qq.com");
        assert!(rt.find("acct/guide-box").is_some());
        assert!(rt.find("acct/password").is_some());

        // Navigate to Step 3 and back to Step 2.
        tap(&mut rt, "acct/to-step3");
        assert_eq!(rt.state.acct_wizard_step, 3);
        assert!(rt.find("acct/in-host").is_some());
        tap(&mut rt, "acct/prev");
        assert_eq!(rt.state.acct_wizard_step, 2);

        // Re-opening dialog clears stale servers and OAuth2 tokens so custom accounts never inherit them.
        rt.state.acct_oauth_client_id.replace_text("stale-client");
        rt.state.start_oauth_login();
        assert!(rt.state.acct_oauth_access_token.is_some());
        rt.state.open_account_dialog();
        assert!(rt.state.acct_in_host.text.is_empty());
        assert!(rt.state.acct_smtp_host.text.is_empty());
        assert!(rt.state.acct_oauth_access_token.is_none());
        assert!(rt.state.acct_oauth_refresh_token.is_none());

        // Top stepper rejects malformed "@" and refreshes preset when email domain changes.
        rt.state.select_account_provider("qq");
        rt.state.acct_email.replace_text("@");
        rt.state.set_account_wizard_step(2);
        assert_eq!(rt.state.acct_wizard_step, 1);

        rt.state.acct_email.replace_text("alex@gmail.com");
        rt.state.set_account_wizard_step(2);
        assert_eq!(rt.state.acct_wizard_step, 2);
        assert_eq!(rt.state.acct_in_host.text, "imap.gmail.com");

        // Switching to a custom domain clears stale preset hosts; toggling protocol in Step 3 keeps custom host.
        rt.state.open_account_dialog();
        rt.state.acct_email.replace_text("ops@mycorp.io");
        rt.state.advance_account_wizard_step1();
        assert_eq!(rt.state.acct_wizard_step, 2);
        assert!(rt.state.acct_in_host.text.is_empty());
        rt.state.set_account_wizard_step(3);
        rt.state.acct_in_host.replace_text("mail.mycorp.io");
        rt.state
            .set_account_protocol(rustmail_core::model::AccountProtocol::Pop3);
        assert_eq!(rt.state.acct_in_host.text, "mail.mycorp.io");
        assert_eq!(rt.state.acct_in_port.text, "995");
    }

    #[test]
    fn adaptive_window_plan_covers_laptop_hidpi_desktop_and_clamps_saved_bounds() {
        // 1920x1080 @ 150% Windows laptop with 48pt taskbar => logical work area 1280x672.
        let win1080_150 = resolve_initial_window_plan(Some((1280.0, 672.0)), None, false);
        assert_eq!(win1080_150.size, (1152.0, 589.0));
        assert!(!win1080_150.maximized);
        assert!(win1080_150.size.0 + NATIVE_CHROME_RESERVE.0 <= 1280.0);
        assert!(win1080_150.size.1 + NATIVE_CHROME_RESERVE.1 <= 672.0);

        // 1366x768 @ 125% compact laptop => auto-maximize with safe restore bounds.
        let compact = resolve_initial_window_plan(Some((1092.0, 566.0)), None, false);
        assert!(compact.maximized);
        assert!(compact.size.0 <= 1060.0 && compact.size.0 >= 900.0);
        assert!(compact.size.1 <= 514.0 && compact.size.1 >= 500.0);

        // 1920x1080 @ 125% => 1536x816 work area.
        let win1080_125 = resolve_initial_window_plan(Some((1536.0, 816.0)), None, false);
        assert_eq!(win1080_125.size, (1306.0, 702.0));
        assert!(!win1080_125.maximized);

        // 1920x1080 @ 100% => 1920x1032 work area.
        let win1080_100 = resolve_initial_window_plan(Some((1920.0, 1032.0)), None, false);
        assert_eq!(win1080_100.size, (1498.0, 846.0));
        assert!(!win1080_100.maximized);

        // 2K / 4K cap at MAX_DEFAULT_WINDOW_SIZE.
        let qhd = resolve_initial_window_plan(Some((2560.0, 1392.0)), None, false);
        assert_eq!(qhd.size, (1680.0, 1040.0));
        assert!(!qhd.maximized);
        let uhd = resolve_initial_window_plan(Some((3840.0, 2112.0)), None, false);
        assert_eq!(uhd.size, (1680.0, 1040.0));
        assert!(!uhd.maximized);

        // Wayland display without OS work-area inset deducts 48pt panel reserve.
        let wayland_display = rune::Display {
            id: None,
            name: None,
            position: (0, 0),
            size: (2560, 1600),
            scale: 2.0,
            primary: true,
        };
        assert_eq!(
            logical_work_area_from_displays(&[wayland_display]),
            Some((1280.0, 752.0))
        );

        let short_wayland = rune::Display {
            id: None,
            name: None,
            position: (0, 0),
            size: (800, 480),
            scale: 1.0,
            primary: true,
        };
        let (_, short_h) = logical_work_area_from_displays(&[short_wayland]).unwrap();
        assert!((360.0..=480.0).contains(&short_h));

        // Portable bundle saved from 4K desktop clamps safely onto 1280x672 laptop.
        let saved_large = parse_saved_window_state("1680,1040,0").unwrap();
        let restored = resolve_initial_window_plan(Some((1280.0, 672.0)), Some(saved_large), false);
        assert_eq!(restored.size, (1248.0, 620.0));
        assert!(!restored.maximized);

        let saved_max = parse_saved_window_state("1200,700,1").unwrap();
        let restored_max =
            resolve_initial_window_plan(Some((1280.0, 672.0)), Some(saved_max), false);
        assert_eq!(restored_max.size, (1200.0, 620.0));
        assert!(restored_max.maximized);

        // Invalid strings rejected; headless stays deterministic.
        assert!(parse_saved_window_state("bad").is_none());
        assert!(parse_saved_window_state("100,100,0").is_none());
        assert!(parse_saved_window_state("1200,700,maybe").is_none());
        assert!(parse_saved_window_state("1200,700,0,extra").is_none());
        assert_eq!(format_saved_window_state(1152, 589, false), "1152,589,0");
        let headless = resolve_initial_window_plan(Some((1280.0, 672.0)), Some(saved_max), true);
        assert_eq!(headless.size, DEFAULT_HEADLESS_SIZE);
        assert!(!headless.maximized);
    }

    #[test]
    fn minimum_and_compact_laptop_viewports_render_mailbox_and_wizard() {
        for size in [(900.0, 500.0), (1152.0, 589.0)] {
            let env = Env {
                system_dark: false,
                scale: 1.0,
            };
            let mut rt = Runtime::new(AppState::new_demo(), view::view, size, env);
            rt.frame(0.0);
            assert!(rt.find("split/left-main").is_some());
            assert!(rt.find("split/mid-right").is_some());

            tap(&mut rt, "sidebar/add-account");
            assert!(rt.find("acct/autofill").is_some());
            rt.state.acct_email.replace_text("user@qq.com");
            rt.frame(1.0 / 60.0);
            tap(&mut rt, "acct/autofill");
            assert_eq!(rt.state.acct_wizard_step, 2);
            assert!(rt.find("acct/to-step3").is_some());
            tap(&mut rt, "acct/to-step3");
            assert_eq!(rt.state.acct_wizard_step, 3);
            assert!(rt.find("acct/save").is_some());
        }
    }

    #[test]
    fn editing_existing_oauth_account_preserves_saved_credentials() {
        let mut s = AppState::new_demo();
        let oauth_cfg = rustmail_core::model::AccountConfig {
            protocol: rustmail_core::model::AccountProtocol::Imap,
            imap_host: "imap.gmail.com".into(),
            imap_port: 993,
            imap_tls: rustmail_core::model::TlsSecurity::ImplicitTls,
            pop3_host: String::new(),
            pop3_port: 995,
            pop3_tls: rustmail_core::model::TlsSecurity::ImplicitTls,
            smtp_host: "smtp.gmail.com".into(),
            smtp_port: 465,
            smtp_tls: rustmail_core::model::TlsSecurity::ImplicitTls,
            username: "alex@gmail.com".into(),
            auth_mode: rustmail_core::model::AccountAuthMode::OAuth2,
            keep_on_server: true,
            oauth_provider: Some("gmail".into()),
            oauth_client_id: Some("client-123".into()),
        };
        s.db.save_account_full(
            "acc-oauth",
            "Gmail",
            "alex@gmail.com",
            &oauth_cfg,
            Some("enc:dummy-blob"),
            true,
            0,
        )
        .unwrap();

        // Editing an existing OAuth2 account keeps stored tokens even after in-memory clear.
        s.open_edit_account_dialog("acc-oauth");
        assert!(s.acct_oauth_access_token.is_none());
        s.acct_name.replace_text("Gmail Work");
        let (_, secret) = s.build_account_config().unwrap();
        assert!(secret.oauth_access_token.is_none());

        // Switching an existing OAuth2 account to password mode with empty password must fail.
        s.acct_auth_mode = rustmail_core::model::AccountAuthMode::Password;
        s.acct_password.replace_text("");
        assert!(s.build_account_config().is_err());

        // Switching an existing password account to OAuth2 still requires browser auth first.
        let mut pw_cfg = oauth_cfg;
        pw_cfg.auth_mode = rustmail_core::model::AccountAuthMode::Password;
        pw_cfg.oauth_provider = None;
        pw_cfg.oauth_client_id = None;
        s.db.save_account_full(
            "acc-pw",
            "QQ",
            "user@qq.com",
            &pw_cfg,
            Some("enc:pw-blob"),
            true,
            0,
        )
        .unwrap();
        s.open_edit_account_dialog("acc-pw");
        s.acct_auth_mode = rustmail_core::model::AccountAuthMode::OAuth2;
        s.acct_oauth_client_id.replace_text("client-456");
        assert!(s.build_account_config().is_err());
    }

    #[test]
    fn external_url_allowlist_blocks_dangerous_schemes() {
        assert!(is_safe_external_url("https://github.com/HeLingQi/rustmail"));
        assert!(is_safe_external_url("http://127.0.0.1:8080/callback"));
        assert!(!is_safe_external_url("file:///etc/passwd"));
        assert!(!is_safe_external_url("smb://evil/share"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("ms-msdt:/id PCWDiagnostic"));
        assert!(!is_safe_external_url("https://example.com/\r\nX:1"));
    }
}
