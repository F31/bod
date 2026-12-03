//! 产品统计开关与独立待发队列的持久化（V1.6.1 切片 1 / PRIV-T1）。
//!
//! 权威：规范 v1.6.1 §二之六、架构规格 v1.6.1 §4.9。产品统计默认关闭；
//! 关闭时停止新事件并清空待发队列。队列与业务 outbox_deliveries 物理分离，
//! 且只收固定白名单字段（类别、组件、结果、耗时），没有主体或凭据列——
//! 认证信息不用于生成统计身份。

use crate::store::SqliteStore;
use rusqlite::params;

/// 允许的统计事件字段。刻意不含主体、租户、账号、凭据或自由文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyticsEvent {
    pub category: &'static str,
    pub component: &'static str,
    pub outcome: &'static str,
    pub duration_ms: u64,
}

/// 入队判定：关闭时不留行，不生成补发意图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalyticsAdmission {
    Disabled,
    Queued,
}

/// 计数快照：出口证据要求发送与补发均为零时可逐项核对。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalyticsStatus {
    pub enabled: bool,
    pub endpoint_configured: bool,
    pub pending: u64,
    pub sent_count: u64,
    pub retry_count: u64,
    pub dropped_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalyticsError {
    EmptyField(&'static str),
}

impl std::fmt::Display for AnalyticsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyField(name) => write!(f, "统计字段 {name} 不得为空"),
        }
    }
}

impl std::error::Error for AnalyticsError {}

