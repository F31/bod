//! 诊断上传前的载荷预览与请求准备（V1.6.1 切片 1 / 1.3）。
//!
//! 权威：客户端设计切片 1 · v0.6「设置里的数据与连接」、架构规格 v1.6.1 §4.9。
//! 上传前必须能逐项看到目的地、字段与可能包含的用户材料；业务审计单独解释；
//! 第三方黑盒的内部网络行为只标注观测边界，不冒充已观测。
//!
//! 三条硬约束：
//!
//! 1. **一份字段来源。** [`prepare_diagnostic_request`] 是唯一组装请求体的地方，
//!    [`build_preview`] 展示的键名取自同一组装结果。真正守住"不漂移"的是
//!    `preview_fields_equal_the_prepared_request_fields`：它把请求体的实际键集合与
//!    [`ALLOWED_FIELDS`] 和预览字段逐项比对；组装点新增字段却没同步会立刻失败。
//! 2. **只读预览。** 本模块只准备请求，不发送、不入统计队列、不改设置。
//!    当前发行版没有外发客户端；"零发送"仍需发布包级抓包才能宣称。
//! 3. **最小披露。** 请求体只含固定白名单字段；目的地去掉 userinfo / query /
//!    fragment；预览和说明里不出现主体、凭据、账号、路径或自由文本字段。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::PrivacyConfig;
use crate::store::analytics::AnalyticsEvent;

/// 允许出现在诊断请求体里的字段。JSON 键顺序由 serde_json 决定，契约只约束集合。
pub const ALLOWED_FIELDS: &[&str] = &["category", "component", "outcome", "duration_ms"];

/// 不允许出现在载荷、预览、辅助文本或通知中的字段类别。
///
/// 这份名单只用于自检：任何一处把无权字段写进预览文本，测试都会命中。
pub const FORBIDDEN_FIELDS: &[&str] = &[
    "主体",
    "凭据",
    "账号",
    "口令",
    "token",
    "password",
    "username",
    "文件路径",
    "启动参数",
];

const NO_USER_MATERIAL: &str = "无：白名单外字段不进入请求体";
const BUSINESS_AUDIT: &str =
    "业务审计是本机业务账本，记录决定与回执，不随诊断上传；本预览不展示其内容。";
const BLACK_BOX_BOUNDARY: &str = "第三方执行端与外部 Agent 的内部网络行为不在宿主观测范围内；本页只说明由 bod 主动发起且已配置目的地的请求。未取得发布包级抓包读数前，不宣称零外联。";
const PREVIEW_ONLY: &str = "预览只读：查看本页不会上传，也不会改动判定或设置。";

/// 准备好的请求：字段集合与将来真正外发时必须使用的请求体来自同一处。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedDiagnosticRequest {
    /// 展示与发送共用的目的地；只保留 scheme + 主机，不含 userinfo / query / fragment。
    pub destination: String,
    pub method: &'static str,
    /// 实际请求体（JSON 字符串）。发送方不得另造字段。
    pub body: String,
}

impl PreparedDiagnosticRequest {
    /// 预览展示用的键名，顺序同 [`ALLOWED_FIELDS`]。
    ///
    /// 它不解析 `body`；"与请求体一致"由
    /// `preview_fields_equal_the_prepared_request_fields` 守住，而不是由类型守住。
    pub fn field_names(&self) -> Vec<&'static str> {
        ALLOWED_FIELDS.to_vec()
    }
}

/// 清洗目的地：没有 http(s) scheme 就不当作可外发端点。
///
/// 不引入 URL 依赖，也不猜端口：端点里的 userinfo / query / fragment 可能带
/// 令牌，预览界面一律不显示。
pub fn destination_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let rest = if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        rest
    } else {
        return String::new();
    };
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim();
    let host = authority.rsplit('@').next().unwrap_or_default().trim();
    if host.is_empty() {
        String::new()
    } else {
        host.to_string()
    }
}

/// 按白名单组装请求体。当前没有调用方执行外发；这里只产出将来必须沿用的请求。
pub fn prepare_diagnostic_request(
    config: &PrivacyConfig,
    event: &AnalyticsEvent,
) -> PreparedDiagnosticRequest {
    let body = serde_json::json!({
        "category": event.category,
        "component": event.component,
        "outcome": event.outcome,
        "duration_ms": event.duration_ms,
    });
    PreparedDiagnosticRequest {
        destination: destination_label(&config.analytics_endpoint),
        method: "POST",
        body: body.to_string(),
    }
}

