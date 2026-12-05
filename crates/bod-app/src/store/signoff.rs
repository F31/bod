//! 设备签署的库层（V1.6.1 切片 1 / V16-T5，任务 1.8 ①）。
//!
//! 判定仍在 [`crate::mobile_control`]：验签顺序、回执内容、`RejectedDigestChanged`
//! 的语义都在那里，是纯值判断。这里只做两件事——**把已经成立的签署写下来**，
//! 以及**把写下来的历史读回来**。
//!
//! 三条刻意的取舍：
//!
//! 1. **不校验签名。** 写库的函数不做验签：验签要的是「此刻目标是什么版本」，
//!    那是调用方在拿到目标事实之后的事。在这里再判一次，等于同一件事有两处判据，
//!    而两处判完之后 `record_signoff` 仍然不知道调用方到底按哪一版签的。
//!    所以入口只校验**形态**（字段非空、修订号非负），语义由上一步负责。
//!    写进来的东西被读回时不做二次推断——历史记录只回答「当时写了什么」。
//! 2. **重复回执不是故障。** `receipt_id` 唯一；第二次写同一个回执只可能是重放或
//!    双写，处置是「查回执 / 换键」，不是重试。所以给它单独的稳定码，
//!    而不是混进 `StoreError::Sql`——后者会被当成数据库故障去查磁盘。
//! 3. **读路径不带过滤。** 可见性收窄在投影层（`deliverable_detail::project`）
//!    按目标做，这里按（公司, 跟踪项）一次取全量。在库层按可见客户过滤，
//!    会让投影层失去「哪些被裁掉了」这一信息。

use rusqlite::params;

use super::{SqliteStore, StoreError};

/// 写入一条签署需要的全部事实（都是落库值，不做换算）。
pub struct NewSignoff<'a> {
    pub signoff_id: &'a str,
    pub company_id: &'a str,
    pub tracking_id: &'a str,
    pub target_id: &'a str,
    /// 签署时看到的修订号。
    pub revision: u32,
    /// 签署时看到的成果摘要。与 `revision` 一起说明「签的是哪一版」。
    pub artifact_digest: &'a str,
    pub device_id: &'a str,
    pub key_id: &'a str,
    /// 发起这次签署的会话主体（宿主验过的那一个）。设备与密钥都是自报值，
    /// 只有这一格能回答「谁签的」。
    pub signed_by: &'a str,
    pub receipt_id: &'a str,
    pub signed_at_ms: i64,
    pub recorded_at_ms: i64,
}

/// 从库里读回的一条签署。追加式：同一次签署此后不会被改写。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignoffRecord {
    pub signoff_id: String,
    pub target_id: String,
    pub revision: u32,
    pub artifact_digest: String,
    pub device_id: String,
    pub key_id: String,
    /// 发起这次签署的会话主体。
    pub signed_by: String,
    pub receipt_id: String,
    pub signed_at_ms: i64,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignoffError {
    /// 缺主键或公司/跟踪项/目标/摘要/设备/密钥/回执。
    EmptyField(&'static str),
    /// 同一个 `signoff_id` 已经写过。
    DuplicateSignoff { signoff_id: String },
    /// 同一个回执已经写过：一次签署只有一条回执。
    DuplicateReceipt { receipt_id: String },
    /// 库里的修订号读不成 `u32`。如实报错而不是截断——截断后的修订号会与
    /// 另一次真实签署撞成同一个值。
    InvalidRevision(i64),
}

impl SignoffError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyField(_) => "signoff-missing-field",
            Self::DuplicateSignoff { .. } => "signoff-duplicate-id",
            Self::DuplicateReceipt { .. } => "signoff-duplicate-receipt",
            Self::InvalidRevision(_) => "signoff-invalid-revision",
        }
    }

    pub fn explain(&self) -> String {
        match self {
            Self::EmptyField(name) => format!("签署记录缺少 {name}"),
            Self::DuplicateSignoff { signoff_id } => format!("签署标识已存在：{signoff_id}"),
            Self::DuplicateReceipt { receipt_id } => format!("回执已登记过：{receipt_id}"),
            Self::InvalidRevision(revision) => format!("修订号不合法：{revision}"),
        }
    }
}

impl std::fmt::Display for SignoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.explain())
    }
}

impl std::error::Error for SignoffError {}

// SQLite 扩展错误码。用扩展码而不是大类：`ConstraintViolation` 同时覆盖 CHECK
// 与 UNIQUE，混为一谈会把「字段为空」报成「回执重复」——那是一条会把排障带偏的错误。
const SQLITE_CONSTRAINT_PRIMARYKEY: i32 = 1555;
const SQLITE_CONSTRAINT_UNIQUE: i32 = 2067;

