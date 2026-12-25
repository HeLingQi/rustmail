use std::time::Instant;

use rustmail_core::db::MailDb;
use rustmail_core::ipc::{MessageFilter, MessageSort};
use rustmail_core::tokenizer::tokenize_for_fts;

#[test]
fn scale_benchmark_folder_pagination_and_chinese_fts() {
    let count: usize = std::env::var("RUSTMAIL_BENCH_COUNT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10_000);

    let dir = std::env::temp_dir().join(format!("rustmail-scale-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("scale.db");

    let db = MailDb::open(&db_path).unwrap();
    db.upsert_account("acc-b", "压测箱", "bench@example.com", "imap", true, 1)
        .unwrap();
    db.ensure_default_folders("acc-b").unwrap();
    let inbox = db
        .find_folder_by_role("acc-b", rustmail_core::model::FolderRole::Inbox)
        .unwrap()
        .unwrap();

    // Fast batched transaction inserting `count` realistic Chinese/English messages & FTS rows.
    let t_insert = Instant::now();
    {
        let mut conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "synchronous", "OFF").unwrap();
        let tx = conn.transaction().unwrap();
        {
            let mut m_stmt = tx
                .prepare(
                    "INSERT INTO messages (
                        id, account_id, folder_id, message_id, thread_id,
                        from_name, from_addr, to_addrs_json, cc_addrs_json,
                        subject, snippet, text_body, sent_at, size_bytes,
                        is_read, is_flagged, has_attachments, track_id
                    ) VALUES (
                        ?1, 'acc-b', ?2, ?3, ?4,
                        ?5, ?6, '[\"bench@example.com\"]', '[]',
                        ?7, ?8, ?9, ?10, ?11,
                        ?12, ?13, 0, ?14
                    )",
                )
                .unwrap();
            let mut f_stmt = tx
                .prepare("INSERT INTO messages_fts (msg_id, folder_id, tokens) VALUES (?1, ?2, ?3)")
                .unwrap();

            for i in 0..count {
                let id = format!("m-{i}");
                let mid = format!("<m-{i}@bench.local>");
                let (subject, body, track) = if i == count / 2 {
                    (
                        "2026 年度特批合同最终版".to_owned(),
                        "特批合同已签字确认，请立即安排发货。".to_owned(),
                        Some("trk-target".to_owned()),
                    )
                } else if i % 10 == 0 {
                    (
                        format!("第 {i} 批照明产品批发报价"),
                        format!("Spring collection wholesale quote #{i} 阶梯报价更新。"),
                        None,
                    )
                } else {
                    (
                        format!("日常客户跟进通知 #{i}"),
                        format!("Order delivery update and meeting notes {i}."),
                        None,
                    )
                };
                let is_read = i64::from(i % 3 != 0);
                let is_flagged = i64::from(i % 20 == 0);
                let sent_at = 1_700_000_000i64 + i as i64;
                m_stmt
                    .execute(rusqlite::params![
                        id,
                        inbox,
                        mid,
                        mid,
                        "测试发件人",
                        format!("sender{}@example.com", i % 50),
                        subject,
                        &subject,
                        body,
                        sent_at,
                        1024 + (i % 4096) as i64,
                        is_read,
                        is_flagged,
                        track,
                    ])
                    .unwrap();
                let tokens = tokenize_for_fts(&format!("{subject} {body}"));
                f_stmt
                    .execute(rusqlite::params![id, inbox, tokens])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    let insert_ms = t_insert.elapsed().as_secs_f64() * 1000.0;

    let t_count = Instant::now();
    let total = db
        .count_messages_in_folder(&inbox, MessageFilter::All)
        .unwrap();
    let count_ms = t_count.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(total, count);

    let t_p0 = Instant::now();
    let p0 = db
        .list_messages_in_folder_page(&inbox, MessageFilter::All, MessageSort::DateDesc, 50, 0)
        .unwrap();
    let p0_ms = t_p0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(p0.len(), 50);
    assert_eq!(p0[0].id, format!("m-{}", count - 1));

    let t_th_count = Instant::now();
    let th_total = db
        .count_threads_in_folder(&inbox, MessageFilter::All)
        .unwrap();
    let th_count_ms = t_th_count.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(th_total, count);

    let t_th_p0 = Instant::now();
    let th_p0 = db
        .list_threads_in_folder_page(&inbox, MessageFilter::All, MessageSort::DateDesc, 50, 0)
        .unwrap();
    let th_p0_ms = t_th_p0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(th_p0.len(), 50);
    println!("threads: count={th_count_ms:.2}ms page0={th_p0_ms:.2}ms");

    let t_mid = Instant::now();
    let pmid = db
        .list_messages_in_folder_page(
            &inbox,
            MessageFilter::All,
            MessageSort::DateDesc,
            50,
            count / 2,
        )
        .unwrap();
    let pmid_ms = t_mid.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(pmid.len(), 50);

    let t_unread = Instant::now();
    let unread = db
        .list_messages_in_folder_page(&inbox, MessageFilter::Unread, MessageSort::DateDesc, 50, 0)
        .unwrap();
    let unread_ms = t_unread.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(unread.len(), 50);

    let t_fts_rare = Instant::now();
    let rare_hits = db.search_messages("特批合同", Some(&inbox)).unwrap();
    let fts_rare_ms = t_fts_rare.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(rare_hits.len(), 1);
    assert_eq!(rare_hits[0].id, format!("m-{}", count / 2));

    let t_fts_common = Instant::now();
    let common_hits = db.search_messages("报价", Some(&inbox)).unwrap();
    let fts_common_ms = t_fts_common.elapsed().as_secs_f64() * 1000.0;
    assert!(!common_hits.is_empty() && common_hits.len() <= 200);

    let t_mid_lookup = Instant::now();
    let target_mid = format!("<m-{}@bench.local>", count / 2);
    let tid = db
        .find_track_id_by_message_id(&target_mid)
        .unwrap()
        .unwrap();
    let mid_lookup_ms = t_mid_lookup.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(tid, "trk-target");

    println!(
        "SCALE N={count}: insert={insert_ms:.1}ms count={count_ms:.2}ms page0={p0_ms:.2}ms pageMid={pmid_ms:.2}ms unread={unread_ms:.2}ms ftsRare={fts_rare_ms:.2}ms ftsCommon={fts_common_ms:.2}ms (hits={}) msgIdLookup={mid_lookup_ms:.3}ms",
        common_hits.len()
    );

    // Keep assertions realistic for both debug 10k and release 100k runs.
    if !cfg!(debug_assertions) && count >= 100_000 {
        assert!(p0_ms < 25.0, "page0 too slow: {p0_ms:.2}ms");
        assert!(pmid_ms < 25.0, "pageMid too slow: {pmid_ms:.2}ms");
        assert!(fts_rare_ms < 150.0, "ftsRare too slow: {fts_rare_ms:.2}ms");
        assert!(
            fts_common_ms < 150.0,
            "ftsCommon too slow: {fts_common_ms:.2}ms"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
