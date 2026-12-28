use serde::{Deserialize, Serialize};

use crate::db::MailDb;
use crate::error::CoreError;
use crate::model::MessageDetail;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleField {
    From,
    To,
    Subject,
    Body,
    HasAttachments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleOp {
    Contains,
    NotContains,
    Equals,
    StartsWith,
    EndsWith,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    All,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleCondition {
    pub field: RuleField,
    pub op: RuleOp,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAction {
    MoveToFolder(String),
    AddTag(String),
    MarkRead,
    MarkFlagged,
    MoveToTrash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MailRule {
    pub id: String,
    pub name: String,
    pub account_id: Option<String>,
    pub mode: MatchMode,
    pub conditions: Vec<RuleCondition>,
    pub actions: Vec<RuleAction>,
    pub enabled: bool,
    pub priority: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuleMatchReport {
    pub evaluated_messages: usize,
    pub matched_rules: usize,
    pub executed_actions: usize,
}

pub fn save_rule(db: &MailDb, rule: &MailRule) -> Result<(), CoreError> {
    save_rule_for_user(db, "", rule)
}

pub fn save_rule_for_user(
    db: &MailDb,
    owner_user_id: &str,
    rule: &MailRule,
) -> Result<(), CoreError> {
    let cond_payload = serde_json::json!({
        "mode": rule.mode,
        "conditions": rule.conditions,
    });
    let cond_json = serde_json::to_string(&cond_payload)
        .map_err(|e| CoreError::InvalidInput(format!("serialize rule conditions: {e}")))?;
    let action_json = serde_json::to_string(&rule.actions)
        .map_err(|e| CoreError::InvalidInput(format!("serialize rule actions: {e}")))?;
    db.upsert_rule_raw_for_user(
        owner_user_id,
        &rule.id,
        &rule.name,
        rule.account_id.as_deref(),
        &cond_json,
        &action_json,
        rule.enabled,
        rule.priority,
    )
}

pub fn list_rules(db: &MailDb) -> Result<Vec<MailRule>, CoreError> {
    decode_rule_rows(db.list_rules_raw()?)
}

pub fn list_rules_for_user(db: &MailDb, owner_user_id: &str) -> Result<Vec<MailRule>, CoreError> {
    decode_rule_rows(db.list_rules_raw_for_user(owner_user_id)?)
}

fn decode_rule_rows(rows: Vec<crate::db::RawRuleRow>) -> Result<Vec<MailRule>, CoreError> {
    let mut rules = Vec::with_capacity(rows.len());
    for (id, name, account_id, cond_json, action_json, enabled, priority) in rows {
        let cond_val: serde_json::Value = serde_json::from_str(&cond_json)
            .map_err(|e| CoreError::InvalidInput(format!("invalid rule condition json: {e}")))?;
        let mode: MatchMode = serde_json::from_value(
            cond_val
                .get("mode")
                .cloned()
                .unwrap_or(serde_json::json!("any")),
        )
        .map_err(|e| CoreError::InvalidInput(format!("invalid rule mode: {e}")))?;
        let conditions: Vec<RuleCondition> = serde_json::from_value(
            cond_val
                .get("conditions")
                .cloned()
                .unwrap_or(serde_json::json!([])),
        )
        .map_err(|e| CoreError::InvalidInput(format!("invalid rule conditions: {e}")))?;
        let actions: Vec<RuleAction> = serde_json::from_str(&action_json)
            .map_err(|e| CoreError::InvalidInput(format!("invalid rule actions: {e}")))?;
        rules.push(MailRule {
            id,
            name,
            account_id,
            mode,
            conditions,
            actions,
            enabled,
            priority,
        });
    }
    Ok(rules)
}

pub fn evaluate_rule(rule: &MailRule, msg: &MessageDetail) -> bool {
    if !rule.enabled || rule.conditions.is_empty() {
        return false;
    }
    if let Some(acc) = rule.account_id.as_deref()
        && acc != msg.summary.account_id
    {
        return false;
    }
    match rule.mode {
        MatchMode::All => rule.conditions.iter().all(|c| match_condition(c, msg)),
        MatchMode::Any => rule.conditions.iter().any(|c| match_condition(c, msg)),
    }
}

fn match_condition(cond: &RuleCondition, msg: &MessageDetail) -> bool {
    let needle = cond.value.trim().to_ascii_lowercase();
    let haystack = match cond.field {
        RuleField::From => {
            format!("{} {}", msg.summary.from_name, msg.summary.from_addr).to_ascii_lowercase()
        }
        RuleField::To => msg.summary.to_addrs.join(" ").to_ascii_lowercase(),
        RuleField::Subject => msg.summary.subject.to_ascii_lowercase(),
        RuleField::Body => msg.text_body.to_ascii_lowercase(),
        RuleField::HasAttachments => {
            let expected = matches!(needle.as_str(), "true" | "1" | "yes" | "是");
            return !msg.attachments.is_empty() == expected;
        }
    };

    if needle.is_empty() {
        return false;
    }
    match cond.op {
        RuleOp::Contains => haystack.contains(&needle),
        RuleOp::NotContains => !haystack.contains(&needle),
        RuleOp::Equals => haystack.trim() == needle,
        RuleOp::StartsWith => haystack.trim_start().starts_with(&needle),
        RuleOp::EndsWith => haystack.trim_end().ends_with(&needle),
    }
}

pub fn apply_rules_to_message(db: &MailDb, message_id: &str) -> Result<RuleMatchReport, CoreError> {
    let Some(detail) = db.get_message_detail(message_id)? else {
        return Ok(RuleMatchReport::default());
    };
    let owner = db
        .lookup_account_owner(&detail.summary.account_id)?
        .unwrap_or_default();
    let rules = list_rules_for_user(db, &owner)?;
    apply_rules_slice_to_detail(db, &owner, &detail, &rules)
}

pub fn apply_rules_to_message_for_user(
    db: &MailDb,
    owner_user_id: &str,
    message_id: &str,
) -> Result<RuleMatchReport, CoreError> {
    let Some(detail) = db.get_message_detail(message_id)? else {
        return Ok(RuleMatchReport::default());
    };
    let rules = list_rules_for_user(db, owner_user_id)?;
    apply_rules_slice_to_detail(db, owner_user_id, &detail, &rules)
}

fn apply_rules_slice_to_detail(
    db: &MailDb,
    owner_user_id: &str,
    detail: &MessageDetail,
    rules: &[MailRule],
) -> Result<RuleMatchReport, CoreError> {
    let message_id = &detail.summary.id;
    let mut is_flagged = detail.summary.is_flagged;
    let mut report = RuleMatchReport {
        evaluated_messages: 1,
        ..RuleMatchReport::default()
    };

    for rule in rules {
        if !evaluate_rule(rule, detail) {
            continue;
        }
        report.matched_rules += 1;
        for action in &rule.actions {
            match action {
                RuleAction::AddTag(tag_id) => {
                    if !owner_user_id.is_empty()
                        && !db.tag_belongs_to(tag_id, owner_user_id).unwrap_or(false)
                    {
                        continue;
                    }
                    db.add_tag_to_message(message_id, tag_id)?;
                }
                RuleAction::MarkRead => {
                    db.set_message_read(message_id, true)?;
                }
                RuleAction::MarkFlagged => {
                    if !is_flagged {
                        let _ = db.toggle_message_flag(message_id)?;
                        is_flagged = true;
                    }
                }
                RuleAction::MoveToFolder(folder_id) => {
                    // Reject cross-account folder moves inside the rule engine as defense-in-depth.
                    let same_account = db
                        .get_folder_account_id(folder_id)?
                        .is_some_and(|acc| acc == detail.summary.account_id);
                    if !same_account {
                        continue;
                    }
                    db.move_message_to_folder(message_id, folder_id)?;
                }
                RuleAction::MoveToTrash => {
                    db.move_message_to_trash(message_id)?;
                }
            }
            report.executed_actions += 1;
        }
    }
    Ok(report)
}

pub fn run_rules_on_folder(db: &MailDb, folder_id: &str) -> Result<RuleMatchReport, CoreError> {
    let owner = db
        .get_folder_account_id(folder_id)?
        .and_then(|aid| db.lookup_account_owner(&aid).ok().flatten())
        .unwrap_or_default();
    run_rules_on_folder_for_user(db, &owner, folder_id)
}

pub fn run_rules_on_folder_for_user(
    db: &MailDb,
    owner_user_id: &str,
    folder_id: &str,
) -> Result<RuleMatchReport, CoreError> {
    let rules = list_rules_for_user(db, owner_user_id)?;
    let messages = db.list_messages_in_folder(
        folder_id,
        crate::ipc::MessageFilter::All,
        crate::ipc::MessageSort::DateDesc,
    )?;
    let mut total = RuleMatchReport::default();
    for m in messages {
        if let Some(detail) = db.get_message_detail(&m.id)? {
            let sub = apply_rules_slice_to_detail(db, owner_user_id, &detail, &rules)?;
            total.evaluated_messages += sub.evaluated_messages;
            total.matched_rules += sub.matched_rules;
            total.executed_actions += sub.executed_actions;
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{MessageFilter, MessageSort};
    use crate::model::Tag;

    #[test]
    fn evaluates_all_any_priority_disabled_and_executes_actions() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();
        db.upsert_tag(&Tag {
            id: "tag-quote".into(),
            name: "报价跟踪".into(),
            color: "#D97706".into(),
        })
        .unwrap();

        let rule_all = MailRule {
            id: "r-all".into(),
            name: "英文报价自动归档".into(),
            account_id: Some("acc-work".into()),
            mode: MatchMode::All,
            conditions: vec![
                RuleCondition {
                    field: RuleField::Subject,
                    op: RuleOp::Contains,
                    value: "quote".into(),
                },
                RuleCondition {
                    field: RuleField::From,
                    op: RuleOp::EndsWith,
                    value: "luma.example".into(),
                },
            ],
            actions: vec![
                RuleAction::AddTag("tag-quote".into()),
                RuleAction::MarkRead,
                RuleAction::MarkFlagged,
                RuleAction::MoveToFolder("fld-crm".into()),
            ],
            enabled: true,
            priority: 100,
        };
        let rule_disabled = MailRule {
            id: "r-off".into(),
            name: "禁用规则".into(),
            account_id: None,
            mode: MatchMode::Any,
            conditions: vec![RuleCondition {
                field: RuleField::Subject,
                op: RuleOp::Contains,
                value: "样品".into(),
            }],
            actions: vec![RuleAction::MoveToTrash],
            enabled: false,
            priority: 50,
        };

        save_rule(&db, &rule_all).unwrap();
        save_rule(&db, &rule_disabled).unwrap();
        let loaded = list_rules(&db).unwrap();
        assert!(loaded.len() >= 2);
        assert_eq!(loaded[0].priority, 100);

        let report = run_rules_on_folder(&db, "fld-inbox").unwrap();
        assert!(report.matched_rules >= 1);
        assert!(report.executed_actions >= 4);

        let m3 = db.get_message_detail("msg-3").unwrap().unwrap();
        assert_eq!(m3.summary.folder_id, "fld-crm");
        assert!(m3.summary.is_read);
        assert!(m3.summary.is_flagged);
        assert!(m3.summary.tags.iter().any(|t| t.id == "tag-quote"));

        // Disabled rule must not move msg-4 to trash.
        let m4 = db.get_message_detail("msg-4").unwrap().unwrap();
        assert_eq!(m4.summary.folder_id, "fld-inbox");

        // FTS folder scope stays in sync after rule moves msg-3.
        let crm_hits = db.search_messages("Lighting", Some("fld-crm")).unwrap();
        assert_eq!(crm_hits.len(), 1);
        let inbox_left = db
            .list_messages_in_folder("fld-inbox", MessageFilter::All, MessageSort::DateDesc)
            .unwrap();
        assert!(!inbox_left.iter().any(|m| m.id == "msg-3"));
    }

    #[test]
    fn duplicate_mark_flagged_rules_keep_message_flagged() {
        let mut db = MailDb::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();
        if db
            .get_message_detail("msg-3")
            .unwrap()
            .unwrap()
            .summary
            .is_flagged
        {
            db.toggle_message_flag("msg-3").unwrap();
        }
        for id in ["r-flag-1", "r-flag-2"] {
            save_rule(
                &db,
                &MailRule {
                    id: id.into(),
                    name: id.into(),
                    account_id: None,
                    mode: MatchMode::Any,
                    conditions: vec![RuleCondition {
                        field: RuleField::Subject,
                        op: RuleOp::Contains,
                        value: "quote".into(),
                    }],
                    actions: vec![RuleAction::MarkFlagged],
                    enabled: true,
                    priority: 10,
                },
            )
            .unwrap();
        }
        apply_rules_to_message(&db, "msg-3").unwrap();
        assert!(
            db.get_message_detail("msg-3")
                .unwrap()
                .unwrap()
                .summary
                .is_flagged
        );
    }
}
