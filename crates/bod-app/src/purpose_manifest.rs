//! 随版本发布的数据用途清单（V1.6.1 切片 1 / PRIV-T1）。
//!
//! 权威：规范 v1.6.1 §二之六「数据取得与披露」、架构规格 v1.6.1 §4.9
//! 「用途清单、存储与发行」。每一行登记组件、触发条件、读取来源、字段、
//! 目的地、默认值、关闭入口、保留期限与验证方法九列；宿主、桌面壳、Web
//! 资源、更新器、诊断 SDK 与子进程分别归属。
//!
//! 本模块是**声明**，不是观测证据。清单存在不等于实际外联与之一致；
//! PRIV-T1 的出口必须用发布包级目的地观测交叉核对，不能只看本清单。

use std::fmt::Write as _;

/// 六归属：宿主、桌面壳、Web 资源、更新器、诊断 SDK、子进程。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Component {
    Host,
    DesktopShell,
    WebResources,
    Updater,
    DiagnosticSdk,
    Subprocess,
}

impl Component {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Host => "宿主",
            Self::DesktopShell => "桌面壳",
            Self::WebResources => "Web 资源",
            Self::Updater => "更新器",
            Self::DiagnosticSdk => "诊断 SDK",
            Self::Subprocess => "子进程",
        }
    }

    pub const fn all() -> &'static [Self] {
        &[
            Self::Host,
            Self::DesktopShell,
            Self::WebResources,
            Self::Updater,
            Self::DiagnosticSdk,
            Self::Subprocess,
        ]
    }
}

/// 用途清单一行，九列一一对应规格要求。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PurposeRow {
    pub component: Component,
    pub trigger: &'static str,
    pub source: &'static str,
    pub fields: &'static str,
    pub destination: &'static str,
    pub default: &'static str,
    pub off_switch: &'static str,
    pub retention: &'static str,
    pub verification: &'static str,
}

impl PurposeRow {
    /// 九列中任一列为空即视为声明不完整。
    pub fn is_complete(&self) -> bool {
        !self.trigger.is_empty()
            && !self.source.is_empty()
            && !self.fields.is_empty()
            && !self.destination.is_empty()
            && !self.default.is_empty()
            && !self.off_switch.is_empty()
            && !self.retention.is_empty()
            && !self.verification.is_empty()
    }
}