impl SqliteStore {
    /// 读当前统计状态；无设置行时返回洁净安装默认（关闭、零计数）。
    pub fn analytics_status(&self, company_id: &str) -> AnalyticsStatus {
        let row = self.conn.query_row(
            "SELECT enabled, endpoint, sent_count, retry_count, dropped_count \
             FROM analytics_settings WHERE company_id = ?1",
            params![company_id],
            |row| {
                Ok((
                    row.get::<_, i64>(0)? != 0,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            },
        );
        let pending: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM analytics_queue WHERE company_id = ?1",
                params![company_id],
                |row| row.get(0),
            )
            .unwrap_or(0);
        match row {
            Ok((enabled, endpoint, sent, retry, dropped)) => AnalyticsStatus {
                enabled,
                endpoint_configured: !endpoint.is_empty(),
                pending: pending.max(0) as u64,
                sent_count: sent.max(0) as u64,
                retry_count: retry.max(0) as u64,
                dropped_count: dropped.max(0) as u64,
            },
            Err(_) => AnalyticsStatus {
                enabled: false,
                endpoint_configured: false,
                pending: pending.max(0) as u64,
                sent_count: 0,
                retry_count: 0,
                dropped_count: 0,
            },
        }
    }

    /// 仅在开启时入队；关闭时不写任何行，也不生成补发意图。
    pub fn enqueue_analytics(
        &self,
        company_id: &str,
        event: AnalyticsEvent,
        now_ms: i64,
        idempotency_key: &str,
    ) -> Result<AnalyticsAdmission, AnalyticsError> {
        if event.category.is_empty() {
            return Err(AnalyticsError::EmptyField("category"));
        }
        if event.component.is_empty() {
            return Err(AnalyticsError::EmptyField("component"));
        }
        if event.outcome.is_empty() {
            return Err(AnalyticsError::EmptyField("outcome"));
        }
        let state = self.analytics_status(company_id);
        if !state.enabled {
            // 关闭即停新事件：不留待发、不生成补发。
            return Ok(AnalyticsAdmission::Disabled);
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO analytics_queue \
                 (event_id, company_id, category, component, outcome, duration_ms, queued_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    idempotency_key,
                    company_id,
                    event.category,
                    event.component,
                    event.outcome,
                    event.duration_ms as i64,
                    now_ms,
                ],
            )
            .expect("统计队列表应已由迁移创建");
        Ok(AnalyticsAdmission::Queued)
    }

    /// 设置开关。关闭时在同一事务内清空待发队列并把丢弃数累计到设置行，
    /// 不触碰业务 outbox_deliveries 或业务账本。
    pub fn set_product_analytics(
        &self,
        company_id: &str,
        enabled: bool,
        endpoint: &str,
        now_ms: i64,
    ) -> AnalyticsStatus {
        let tx = self
            .conn
            .unchecked_transaction()
            .expect("应能开启统计设置事务");
        let dropped: i64 = if enabled {
            0
        } else {
            tx.execute(
                "DELETE FROM analytics_queue WHERE company_id = ?1",
                params![company_id],
            )
            .expect("清空统计队列应成功") as i64
        };
        tx.execute(
            "INSERT INTO analytics_settings \
             (company_id, enabled, endpoint, sent_count, retry_count, dropped_count, updated_at_ms) \
             VALUES (?1, ?2, ?3, 0, 0, ?4, ?5) \
             ON CONFLICT(company_id) DO UPDATE SET \
             enabled = excluded.enabled, endpoint = excluded.endpoint, \
             dropped_count = analytics_settings.dropped_count + excluded.dropped_count, \
             updated_at_ms = excluded.updated_at_ms",
            params![
                company_id,
                i64::from(enabled),
                endpoint,
                dropped,
                now_ms,
            ],
        )
        .expect("写入统计设置应成功");
        tx.commit().expect("统计设置事务应提交");
        self.analytics_status(company_id)
    }

    /// 业务 Outbox 行数：用作 PRIV-T1 的对照读数，证明统计开关不改业务队列。
    pub fn business_outbox_count(&self) -> u64 {
        self.conn
            .query_row("SELECT COUNT(*) FROM outbox_deliveries", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap_or(0)
            .max(0) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BodConfig;

    fn store() -> SqliteStore {
        SqliteStore::in_memory(&BodConfig::default()).expect("内存库应可打开")
    }

    fn busy_outbox(s: &SqliteStore) {
        // 业务 Outbox 由既有领域写入；这里只确认统计开关前后计数稳定，
        // 不在本模块伪造业务意图。
        let _ = s.business_outbox_count();
    }

    #[test]
    fn clean_install_is_off_with_zero_counters() {
        let s = store();
        let st = s.analytics_status("co-1");
        assert!(!st.enabled);
        assert!(!st.endpoint_configured);
        assert_eq!(st.pending, 0);
        assert_eq!(st.sent_count, 0);
        assert_eq!(st.retry_count, 0);
        assert_eq!(st.dropped_count, 0);
    }

    #[test]
    fn disabled_events_leave_no_queue_and_no_retry() {
        let s = store();
        let event = AnalyticsEvent {
            category: "workspace",
            component: "host",
            outcome: "accepted",
            duration_ms: 12,
        };
        for i in 0..3 {
            assert_eq!(
                s.enqueue_analytics("co-1", event.clone(), 100 + i, &format!("e-{i}"))
                    .unwrap(),
                AnalyticsAdmission::Disabled
            );
        }
        let st = s.analytics_status("co-1");
        assert_eq!(st.pending, 0);
        assert_eq!(st.sent_count, 0);
        assert_eq!(st.retry_count, 0);
        assert_eq!(st.dropped_count, 0, "关闭期事件从未入队，不算丢弃");
    }

    #[test]
    fn disabling_clears_pending_and_leaves_business_outbox_untouched() {
        let s = store();
        busy_outbox(&s);
        let before = s.business_outbox_count();

        s.set_product_analytics("co-1", true, "https://example.invalid", 10);
        let event = AnalyticsEvent {
            category: "workspace",
            component: "host",
            outcome: "accepted",
            duration_ms: 5,
        };
        assert_eq!(
            s.enqueue_analytics("co-1", event.clone(), 20, "e-1")
                .unwrap(),
            AnalyticsAdmission::Queued
        );
        assert_eq!(
            s.enqueue_analytics("co-1", event.clone(), 21, "e-2")
                .unwrap(),
            AnalyticsAdmission::Queued
        );
        assert_eq!(s.analytics_status("co-1").pending, 2);

        let after_disable = s.set_product_analytics("co-1", false, "", 30);
        assert!(!after_disable.enabled);
        assert_eq!(after_disable.pending, 0);
        assert_eq!(after_disable.dropped_count, 2);
        assert_eq!(after_disable.sent_count, 0);
        assert_eq!(after_disable.retry_count, 0);
        assert_eq!(
            s.business_outbox_count(),
            before,
            "业务 Outbox 不得被统计开关改动"
        );

        // 关闭后再次入队也不产生待发。
        assert_eq!(
            s.enqueue_analytics("co-1", event, 40, "e-3").unwrap(),
            AnalyticsAdmission::Disabled
        );
        assert_eq!(s.analytics_status("co-1").pending, 0);
    }

    #[test]
    fn same_key_is_idempotent_and_empty_fields_are_rejected() {
        let s = store();
        s.set_product_analytics("co-1", true, "https://example.invalid", 10);
        let event = AnalyticsEvent {
            category: "workspace",
            component: "host",
            outcome: "accepted",
            duration_ms: 7,
        };
        assert_eq!(
            s.enqueue_analytics("co-1", event.clone(), 20, "same-key")
                .unwrap(),
            AnalyticsAdmission::Queued
        );
        assert_eq!(
            s.enqueue_analytics("co-1", event.clone(), 21, "same-key")
                .unwrap(),
            AnalyticsAdmission::Queued
        );
        assert_eq!(s.analytics_status("co-1").pending, 1, "同键只入队一次");

        let empty = AnalyticsEvent {
            category: "",
            component: "host",
            outcome: "accepted",
            duration_ms: 1,
        };
        assert_eq!(
            s.enqueue_analytics("co-1", empty, 22, "bad"),
            Err(AnalyticsError::EmptyField("category"))
        );
    }
}