impl SqliteStore {
    /// 登记一条签署。追加式：已写下的签署不会被覆盖，重复写直接拒绝。
    pub fn record_signoff(&self, row: &NewSignoff<'_>) -> Result<(), StoreError> {
        for (value, name) in [
            (row.signoff_id, "signoff_id"),
            (row.company_id, "company_id"),
            (row.tracking_id, "tracking_id"),
            (row.target_id, "target_id"),
            (row.artifact_digest, "artifact_digest"),
            (row.device_id, "device_id"),
            (row.key_id, "key_id"),
            (row.signed_by, "signed_by"),
            (row.receipt_id, "receipt_id"),
        ] {
            if value.trim().is_empty() {
                return Err(StoreError::Signoff(SignoffError::EmptyField(name)));
            }
        }
        self.conn
            .execute(
                "INSERT INTO delivery_signoffs (
                     signoff_id, company_id, tracking_id, target_id, revision,
                     artifact_digest, device_id, key_id, signed_by, receipt_id,
                     signed_at_ms, recorded_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    row.signoff_id,
                    row.company_id,
                    row.tracking_id,
                    row.target_id,
                    i64::from(row.revision),
                    row.artifact_digest,
                    row.device_id,
                    row.key_id,
                    row.signed_by,
                    row.receipt_id,
                    row.signed_at_ms,
                    row.recorded_at_ms,
                ],
            )
            .map(|_| ())
            .map_err(|err| match err {
                rusqlite::Error::SqliteFailure(inner, _)
                    if inner.extended_code == SQLITE_CONSTRAINT_UNIQUE =>
                {
                    StoreError::Signoff(SignoffError::DuplicateReceipt {
                        receipt_id: row.receipt_id.to_string(),
                    })
                }
                rusqlite::Error::SqliteFailure(inner, _)
                    if inner.extended_code == SQLITE_CONSTRAINT_PRIMARYKEY =>
                {
                    StoreError::Signoff(SignoffError::DuplicateSignoff {
                        signoff_id: row.signoff_id.to_string(),
                    })
                }
                other => StoreError::Sql(other),
            })
    }

    /// 读一个跟踪项下的全部签署，按签署时刻从早到晚。
    ///
    /// 读全量而不是「每目标最新一条」：判据要的是历史——旧回执在制品被更正后
    /// 仍然指向签署时那一版。只留最新一条，那份历史就没了。
    pub fn signoffs_for(
        &self,
        company_id: &str,
        tracking_id: &str,
    ) -> Result<Vec<SignoffRecord>, StoreError> {
        signoffs_for(&self.conn, company_id, tracking_id)
    }
}