/// 随版本发布的用途清单。产品统计行默认关闭且关闭入口可查；业务审计与
/// 用户指定的远程宿主分别列示，二者不得混写。
pub const PURPOSES: &[PurposeRow] = &[
    PurposeRow {
        component: Component::Host,
        trigger: "交付命令写入、验收与回执核对",
        source: "本机 Company SQLite 库与获准制品引用",
        fields: "主体、决定、时间、受控引用",
        destination: "本机业务库（无外联）",
        default: "启用（业务必需）",
        off_switch: "不适用：关闭则无法交付",
        retention: "按 Company 保留策略与备份期限",
        verification: "审计账本行数与业务 Outbox 对照读数",
    },
    PurposeRow {
        component: Component::Host,
        trigger: "用户显式指定远程宿主地址",
        source: "用户在本机提交的项目资料",
        fields: "仅命令明确携带的字段",
        destination: "用户配置的宿主端点",
        default: "关闭（未配置端点）",
        off_switch: "清空宿主端点配置",
        retention: "不落本地长期副本，按远端策略",
        verification: "配置 explain 与外联目的地观测",
    },
    PurposeRow {
        component: Component::DesktopShell,
        trigger: "用户打开文件选择或保存制品",
        source: "用户本机目录与文件",
        fields: "路径与文件内容（按授权）",
        destination: "本机文件系统",
        default: "按需（用户触发）",
        off_switch: "不授予原生桥接权限",
        retention: "不缓存，退出清理受限缓存",
        verification: "原生桥接白名单与进程访问记录",
    },
    PurposeRow {
        component: Component::WebResources,
        trigger: "桌面壳加载本地 WebView 资源",
        source: "随发行包打包的本地资源",
        fields: "无用户资料字段",
        destination: "本机 WebView（self/ipc）",
        default: "启用（界面必需）",
        off_switch: "不适用：关闭则无界面",
        retention: "随包生命周期",
        verification: "CSP 与包内资源清单",
    },
    PurposeRow {
        component: Component::Updater,
        trigger: "当前发行版未启用自动更新",
        source: "无",
        fields: "无",
        destination: "无（不外联）",
        default: "关闭（未启用）",
        off_switch: "保持未启用",
        retention: "不适用",
        verification: "发布包无更新器依赖与外联目的地观测",
    },
    PurposeRow {
        component: Component::DiagnosticSdk,
        trigger: "用户显式请求诊断上传",
        source: "按允许字段提取的运行诊断",
        fields: "组件、结果、耗时（不含主体与凭据）",
        destination: "用户配置的诊断端点",
        default: "关闭（未配置端点）",
        off_switch: "清空诊断端点，不生成待发载荷",
        retention: "待发队列即时清理，不落长期副本",
        verification: "载荷预览与实际请求字段逐项对照",
    },
    PurposeRow {
        component: Component::DiagnosticSdk,
        trigger: "产品统计开关开启且事件被允许采集",
        source: "固定白名单字段（类别、组件、结果、耗时）",
        fields: "类别、组件、结果、耗时（无主体、无凭据）",
        destination: "用户配置的统计端点",
        default: "关闭（洁净安装默认关）",
        off_switch: "privacy.product_analytics_enabled = false",
        retention: "待发队列，关闭即清空",
        verification: "PRIV-T1：统计发送与补发计数均为零",
    },
    PurposeRow {
        component: Component::Subprocess,
        trigger: "已注册执行端描述符被显式拉起",
        source: "用户选定的执行端与工作区",
        fields: "任务上下文（按授权裁剪）",
        destination: "本机子进程（可达范围以描述符为准）",
        default: "按需（用户注册后）",
        off_switch: "不注册执行端描述符",
        retention: "会话内，退出清理",
        verification: "执行端描述符与进程访问记录",
    },
];

/// 清单验证失败的具体原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    EmptyColumn {
        component: &'static str,
        column: &'static str,
    },
    MissingComponent(Component),
    AnalyticsDefaultNotOff,
    AnalyticsOffSwitchMissing,
    AnalyticsCarriesIdentity,
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyColumn { component, column } => {
                write!(f, "用途清单 {component} 的 {column} 列为空")
            }
            Self::MissingComponent(c) => write!(f, "用途清单缺少归属 {}", c.as_str()),
            Self::AnalyticsDefaultNotOff => write!(f, "产品统计行默认值不是关闭"),
            Self::AnalyticsOffSwitchMissing => write!(f, "产品统计行缺少关闭入口"),
            Self::AnalyticsCarriesIdentity => {
                write!(f, "产品统计行包含主体或凭据字段，违反最小披露")
            }
        }
    }
}

impl std::error::Error for ManifestError {}

fn is_analytics_row(row: &PurposeRow) -> bool {
    row.fields.contains("统计") || row.trigger.contains("产品统计")
}

fn carries_identity(row: &PurposeRow) -> bool {
    let forbidden = [
        "主体", "凭据", "账号", "口令", "token", "password", "username",
    ];
    // "无主体、无凭据" 是显式否定，声明的是最小披露而不是携带身份。
    let negations = [
        "无主体",
        "无凭据",
        "不含主体",
        "不含凭据",
        "无账号",
        "无口令",
    ];
    let mut scan = row.fields;
    for negation in negations {
        while let Some(at) = scan.find(negation) {
            scan = &scan[at + negation.len()..];
        }
    }
    forbidden.iter().any(|needle| scan.contains(needle))
}