/// 设置页展示的预览。所有字段都是固定文案或白名单键名，没有用户数据回填。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticPreview {
    /// 已开启的产品统计；关闭时队列不入新事件。
    pub analytics_enabled: bool,
    /// 目的地展示值；空串表示未配置或不可外发。
    pub destination: String,
    /// 请求体字段键名，按 [`ALLOWED_FIELDS`] 顺序。
    pub fields: Vec<String>,
    /// 可能包含的用户材料：当前白名单下为空。
    pub possible_user_materials: String,
    /// 业务审计的单独解释。
    pub business_audit: String,
    /// 第三方黑盒外联的观测边界。
    pub black_box_boundary: String,
    /// 预览与外发的关系。
    pub outbound_state: String,
}

/// 构造预览。示例事件只用于让字段集合走一遍真实组装路径；其值不进入 DTO。
pub fn build_preview(config: &PrivacyConfig, event: &AnalyticsEvent) -> DiagnosticPreview {
    let prepared = prepare_diagnostic_request(config, event);
    let fields: Vec<String> = prepared
        .field_names()
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    DiagnosticPreview {
        analytics_enabled: config.product_analytics_enabled,
        destination: prepared.destination,
        fields,
        possible_user_materials: NO_USER_MATERIAL.to_string(),
        business_audit: BUSINESS_AUDIT.to_string(),
        black_box_boundary: BLACK_BOX_BOUNDARY.to_string(),
        outbound_state: PREVIEW_ONLY.to_string(),
    }
}

/// 预览文本里是否出现无权字段类别。用于 API 与前端的同一条自检口径。
pub fn forbidden_hits(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase();
    FORBIDDEN_FIELDS
        .iter()
        .copied()
        .filter(|needle| lower.contains(&needle.to_lowercase()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(enabled: bool, endpoint: &str) -> PrivacyConfig {
        PrivacyConfig {
            product_analytics_enabled: enabled,
            analytics_endpoint: endpoint.to_string(),
        }
    }

    fn event() -> AnalyticsEvent {
        AnalyticsEvent {
            category: "diagnostic",
            component: "host",
            outcome: "accepted",
            duration_ms: 12,
        }
    }

    #[test]
    fn preview_fields_equal_the_prepared_request_fields() {
        let cfg = config(true, "https://diag.example.test/collect?token=secret");
        let prepared = prepare_diagnostic_request(&cfg, &event());
        let preview = build_preview(&cfg, &event());
        let body: serde_json::Value =
            serde_json::from_str(&prepared.body).expect("请求体应是 JSON");
        let keys: Vec<&str> = body
            .as_object()
            .expect("请求体应是对象")
            .keys()
            .map(String::as_str)
            .collect();
        let mut sorted_keys = keys.clone();
        sorted_keys.sort_unstable();
        let mut allowed: Vec<&str> = ALLOWED_FIELDS.to_vec();
        allowed.sort_unstable();
        assert_eq!(sorted_keys, allowed, "请求体只含白名单字段");
        let mut shown = preview.fields.clone();
        shown.sort();
        assert_eq!(shown, allowed, "预览字段集合与请求体一致");
        assert_eq!(preview.fields, prepared.field_names());
    }

    #[test]
    fn destination_drops_userinfo_query_and_fragment() {
        assert_eq!(
            destination_label("https://user:pw@diag.example.test:8443/collect?token=secret#frag"),
            "diag.example.test:8443"
        );
        assert_eq!(destination_label("ftp://diag.example.test"), "");
        assert_eq!(destination_label(""), "");
        let cfg = config(true, "http://user:pw@diag.example.test/collect?k=v");
        let preview = build_preview(&cfg, &event());
        assert_eq!(preview.destination, "diag.example.test");
    }

    #[test]
    fn preview_and_request_text_carry_no_forbidden_fields() {
        let cfg = config(true, "https://diag.example.test/collect?token=secret");
        let preview = build_preview(&cfg, &event());
        let serialized = serde_json::to_string(&preview).expect("预览应可序列化");
        let prepared = prepare_diagnostic_request(&cfg, &event());
        assert!(
            forbidden_hits(&serialized).is_empty(),
            "接口响应泄露无权字段: {:?}",
            forbidden_hits(&serialized)
        );
        assert!(
            forbidden_hits(&prepared.body).is_empty(),
            "请求体泄露无权字段: {:?}",
            forbidden_hits(&prepared.body)
        );
        assert!(
            forbidden_hits(&prepared.destination).is_empty(),
            "目的地泄露无权字段"
        );
    }

    #[test]
    fn clean_install_has_no_destination_and_stays_preview_only() {
        let preview = build_preview(&config(false, ""), &event());
        assert!(!preview.analytics_enabled);
        assert_eq!(preview.destination, "");
        assert!(
            preview.outbound_state.contains("不会上传"),
            "只看预览不应产生外发"
        );
        assert!(preview.possible_user_materials.starts_with("无"));
    }
}