/// 装配详情时的读路径入口：`store::delivery::delivery_detail_rows` 手里只有一个
/// `Connection`（它不借用 `SqliteStore`），所以读逻辑做成自由函数，两处共用一份 SQL。
pub(crate) fn signoffs_for(
    conn: &rusqlite::Connection,
    company_id: &str,
    tracking_id: &str,
) -> Result<Vec<SignoffRecord>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT signoff_id, target_id, revision, artifact_digest, device_id,
                key_id, signed_by, receipt_id, signed_at_ms, recorded_at_ms
         FROM delivery_signoffs
         WHERE company_id = ?1 AND tracking_id = ?2
         ORDER BY signed_at_ms ASC, recorded_at_ms ASC, signoff_id ASC",
    )?;
    let rows = stmt.query_map(params![company_id, tracking_id], |row| {
        let revision: i64 = row.get(2)?;
        Ok((
            SignoffRecord {
                signoff_id: row.get(0)?,
                target_id: row.get(1)?,
                // 先占位，下面统一换算：`u32::try_from` 失败要报业务错误，
                // 不是在 `query_map` 的闭包里造一个 `rusqlite::Error`。
                revision: 0,
                artifact_digest: row.get(3)?,
                device_id: row.get(4)?,
                key_id: row.get(5)?,
                signed_by: row.get(6)?,
                receipt_id: row.get(7)?,
                signed_at_ms: row.get(8)?,
                recorded_at_ms: row.get(9)?,
            },
            revision,
        ))
    })?;
    let mut records = Vec::new();
    for row in rows {
        let (mut record, raw_revision) = row.map_err(StoreError::Sql)?;
        record.revision =
            u32::try_from(raw_revision).map_err(|_| SignoffError::InvalidRevision(raw_revision))?;
        records.push(record);
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;

    const COMPANY: &str = "company-1";
    const TRACKING: &str = "tracking-1";

    fn open_store() -> SqliteStore {
        let mut config = BodConfig::default();
        config.sqlite.busy_timeout_ms = 5_000;
        SqliteStore::in_memory(&config).expect("内存库应可打开")
    }

    fn row<'a>(signoff_id: &'a str, receipt_id: &'a str) -> NewSignoff<'a> {
        NewSignoff {
            signoff_id,
            company_id: COMPANY,
            tracking_id: TRACKING,
            target_id: "target-a",
            revision: 3,
            artifact_digest: "sha256:aaa",
            device_id: "device-mobile-1",
            key_id: "key-1",
            signed_by: "user-dev",
            receipt_id,
            signed_at_ms: 1_000,
            recorded_at_ms: 1_000,
        }
    }

    /// 写下去的修订号与摘要必须原样读回。少任何一列，「签的是哪一版」就答不上来。
    #[test]
    fn signoff_round_trips_revision_and_digest() {
        let store = open_store();
        store.record_signoff(&row("so-1", "rcpt-1")).unwrap();

        let records = store.signoffs_for(COMPANY, TRACKING).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].receipt_id, "rcpt-1");
        assert_eq!(records[0].revision, 3);
        assert_eq!(records[0].artifact_digest, "sha256:aaa");
        assert_eq!(records[0].target_id, "target-a");
        assert_eq!(records[0].device_id, "device-mobile-1");
        assert_eq!(records[0].key_id, "key-1");
        assert_eq!(
            records[0].signed_by, "user-dev",
            "谁签的：设备与密钥都是自报值，只有会话主体是宿主验过的"
        );
        assert_eq!(records[0].signed_at_ms, 1_000);
    }

    /// 历史是追加的：同一目标签两次，两条都在，且按签署时刻从早到晚。
    #[test]
    fn signing_again_appends_instead_of_replacing() {
        let store = open_store();
        store.record_signoff(&row("so-1", "rcpt-1")).unwrap();
        let mut second = row("so-2", "rcpt-2");
        second.artifact_digest = "sha256:aaa2";
        second.signed_at_ms = 2_000;
        second.recorded_at_ms = 2_000;
        store.record_signoff(&second).unwrap();

        let records = store.signoffs_for(COMPANY, TRACKING).unwrap();
        let receipts: Vec<&str> = records.iter().map(|r| r.receipt_id.as_str()).collect();
        assert_eq!(receipts, vec!["rcpt-1", "rcpt-2"]);
        // 旧回执仍指向签署时那一版，不被新签署改写。
        assert_eq!(records[0].artifact_digest, "sha256:aaa");
        assert_eq!(records[1].artifact_digest, "sha256:aaa2");
    }

    /// 同一回执写第二次是重放/双写，不是数据库故障：稳定码要指向「查回执」。
    #[test]
    fn duplicate_receipt_is_a_rejection_not_a_sql_failure() {
        let store = open_store();
        store.record_signoff(&row("so-1", "rcpt-1")).unwrap();

        let err = store
            .record_signoff(&row("so-2", "rcpt-1"))
            .expect_err("同一回执不得写两次");
        assert_eq!(err.as_code(), Some("signoff-duplicate-receipt"));
        assert!(
            matches!(
                err,
                StoreError::Signoff(SignoffError::DuplicateReceipt { .. })
            ),
            "应报回执重复而不是 SQL 故障：{err}"
        );
        // 被拒的写入不留痕：仍只有最早那一条。
        assert_eq!(store.signoffs_for(COMPANY, TRACKING).unwrap().len(), 1);
    }

    /// 缺字段是调用方错误，带稳定码；不是「库里没有」。
    #[test]
    fn empty_field_is_rejected_with_a_code() {
        let store = open_store();
        let err = store
            .record_signoff(&row("so-1", "  "))
            .expect_err("空回执应被拒");
        assert_eq!(err.as_code(), Some("signoff-missing-field"));
        let mut no_signer = row("so-2", "rcpt-2");
        no_signer.signed_by = " ";
        let err = store
            .record_signoff(&no_signer)
            .expect_err("缺签署主体应被拒");
        assert_eq!(err.as_code(), Some("signoff-missing-field"));
        assert!(
            err.to_string().contains("signed_by"),
            "拒绝要指名缺哪一格，否则调用方只能一格一格试：{err}"
        );
    }

    /// 已写下的签署不得改写或删除：由数据库直接拒绝，不靠应用层约定。
    #[test]
    fn stored_signoff_cannot_be_rewritten_or_deleted() {
        let store = open_store();
        store.record_signoff(&row("so-1", "rcpt-1")).unwrap();

        let update = store.execute_batch_for_test(
            "UPDATE delivery_signoffs SET artifact_digest = 'sha256:bbb' WHERE signoff_id = 'so-1'",
        );
        assert!(update.is_err(), "改写已签署的记录必须被拒");
        let delete =
            store.execute_batch_for_test("DELETE FROM delivery_signoffs WHERE signoff_id = 'so-1'");
        assert!(delete.is_err(), "删除已签署的记录必须被拒");
        assert_eq!(
            store.signoffs_for(COMPANY, TRACKING).unwrap()[0].artifact_digest,
            "sha256:aaa"
        );
    }

    /// 读路径按公司隔离：别家公司的签署不会混进这一条跟踪项。
    #[test]
    fn signoffs_are_scoped_by_company() {
        let store = open_store();
        store.record_signoff(&row("so-1", "rcpt-1")).unwrap();
        assert!(
            store
                .signoffs_for("company-other", TRACKING)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .signoffs_for(COMPANY, "tracking-other")
                .unwrap()
                .is_empty()
        );
    }
}