/// 校验清单自洽：九列完整、六归属齐全、产品统计默认关闭且不含身份字段。
pub fn validate() -> Result<(), Vec<ManifestError>> {
    let mut errors = Vec::new();

    for row in PURPOSES {
        for (column, value) in [
            ("触发条件", row.trigger),
            ("读取来源", row.source),
            ("字段", row.fields),
            ("目的地", row.destination),
            ("默认值", row.default),
            ("关闭入口", row.off_switch),
            ("保留期限", row.retention),
            ("验证方法", row.verification),
        ] {
            if value.is_empty() {
                errors.push(ManifestError::EmptyColumn {
                    component: row.component.as_str(),
                    column,
                });
            }
        }
        if is_analytics_row(row) {
            if !row.default.contains("关闭") {
                errors.push(ManifestError::AnalyticsDefaultNotOff);
            }
            if row.off_switch.is_empty() || row.off_switch == "不适用" {
                errors.push(ManifestError::AnalyticsOffSwitchMissing);
            }
            if carries_identity(row) {
                errors.push(ManifestError::AnalyticsCarriesIdentity);
            }
        }
    }

    for component in Component::all() {
        if !PURPOSES.iter().any(|row| row.component == *component) {
            errors.push(ManifestError::MissingComponent(*component));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// 渲染为可随版本发布的 Markdown 报告正文。
pub fn render_markdown() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# 用途清单（随版本发布）");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "> 本清单是声明，不是观测证据。PRIV-T1 须以发布包级外联目的地观测交叉核对。"
    );
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "| 组件 | 触发条件 | 读取来源 | 字段 | 目的地 | 默认值 | 关闭入口 | 保留期限 | 验证方法 |"
    );
    let _ = writeln!(out, "|---|---|---|---|---|---|---|---|---|");
    for row in PURPOSES {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            row.component.as_str(),
            row.trigger,
            row.source,
            row.fields,
            row.destination,
            row.default,
            row.off_switch,
            row.retention,
            row.verification,
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_has_nine_columns() {
        assert!(PURPOSES.iter().all(|row| row.is_complete()));
        assert!(validate().is_ok(), "{:?}", validate().err());
    }

    #[test]
    fn all_six_components_are_covered() {
        for component in Component::all() {
            assert!(
                PURPOSES.iter().any(|row| row.component == *component),
                "缺少归属 {}",
                component.as_str()
            );
        }
    }

    #[test]
    fn product_analytics_is_off_by_default_and_carries_no_identity() {
        let rows: Vec<_> = PURPOSES
            .iter()
            .filter(|row| is_analytics_row(row))
            .collect();
        assert!(!rows.is_empty(), "清单必须显式列产品统计行");
        for row in rows {
            assert!(row.default.contains("关闭"));
            assert!(!carries_identity(row));
            assert!(row.off_switch.contains("privacy.product_analytics_enabled"));
        }
    }

    #[test]
    fn analytics_off_switch_names_a_real_config_field() {
        // 关闭入口写错字段名，比没有关闭入口更糟：用户照着改会撞上 schema 拒绝，
        // 然后以为「这个开关本来就关不掉」。
        for row in PURPOSES.iter().filter(|row| is_analytics_row(row)) {
            let key = row
                .off_switch
                .split(|c: char| c.is_whitespace() || c == '=')
                .next()
                .unwrap_or_default();
            assert!(
                crate::config::FIELD_DOCS
                    .iter()
                    .any(|field| field.path == key),
                "关闭入口 {key:?} 不是真实配置字段"
            );
        }
    }

    #[test]
    fn config_contract_requires_a_valid_manifest() {
        let result = crate::config::validate_purpose_manifest();
        assert!(result.is_ok(), "{:?}", result);
    }

    #[test]
    fn rendered_manifest_contains_every_row() {
        let out = render_markdown();
        for row in PURPOSES {
            assert!(out.contains(row.trigger));
            assert!(out.contains(row.verification));
        }
        assert!(out.contains("不是观测证据"));
    }
}
