//! bod 宿主 CLI：P0 D0 阶段提供最小 headless 启动与配置 schema/explain 入口。
//! HTTP 控制面与真实宿主启动在后续切片接入；当前不启动服务、不写运行时数据。

use bod_app::adapter_conformance::{CaseStatus, enablement, run_fake_suite, run_live_suite};
use bod_app::capability_dispatch::{Candidate, RequiredGuarantees, select};
use bod_app::config::{BodConfig, FIELD_DOCS};
use bod_app::conformance_report::SectionedReport;
use bod_app::domain::execution::CapabilitySlot;
use bod_app::fake_executor::{FakeExecutor, FakeScenario};
use bod_app::handoff_package::HandoffLevel;
use bod_app::handoff_sample::{
    self, DurableSampleConfig, HumanTime, LocalSampleConfig, SampleReport, run_sample,
};
use bod_app::invocation::StartTransport;
use bod_app::local_process::{default_adapter, descriptor_json};
use bod_app::release_acceptance::{ReleaseAcceptance, ReleaseEvidence};
use bod_app::{explain, load_from_str, schema_text};
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

mod channel_commands;
mod repository_commands;
mod smoke;

const USAGE: &str = "\
用法:
  bod repository register --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> [--json]
  bod repository revoke --db <库> --company <公司> --project <项目> --repository-id <ID> [--json]
  bod channel register --db <库> --company <公司> --project <项目> --channel-id <ID> --path <目的地目录> [--json]
  bod channel revoke --db <库> --company <公司> --project <项目> --channel-id <ID> [--json]
  bod repository enqueue --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --target-ref <ref> --candidate <commit> --base-target <commit> --claims <JSON文件> [--json]
  bod repository record-plan --db <库> --company <公司> --project <项目> --repository-id <ID> --file <JSON文件> [--json]
  bod repository enqueue-plan --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --target-ref <ref> --base-target <commit> --plan <修订> --package <工作包> --candidate-revision <修订> [--json]
  bod repository claim --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <版本> --target-head <调用方观察commit> [--json]
  bod repository inspect --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository tree-check --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository host-check --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> --checks <JSON文件> [--timeout-ms <毫秒>] [--json]
  bod repository record-verification --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> --checks <JSON文件> [--timeout-ms <毫秒>] [--json]
  bod repository record-acceptance --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository redeem --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository update-ref --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository accept --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository consume --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository rebuild --db <库> --company <公司> --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --new-request <新请求> [--json]
  bod repository retire-unbound --db <库> --company <公司> --project <项目> --repository-id <ID> --request <ID> --version <当前版本> --reason <原因> [--json]
  bod                              显示 headless 骨架信息
  bod config schema                列出配置字段、类型与默认值
  bod config explain               解释内置默认值、来源与语义
  bod config explain --file <p>    解释指定 TOML 文件的生效值与来源
  bod config validate --file <p>   仅校验配置文件是否符合 schema
  bod adapter describe             输出本机真实适配器的描述符 JSON
  bod adapter probe                分项探测本机执行端（不调用模型、不付费）
  bod adapter capabilities         列出本机适配器逐项能力声明与有效期
  bod adapter capabilities --need l3  按 L1/L2/L3 的保证需求过滤候选并显示限制
  bod adapter conformance          运行 Fake + 本机真实适配器的 conformance 报告
  bod adapter release-check        发布验收：五项检查 + 日志脱敏 + 能力缺失三处一致
  bod adapter release-check --logs <p>  扫描该日志文件里的凭据值（命中即该项不通过）
  bod adapter release-check --need l3   同时比对探测/准入/界面三处的缺失能力
  bod adapter release-check --json      同上，输出机器可读结果
  bod conformance                  分项报告：按版本/协议/平台/能力/日期逐项列出，不出整体通过标记
  bod conformance --fake-only      只跑 Fake Executor 的分项报告
  bod conformance --json           同上，输出机器可读结果（多适配器时为 reports 数组）
  bod handoff sample               在真实运行配置上跑 L2 接续样本，给出双运行时证据结论
  bod handoff sample --level l1    只要求 L1（不验重启后重放）
  bod handoff sample --root <dir>  指定样本工作目录（默认系统临时目录下带时间戳的子目录）
  bod handoff sample --drill <dir> 引用真实演练记录里的人工耗时（唯一算 4.4 证据的来源）
  bod handoff sample --human-minutes 2.5  口述值：写进报告但标注未附演练记录，不算 4.4 证据
  bod handoff sample --json        同上，输出机器可读结果
  bod handoff drill start --root <d> --operator <名> --task <类别>   开始一次真实演练计时
  bod handoff drill mark --root <d> --step <档位> [--note <文本>]   打一个档位（时间戳由系统写）
  bod handoff drill finish --root <d>   封存：由 last_action→handoff_done 算出接管就绪耗时
  bod handoff drill show --root <d>     查看时间线与读数（--json 输出机器可读）
  bod handoff drill arm --root <d> --arm manual|bod --ready-seconds <s> --interruptions <n> \
      --duplicate-runs <n> --manual-minutes <m>   记录 5.2 对照实验的一侧读数
  bod smoke                        跑通指派→执行→候选登记→重启找回的最小冒烟
  bod smoke --json                 同上，输出机器可读结果
  bod fault-matrix                 执行 P0 五个核心故障场景并输出实测报告
  bod fault-matrix --json          同上，输出机器可读结果
  bod perf                         实测空闲负担与 §38.2 性能预算可测项
  bod verify-index                 输出 I/G 验证索引与 G-50 结论
  bod observe --db <path>          读现有表算 §9 观测读数（算不出的项单列，不填 0）
  bod observe --db <path> --company <id>   指定公司（默认 company-default）
  bod observe --db <path> --json   同上，输出机器可读结果
  bod coordination gaps --db <path> --package <工作包>   列该包还开着的缺口（只读），
      每条给出可直接粘贴的 --gap；改组必须挂在一条真实缺口上（组级代次行的复合外键）
  bod coordination resume --db <path> --project <项目>   从持久记录装配接续视图（只读），
      列出当前代次、工作包、开放缺口与结果未知的外部动作；不写库、不派发
  bod coordination regroup --db <path> --package <工作包> --revision <当前修订>
      --next-revision <新修订>   跑一次协调运行：装配 → 研判 → 规划 → 提交（写命令）
      退出码 0 表示「运行跑完并留下了记录」，**不表示改组成功**：看「结论」与 commit_outcome
      --evidence-revision <n>   本次依据的证据修订；不得低于触发缺口的 last_seen_revision
      --budget <范围类>:<范围>:<维度>[:<币种>]   预算维度由调用方给，命令不替你挑（§11.1）
      --trigger <研判侧来源>     十种「为什么现在要研判」之一
      --run-trigger <运行来源>   五种「这次运行谁发起」之一；与 --trigger 不互相映射
      --gap <主体类>:<主体>:<规则修订>:<触发来源>:<窗口>   五段；用 gaps 子命令拿写法
      --in-flight-runs <n>   必填（可给 0）：在途 Run 决定释放与拆包能不能做，
      而库里没有这件事的单一权威口径，所以不默认成 0
      --expected-generation <n>   你**规划时看到的**组织代次（可选）。给了就把它当 CAS 值
      与库层当前代次比，不等即拒（`STALE_GENERATION`，运行记录记 rejected）。
      不传则取本次装配的快照——那是「刚刚读到的」，不是「你做判断时看到的」；
      要表达「我按第 1 代规划，期间别人改组了」，必须显式给这个参数。
      它只增加拒绝：声明值大于当前值同样被拒，不构成放行路径
      --reinforcement-package <新工作包>   容量不足时拆分出来的新包
      --revoke-grant <授权 ID>   可重复；释放时一并撤销的临时授权
      --allow-release   无人可接时允许放弃该包（默认不允许：失权不能悄悄变成放弃交付）
      --json   机器可读（branch / wiring / decision / commit_outcome / 前后代次 / 候选四类事实）
  bod tier decide --db <path> --issue <工作包> --window <观察窗口>
      [--required G0..G3]   判一次计算档位，并把结论写进 work_package_tiers（写命令）
      主体按本机账户认（USERNAME / USER / LOGNAME），**不提供 --as**：能改写主体
      就等于把审计归属交给调用方
      三列一起写：compute_tier / autonomy_level / risk_class；审计动作 change-compute-tier
      依据必须含触发事实与观察窗口，缺任一项**写入前拒绝**（§4.1）
      --required <G0..G3>   任务事实要求的最低档位；**不给就是「判不了」**，不当成 G0
      --current / --ceiling   已记录档位 / 配置上限（上限只能压，不能抬）
      --trigger <事实名>     可重复：该触发事实成立（13 个名字见下）
      --missing <事实名>     可重复：查过但没有这条记录
      --unknown <事实名>     可重复：记录在但不足以判定
      事实名：deterministic-input / evidence-valid / required-checks-available /
      counter-evidence / evidence-gap / incumbent-eligible / capability-missing /
      authorization-missing / handover-requested / check-value-declining /
      window-exhausted / budget-exhausted / rounds-exhausted；三个开关都没提到的事实
      按「没观察到」处理（只会让结论更保守）
      --autonomy <L1..L3> --risk <low|medium|high>   另两轴：只记录，不参与档位推理
      --policy <策略版本>     默认 policy-r1；与 --window 一起构成 StopOrEscalate 的去重键
      --resume-condition / --resume-owner   待决（stop-or-escalate）时必须成对给
      --dry-run   只判定不写库
      退出码 0 表示「判定跑完了」；是否写了库看输出里的「写入」一行
  bod tracking --db <path>         列交付跟踪项与目标数（只读；结论不在列表里给）
  bod tracking --db <path> --id <跟踪项>   看单个跟踪项的逐目标结论、证据与缺口
  bod tracking --db <path> --json [--id <跟踪项>]   机器可读；带 --id 时与 GET 的响应体同形
  bod tracking evidence --db <path> --id <跟踪项> --target <目标>
     看单个客户目标的三证（验收 / 送达 / 部署）并列，各自带来源表与不可得原因；
     只读。三证不可互推：某一组在，不等于另一组成立，也不等于已覆盖。
  bod tracking versions --db <path> --id <跟踪项> --target <目标>
     看该目标验收过哪版 / 分发过哪版 / 生效哪版；各带不可得原因。只读，不算覆盖结论。
     分发指制品分发意图，不是发送草稿。
  bod tracking import --db <path> --key <幂等键> --project <项目> --locator <定位>
      登记一个外部来源并挂到跟踪项上（写命令：会建库、跑迁移）
      --connection <id> / --object-type <类型> / --provider-object-id <稳定 ID>  连接器来源的身份
      --title <标题> / --requirement <用户要求> / --owner <负责人>   缺省：标题取定位、负责人取导入者
      --correlation <id> / --decided-at <RFC3339>   审计用；缺省取本进程与当前时刻
      --json   机器可读；与重复执行时的重放结果同形
  bod tracking import-git --db <path> --key <幂等键> --project <项目> --connection <已登记仓库> --path <仓库> --ref <引用>
      从已登记的本地 Git 仓库导入一次真实提交（写命令）。引用是定位，身份是读到的完整对象 ID。
      不接受 --commit / --digest / --object-type / --provider-object-id：那些必须由 Git 读出。
      导入前与入库事务内复核项目成员、连接撤销和目录身份。不外发。
      --title / --requirement / --owner / --correlation / --decided-at / --json  同 import
  bod tracking link --db <path> --id <跟踪项> --key <幂等键> --expected-version <版本>
      追加一条关联（写命令）：--source <来源 ID> 或 --work-package <工作包修订>，二选一
      --expected-version 取自 `bod tracking --id <跟踪项> --json` 的 version；
      版本不一致会拒绝（带当前版本），重读后带上新版本重试即可
      --target <客户>:<环境>[:<部署单元>]   可重复；已有目标按身份命中，缺的才新建
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（含 link_id、appended、version、created_targets）
  bod tracking observe --id <跟踪项> --key <幂等键> [--descriptor <描述文件>]
      登记一条观察（写命令）：经本机宿主落库，不再自己打开数据库；
      没有宿主时回 BOD_HOST_UNAVAILABLE，不会退化成直连
      --target <客户>:<环境>[:<部署单元>] 恰好一个
      --kind deployment|rollback|manual-evidence   必填：部署与回滚是两件不同的事实
      --observed-at <RFC3339>   必填，业务时间（来源时间）；不默认取现在——晚到补录不能记成今天
      --source-kind connector|manual|internal   缺省：人工补证=manual，部署/回滚=connector
      --source-revision <来源修订>   声称 connector 时必填，否则「连接器观察」只是自报
      --source-ref <定位> / --revision <部署修订> / --digest <摘要> / --artifact-revision <制品修订>
      --note <备注>   人工补证的授权范围与复验依据（空备注由写入原语拒绝）
      --delegation <委任 ID>   持续观察才给；到期/撤权/目标不符会拒绝，一次性补证不用给
      本命令不写 authorized：授权范围由 §34.12 判定，未实现前一律 0
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读
  bod tracking draft --db <path> --id <跟踪项> --key <幂等键> --purpose <用途>
      装配草稿（写命令）：--target <客户>:<环境>[:<部署单元>] 恰好一个
      --recipient <收件人>   至少一个，可重复；--reference / --gap 可重复
      --text <正文>   缺省用规则摘要装配（无模型路径）；不外发——发送是 send 的事
      证据修订与缺口由当前事实派生，不接受命令行自报
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（draft_id、evidence_revision、summary 等）
  bod tracking send --db <path> --id <跟踪项> --draft <草稿 ID> --key <幂等键>
      提交发送意图：--text-revision <已审修订> --evidence-revision <已审证据修订>
      --target-channel <渠道标识>   只登记意图，不调用渠道；送达状态恒为 unknown
      需要发布操作人授权（Release），项目成员身份不够
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（send_intent_id、registered、delivery_status）
  bod tracking send-check --db <path> --intent <发送意图>
      出站前重验点：授权/证据/目标/账号任一变化即转待重审；放行也不代表已外发
      --json   机器可读（ready、note）
  bod tracking upload --db <path> --intent <发送意图> --project <项目> --connection <已登记渠道> --path <目的地>
      把已审草稿正文写入已登记的本地目录（写命令）。受理是 send，本命令才外调。
      外调前复核发布授权、证据与目录身份。回执按内容 SHA-256 持久化。结果未知不得重发。
      不接受 --digest / --as：摘要由写出后读回，主体由本机账户确定。
      --json   机器可读（send_intent_id、content_sha256、outbound_calls、replayed）
  bod tracking send-reconcile --db <path> --intent <发送意图>
      --result unknown|not-dispatched   回包丢失先对账；不重发、不记失败、不写送达
      --json   机器可读（result、intent_status、delivery_status）
  bod tracking dispatch --db <path> --id <跟踪项> --target <目标 ID>
      --project <项目> --artifact-revision <已接受制品版本>
      --verdict <当前判定> --verdict-evidence <判定依据的证据修订>
      --channel deploy --dest-environment <环境> --dest-identity <部署身份>
      受理分发意图：六项任一缺失即拒，不留下可外调意图，不调用渠道
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（dispatch_id、replayed、delivery_status）
  bod tracking dispatch-check --db <path> --dispatch <分发意图>
      出站前按原绑定重验：通道策略或判定失效即转待复核；放行也不代表已外发
      --json   机器可读（ready、status、note）
  bod tracking deploy-correct --db <path> --dispatch <原分发意图>
      --revision <获准修订> --grant <部署授予> [--approval <逐次批准>] --key <幂等键>
      部署纠正（MP-T6）：新动作，关联原分发行，独立授权，不改写原行、不外发
      目标与目的地由原动作决定，不接受调用方另填；原动作结果未知则拒并要求先对账
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（correction_id、replayed、original_dispatch_id）
  bod tracking correct --db <path> --id <跟踪项> --key <幂等键>
      追加更正对象：--previous <发送意图> --operation withdraw|supersede --reason <原因>
      --target <客户>:<环境>[:<部署单元>]   至少一个受影响目标，可重复
      --replacement <草稿 ID>   supersede 必填、withdraw 不接受
      --downstream <坐标>   已知下游，可重复；只生成待通知行，不宣称已投递
      --downstream-open   还有列不出来的下游；覆盖范围由系统判定，调用方无 coverage 参数
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（correction_id、coverage、downstream_count）
  bod tracking delegate --db <path> --id <跟踪项> --key <幂等键>
      登记持续观察委任：--target <客户>:<环境>[:<部署单元>] 恰好一个
      --principal <主体>   被委任的主体；与执行指派分开记录
      --expires-at <RFC3339> / --frequency-secs <秒> / --budget <条数>   必填，六要素之三
      --allowed-action <动作> / --stop-condition <条件>   可重复，各至少一条
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（delegation_id、target_id、state）
  bod tracking delegate-revoke --db <path> --delegation <委任 ID> --key <幂等键>
      --reason <原因>   必填；原委任不改写，撤权另起追加事件
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（delegation_id、revoked、revoked_at）
  bod sources --db <path>          列已确认的来源身份与修订条数（只读；候选不计入）
  bod sources --db <path> --project <id>   只看某个项目的来源
  bod sources --db <path> --candidates     附上来源候选（pending 在前，未确认的不能支撑结论）
  bod sources --db <path> --json   同上，输出机器可读结果
  bod serve                        启动本地控制面并写出连接描述（受保护握手）
  bod serve --listen <addr>        指定监听地址（默认取 server.listen，可为 127.0.0.1:0）
  bod serve --descriptor <path>    指定连接描述路径（默认 $BOD_HOME/host.endpoint.json）
  bod serve --db <path>            可写挂载既有业务库并取写锁；同一库第二份写 serve 被拒
  bod serve --db <path> --readonly 只读挂载既有库：不取写锁、不改 epoch，可与写宿主并存；产品写入被拒
  bod serve --company <id>         产品接口使用的公司（默认 company-default）
  bod serve --json                 就绪后输出机器可读的一行（不含任何令牌）
  bod --help                       显示本帮助
";

/// 实测环境必须如实记录：OS/架构 + 实际 rustc 版本；取不到就写 unknown，不猜。
fn environment_note() -> String {
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    format!(
        "{} / {} / {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        rustc
    )
}

/// commit 从现有构建信息读取；取不到时写明 unknown，不伪造短哈希。
fn commit_note() -> String {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output();
    match output {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        _ => "unknown".to_string(),
    }
}

fn report_json(report: &bod_app::fault_matrix::FaultMatrixReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(
        out,
        "  \"environment\": {},",
        json_string(&report.environment)
    );
    let _ = writeln!(out, "  \"commit\": {},", json_string(&report.commit));
    let _ = writeln!(out, "  \"passed\": {},", report.passed_count());
    let _ = writeln!(out, "  \"total\": {},", report.scenarios.len());
    let _ = writeln!(out, "  \"all_passed\": {},", report.all_passed());
    let _ = writeln!(out, "  \"scenarios\": [");
    for (index, scenario) in report.scenarios.iter().enumerate() {
        let comma = if index + 1 == report.scenarios.len() {
            ""
        } else {
            ","
        };
        let _ = writeln!(out, "    {{");
        let _ = writeln!(out, "      \"name\": {},", json_string(scenario.name));
        let _ = writeln!(out, "      \"fault\": {},", json_string(scenario.fault));
        let _ = writeln!(
            out,
            "      \"requirement\": {},",
            json_string(scenario.requirement)
        );
        let _ = writeln!(out, "      \"passed\": {},", scenario.passed);
        let _ = writeln!(out, "      \"facts\": {},", json_array(&scenario.facts));
        let _ = writeln!(
            out,
            "      \"assertions\": {},",
            json_array(&scenario.assertions)
        );
        let _ = writeln!(
            out,
            "      \"next_step\": {}",
            json_string(&scenario.next_step)
        );
        let _ = writeln!(out, "    }}{comma}");
    }
    let _ = writeln!(out, "  ]");
    out.push('}');
    out
}

/// JSON 字符串字面量只有一份实现（CR-001），见 `bod_app::json_text`。
fn json_string(value: &str) -> String {
    bod_app::json_text::json_string(value)
}

fn json_array(values: &[String]) -> String {
    let items: Vec<String> = values.iter().map(|item| json_string(item)).collect();
    format!("[{}]", items.join(", "))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

fn adapter_or_err() -> Result<bod_app::local_process::LocalProcessAdapter, String> {
    default_adapter(now_ms()).ok_or_else(|| {
        "未找到本机可用运行时（尝试 python3 / python / node）；未就绪时不假装可用".to_string()
    })
}

fn read_config_file(path: &str) -> Result<String, String> {
    fs::read_to_string(path).map_err(|err| format!("无法读取配置文件 {path}: {err}"))
}

fn run(args: &[String]) -> Result<String, String> {
    if args.first().map(String::as_str) == Some("serve") {
        return serve(&args[1..]);
    }
    match args {
        [] => Ok(format!(
            "bod {} (headless skeleton)\n配置入口: bod config explain | bod config schema\n",
            env!("CARGO_PKG_VERSION")
        )),
        [arg] if arg == "--help" || arg == "help" => Ok(USAGE.to_string()),
        [cmd, sub] if cmd == "config" && sub == "schema" => Ok(schema_text()),
        [cmd, sub] if cmd == "config" && sub == "explain" => {
            Ok(explain(&BodConfig::default(), &BTreeSet::new()))
        }
        [cmd, sub, flag, path]
            if cmd == "config" && (sub == "explain" || sub == "validate") && flag == "--file" =>
        {
            let text = read_config_file(path)?;
            let loaded = load_from_str(&text).map_err(|err| err.to_string())?;
            if sub == "explain" {
                Ok(explain(&loaded.config, &loaded.overridden))
            } else {
                Ok(format!(
                    "OK: {} 个字段通过 schema 校验，文件覆盖 {} 个字段。\n",
                    FIELD_DOCS.len(),
                    loaded.overridden.len()
                ))
            }
        }
        [cmd] if cmd == "smoke" => {
            let report = smoke::run()?;
            let mut out = String::new();
            let _ = writeln!(out, "冒烟结果: {}", report.result);
            let _ = writeln!(out, "  工作目录: {}", report.work_dir);
            let _ = writeln!(
                out,
                "  Issue {} → invocation {} → execution {}",
                report.issue, report.invocation, report.execution_id
            );
            let _ = writeln!(
                out,
                "  候选修订 {} 验收状态 {}（accepted={}）",
                report.candidate_revision, report.verification_state, report.accepted
            );
            let _ = writeln!(
                out,
                "  重启找回: {}，只读派发次数: {}，资源版本 {} → {}",
                report.restart_recovered,
                report.read_only_dispatches,
                report.resource_version_before,
                report.resource_version_after
            );
            for note in &report.notes {
                let _ = writeln!(out, "  - {note}");
            }
            Ok(out)
        }
        [cmd, flag] if cmd == "smoke" && flag == "--json" => {
            let report = smoke::run()?;
            Ok(format!("{}\n", report.to_json()))
        }
        [cmd] if cmd == "fault-matrix" => {
            let report = bod_app::fault_matrix::run(&environment_note(), &commit_note())?;
            Ok(bod_app::fault_matrix::render_markdown(&report))
        }
        [cmd, flag] if cmd == "fault-matrix" && flag == "--json" => {
            let report = bod_app::fault_matrix::run(&environment_note(), &commit_note())?;
            Ok(format!("{}\n", report_json(&report)))
        }
        [cmd] if cmd == "verify-index" => {
            let report =
                bod_app::verification_registry::g50_report().map_err(|err| err.to_string())?;
            let registry = bod_app::verification_registry::parse(
                bod_app::verification_registry::shipped_registry(),
            )
            .map_err(|err| err.to_string())?;
            let mut out = String::new();
            let _ = writeln!(out, "# I/G 验证索引（verification/gates.yaml）\n");
            let _ = writeln!(out, "| ID | 类型 | 状态 | 模块 | 规格语义 |");
            let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
            for binding in &registry.bindings {
                let _ = writeln!(
                    out,
                    "| {} | {} | {} | {} | {} |",
                    binding.id,
                    binding.kind.as_str(),
                    binding.status.as_str(),
                    if binding.module.is_empty() {
                        "—"
                    } else {
                        &binding.module
                    },
                    binding.requirement
                );
            }
            let _ = writeln!(out, "\n{}", report.summary());
            if !report.gaps.is_empty() {
                let _ = writeln!(out, "缺失引用: {}", report.gaps.join(", "));
            }
            for problem in &report.problems {
                let _ = writeln!(out, "结构问题: {problem}");
            }
            for binding in registry.bindings.iter().filter(|item| {
                item.status != bod_app::verification_registry::BindingStatus::Implemented
            }) {
                let _ = writeln!(out, "未完成 {}：{}", binding.id, binding.note);
            }
            let _ = writeln!(out, "G-50: {}", if report.ok() { "PASS" } else { "FAIL" });
            Ok(out)
        }
        [cmd] if cmd == "perf" => {
            let report = bod_app::perf_probe::run(&environment_note(), &commit_note())?;
            Ok(bod_app::capacity_evaluation::render_markdown(&report, &[]))
        }
        [cmd, rest @ ..] if cmd == "observe" => observe(rest),
        [cmd, rest @ ..] if cmd == "coordination" => coordination(rest),
        [cmd, rest @ ..] if cmd == "tier" => tier(rest),
        [cmd, rest @ ..] if cmd == "tracking" => tracking(rest),
        [cmd, rest @ ..] if cmd == "repository" => repository_commands::run(rest),
        [cmd, rest @ ..] if cmd == "channel" => channel_commands::run(rest),
        [cmd, rest @ ..] if cmd == "sources" => sources(rest),
        [cmd, sub] if cmd == "adapter" && sub == "describe" => {
            let adapter = adapter_or_err()?;
            Ok(format!("{}\n", descriptor_json(adapter.descriptor())))
        }
        [cmd, sub] if cmd == "adapter" && sub == "probe" => {
            let adapter = adapter_or_err()?;
            let report = adapter.probe(now_ms());
            let version = adapter
                .version_string()
                .unwrap_or_else(|err| format!("未取得版本: {err}"));
            let mut out = String::new();
            let _ = writeln!(
                out,
                "适配器 {} v{}  运行时: {}",
                report.adapter_id, report.adapter_version, version
            );
            for item in &report.items {
                let _ = writeln!(
                    out,
                    "  {:<12} {:<11} {}（scope={}, observed_at={}）",
                    item.aspect.as_str(),
                    item.status.as_str(),
                    item.reason,
                    item.scope,
                    item.observed_at_ms
                );
            }
            let _ = writeln!(out, "整体结论: {}", report.overall().as_str());
            if report.blocking_items().is_empty() {
                let _ = writeln!(out, "阻塞项: 无（不适用项不阻塞，但也不代表已验证）");
            } else {
                let blocking: Vec<&str> = report
                    .blocking_items()
                    .iter()
                    .map(|item| item.aspect.as_str())
                    .collect();
                let _ = writeln!(out, "阻塞项: {}", blocking.join(", "));
            }
            Ok(out)
        }
        [cmd, sub] if cmd == "adapter" && sub == "capabilities" => adapter_capabilities(None),
        [cmd, sub, flag, value]
            if cmd == "adapter" && sub == "capabilities" && flag == "--need" =>
        {
            adapter_capabilities(Some(value))
        }
        [cmd, sub] if cmd == "adapter" && sub == "conformance" => {
            let now = now_ms();
            let fake = run_fake_suite(now);
            let mut adapter = adapter_or_err()?;
            let version = adapter
                .version_string()
                .unwrap_or_else(|err| format!("未取得版本: {err}"));
            let live = run_live_suite(&mut adapter, now);
            let mut out = String::new();
            let _ = writeln!(
                out,
                "# Fake Executor（仅故障 conformance，不提供生产能力）\n"
            );
            out.push_str(&fake.to_markdown());
            let _ = writeln!(out, "\n# 本机真实适配器（运行时 {version}）\n");
            out.push_str(&live.to_markdown());
            Ok(out)
        }
        [cmd, rest @ ..] if cmd == "conformance" => conformance(rest),
        [cmd, sub, rest @ ..] if cmd == "handoff" && sub == "sample" => handoff_sample(rest),
        [cmd, sub, rest @ ..] if cmd == "handoff" && sub == "drill" => handoff_drill(rest),
        [cmd, sub, rest @ ..] if cmd == "adapter" && sub == "release-check" => release_check(rest),
        _ => Err(format!("未知命令: {}\n\n{}", args.join(" "), USAGE)),
    }
}

/// `bod adapter capabilities`：逐个能力显示声明与有效期；给定 `--need` 时按保证需求过滤，
/// 并用与调度准入同一个 [`CapabilityNotice`] 渲染限制（4.3）。
fn adapter_capabilities(need: Option<&str>) -> Result<String, String> {
    // 先解析等级：参数错了不该去启适配器。
    let level = match need {
        None => None,
        Some(value) => Some(match value.to_ascii_lowercase().as_str() {
            "l1" => HandoffLevel::L1,
            "l2" => HandoffLevel::L2,
            "l3" => HandoffLevel::L3,
            other => {
                return Err(format!(
                    "--need 只接受 l1 / l2 / l3，收到 {other}\n\n{USAGE}"
                ));
            }
        }),
    };

    let mut adapter = adapter_or_err()?;
    let descriptor = adapter.descriptor().clone();
    let now = now_ms();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "适配器 {} v{}（协议 {}，平台 {}）",
        descriptor.adapter_id, descriptor.adapter_version, descriptor.protocol, descriptor.platform
    );
    let _ = writeln!(out, "\n| 能力 | 声明 | 证据 | 有效期 |");
    let _ = writeln!(out, "|---|---|---|---|");
    for slot in CapabilitySlot::KNOWN {
        let claim = descriptor
            .capabilities
            .iter()
            .find(|claim| claim.slot.as_str() == slot);
        let (level_text, evidence, validity) = match claim {
            None => ("not_declared", "—".to_string(), "—".to_string()),
            Some(claim) => {
                let validity = match claim.expires_at_ms {
                    None => "未设过期".to_string(),
                    Some(expires) if expires <= now => format!("已过期（{expires}）"),
                    Some(expires) => format!("有效至 {expires}"),
                };
                (
                    claim.level.as_str(),
                    format!(
                        "{} / {}",
                        claim.source.as_str(),
                        claim.evidence_level.as_str()
                    ),
                    validity,
                )
            }
        };
        let _ = writeln!(out, "| {slot} | {level_text} | {evidence} | {validity} |");
    }

    if let Some(level_value) = level {
        // 准入评估用标准化的含凭据负载：否则敏感的脱敏用例拿不到样本，
        // 真实适配器会一律落在 unverified 上——那是评估方式的问题，不是适配器的问题。
        adapter.use_conformance_payload(now);
        let report = run_live_suite(&mut adapter, now);
        let verdict = enablement(&report);
        let required = RequiredGuarantees::for_handoff(level_value);
        let selection = select(
            &required,
            &[Candidate {
                descriptor: &descriptor,
                enablement: &verdict,
            }],
            now,
        );
        let _ = writeln!(out, "\n## {} 需求", level_value);
        let _ = writeln!(
            out,
            "所需保证: {}",
            if required.is_empty() {
                "无".to_string()
            } else {
                required
                    .iter()
                    .map(|item| item.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        // 与调度准入共用同一渲染函数：界面不可能与调度说不一样的话。
        let _ = writeln!(out, "{}", selection.notice.render());
        for filtered in &selection.filtered {
            for reason in &filtered.reasons {
                let _ = writeln!(
                    out,
                    "  - {} [{}] {}",
                    filtered.adapter_id,
                    reason.code(),
                    reason.describe()
                );
            }
        }
    }
    Ok(out)
}

/// 从 flag 列表取单值参数（`--name value`）。
fn flag_value<'a>(flags: &'a [String], name: &str) -> Option<&'a str> {
    flags
        .iter()
        .position(|item| item == name)
        .and_then(|position| flags.get(position + 1))
        .map(std::string::String::as_str)
}

fn required_flag<'a>(flags: &'a [String], name: &str, action: &str) -> Result<&'a str, String> {
    flag_value(flags, name)
        .ok_or_else(|| format!("`handoff drill {action}` 需要 {name}\n\n{USAGE}"))
}

fn number_flag(flags: &[String], name: &str, action: &str) -> Result<f64, String> {
    let raw = required_flag(flags, name, action)?;
    let value: f64 = raw
        .parse()
        .map_err(|_| format!("{name} 需要数字，收到 {raw}\n\n{USAGE}"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("{name} 必须是非负有限值，收到 {raw}"));
    }
    Ok(value)
}

fn count_flag(flags: &[String], name: &str, action: &str) -> Result<u32, String> {
    let raw = required_flag(flags, name, action)?;
    raw.parse()
        .map_err(|_| format!("{name} 需要非负整数，收到 {raw}\n\n{USAGE}"))
}

/// `bod handoff drill`：真实演练的秒表与对照记录（4.4 人工耗时 / 5.2 对照）。
///
/// 计时不留给人手填：演练者在动作发生时打一档，时间戳由系统时钟写入，读数由两端算出。
fn handoff_drill(flags: &[String]) -> Result<String, String> {
    use bod_app::handoff_drill::{self as drill, Arm, ArmMetrics, DrillStep};

    let action = flags.first().ok_or_else(|| {
        format!("`handoff drill` 需要动作 start / mark / finish / show / arm\n\n{USAGE}")
    })?;
    let rest = &flags[1..];
    // 先抓拼错的参数：演练靠人手敲命令，静默忽略一个错字等于丢掉一档读数。
    const KNOWN: [&str; 11] = [
        "--root",
        "--operator",
        "--task",
        "--step",
        "--note",
        "--json",
        "--arm",
        "--ready-seconds",
        "--interruptions",
        "--duplicate-runs",
        "--manual-minutes",
    ];
    for item in rest.iter().filter(|item| item.starts_with("--")) {
        let name = item.split('=').next().unwrap_or(item);
        if !KNOWN.contains(&name) {
            return Err(format!("未知参数 {name}\n\n{USAGE}"));
        }
    }
    let root_text = required_flag(rest, "--root", action)?;
    let root = PathBuf::from(root_text);

    match action.as_str() {
        "start" => {
            let operator = required_flag(rest, "--operator", action)?;
            let task = required_flag(rest, "--task", action)?;
            let session = drill::start(&root, operator, task, now_ms())?;
            Ok(format!(
                "已开始计时\n- 演练者: {}\n- 任务类别: {}\n- 目录: {}\n- 时间线: {}\n\n下一步：任务就绪后打 `--step task_ready`；原执行者做最后一次有效动作时打 `--step last_action`（秒表起点）\n",
                session.meta.operator,
                session.meta.task,
                root.display(),
                session.timeline_line()
            ))
        }
        "mark" => {
            let step_raw = required_flag(rest, "--step", action)?;
            let step = DrillStep::parse(step_raw)?;
            let note = flag_value(rest, "--note").unwrap_or_default();
            let session = drill::mark(&root, step, note, now_ms())?;
            let next = match step {
                DrillStep::TaskReady => {
                    "下一步：原执行者最后一次有效动作时打 `--step last_action`（秒表起点）"
                }
                DrillStep::LastAction => {
                    "下一步：接手者第一次有效动作时打 `--step handoff_done`（秒表终点）"
                }
                DrillStep::HandoffDone => {
                    "下一步：`bod handoff drill finish --root <目录>` 封存读数"
                }
                DrillStep::VerifyBegin | DrillStep::VerifyEnd => {
                    "复核段是选填；齐了就 `finish` 封存"
                }
            };
            Ok(format!(
                "已打点 `{}`\n- 时间线: {}\n\n{next}\n",
                step.as_str(),
                session.timeline_line()
            ))
        }
        "finish" => {
            let session = drill::finish(&root, now_ms())?;
            let minutes = session.handoff_minutes()?;
            Ok(format!(
                "{}\n\n已封存：人工耗时 {minutes:.1} 分钟（由 last_action → handoff_done 的时间戳算出）\n\
                 下一步：`bod handoff sample --drill {}` 让接续样本报告引用这份读数\n",
                drill::to_markdown(&session),
                root.display()
            ))
        }
        "show" => {
            let session = drill::load(&root)?;
            if rest.iter().any(|item| item == "--json") {
                Ok(drill::to_json(&session))
            } else {
                Ok(drill::to_markdown(&session))
            }
        }
        "arm" => {
            let arm_label = required_flag(rest, "--arm", action)?;
            let arm = Arm::parse(arm_label)?;
            let metrics = ArmMetrics {
                ready_seconds: number_flag(rest, "--ready-seconds", action)?,
                interruptions: count_flag(rest, "--interruptions", action)?,
                duplicate_runs: count_flag(rest, "--duplicate-runs", action)?,
                manual_minutes: number_flag(rest, "--manual-minutes", action)?,
            };
            let note = flag_value(rest, "--note").unwrap_or_default();
            let session = drill::record_arm(&root, arm, &metrics, note, now_ms())?;
            Ok(format!(
                "已记录 {} 臂读数（接管就绪 {} s / 中断 {} / 重复 {} / 人工补充 {} min）\n\n{}",
                arm.label(),
                metrics.ready_seconds,
                metrics.interruptions,
                metrics.duplicate_runs,
                metrics.manual_minutes,
                drill::to_markdown(&session)
            ))
        }
        other => Err(format!(
            "未知动作 {other}；只接受 start / mark / finish / show / arm\n\n{USAGE}"
        )),
    }
}

/// `bod handoff sample`：P2 任务 4.4 的采样入口。
///
/// 对每个**不同运行时**各跑一遍 `durable-process` 与 `local-process` 的接续样本。结论只按
/// 「不同运行时」计数：同一运行时换适配器不算跨运行时接续，因此本命令即使在单运行时机器上
/// 全绿，也只会给出 `insufficient`——这是正确结论，不是配置问题。
fn handoff_sample(flags: &[String]) -> Result<String, String> {
    let mut level = HandoffLevel::L2;
    let mut json = false;
    let mut root: Option<PathBuf> = None;
    let mut drill_root: Option<PathBuf> = None;
    // 缺省是「脚本化，实测无人工介入」。真实读数只认演练记录（--drill）；
    // --human-minutes 是徒手给的数字，报告会标成口述值、不算 4.4 证据。
    let mut claimed_minutes: Option<f64> = None;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--level" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| format!("--level 需要取值 l1 / l2\n\n{USAGE}"))?;
                level = match value.to_ascii_lowercase().as_str() {
                    "l1" => HandoffLevel::L1,
                    "l2" => HandoffLevel::L2,
                    "l3" => HandoffLevel::L3,
                    other => {
                        return Err(format!(
                            "--level 只接受 l1 / l2 / l3，收到 {other}\n\n{USAGE}"
                        ));
                    }
                };
                index += 2;
            }
            "--root" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| format!("--root 需要目录\n\n{USAGE}"))?;
                root = Some(PathBuf::from(value));
                index += 2;
            }
            "--drill" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| format!("--drill 需要演练目录\n\n{USAGE}"))?;
                drill_root = Some(PathBuf::from(value));
                index += 2;
            }
            "--human-minutes" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| format!("--human-minutes 需要分钟数\n\n{USAGE}"))?;
                let minutes: f64 = value
                    .parse()
                    .map_err(|_| format!("--human-minutes 需要数字，收到 {value}\n\n{USAGE}"))?;
                if !minutes.is_finite() || minutes < 0.0 {
                    return Err(format!("--human-minutes 必须是非负有限值，收到 {value}"));
                }
                claimed_minutes = Some(minutes);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("未知参数 {other}\n\n{USAGE}")),
        }
    }
    if drill_root.is_some() && claimed_minutes.is_some() {
        return Err(
            "--drill 与 --human-minutes 不能同时给：一个是演练记录算出的读数，一个是口述值，混在一起就分不清哪个进了报告"
                .to_string(),
        );
    }

    // 演练记录优先：未封存或缺档位直接报错，不退回默认值、不拿口述值顶替。
    let mut drill_session = None;
    let human_time = match &drill_root {
        Some(path) => {
            let session = bod_app::handoff_drill::load(path)?;
            let time = handoff_sample::human_time_from_drill(path)?;
            drill_session = Some(session);
            time
        }
        None => match claimed_minutes {
            Some(minutes) => HumanTime::Claimed(minutes),
            None => HumanTime::Scripted,
        },
    };

    let now = now_ms();
    let runtimes = handoff_sample::detect_runtimes(&["python3", "python", "node"]);
    if runtimes.is_empty() {
        return Err(
            "未找到可运行运行时（python3 / python / node）；没有运行时就不出样本，不假装通过"
                .to_string(),
        );
    }
    let base = root.unwrap_or_else(|| std::env::temp_dir().join(format!("bod-handoff-{now}")));
    let mut report = SampleReport::new(level, now);
    for (position, executable) in runtimes.iter().enumerate() {
        // durable：可回放观察，L2 的重放断言就落在它身上。
        let durable_root = base.join(format!("durable-{position}"));
        let durable = DurableSampleConfig::new(
            bod_app::durable_process::DurableProcessConfig::new(
                executable.as_str(),
                Vec::new(),
                &durable_root,
            ),
            now,
        );
        report.push(run_sample(
            &durable,
            level,
            &base.join(format!("ws-durable-{position}")),
            human_time.clone(),
            now,
        ));
        // local-process：观察在内存里，L2 上应如实得到 unsupported。
        let local = LocalSampleConfig::new(
            bod_app::local_process::LocalProcessConfig::new(executable.as_str(), Vec::new()),
            now,
        );
        report.push(run_sample(
            &local,
            level,
            &base.join(format!("ws-local-{position}")),
            human_time.clone(),
            now,
        ));
    }
    // 样本目录只放会话与快照；子进程都已被 cancel 确认停止，清掉不留垃圾。
    let _ = fs::remove_dir_all(&base);
    if let Some(session) = drill_session {
        report.attach_drill(session);
    }
    if json {
        Ok(report.to_json())
    } else {
        Ok(report.to_markdown())
    }
}

/// `bod conformance`：分项报告入口（P2 任务 4.1）。
///
/// 与 P0 的 `bod adapter conformance` 并存：后者是既有证据链（`verification/gates.yaml`）
/// 引用的原始输出，这里给出结构化分项的权威版本。两者都不产生整体通过标记。
fn conformance(flags: &[String]) -> Result<String, String> {
    let mut json = false;
    let mut fake_only = false;
    for flag in flags {
        match flag.as_str() {
            "--json" => json = true,
            "--fake-only" => fake_only = true,
            other => return Err(format!("conformance 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    let now = now_ms();
    let mut sections = Vec::new();

    let fake_descriptor = FakeExecutor::new(FakeScenario::HappyPath)
        .descriptor()
        .clone();
    let mut fake = SectionedReport::build(&run_fake_suite(now), Some(&fake_descriptor), now);
    let exclusion = FakeExecutor::production_exclusion_reason().to_string();
    if !fake.limitations.iter().any(|note| note == &exclusion) {
        fake.limitations.insert(0, exclusion);
    }
    sections.push(fake);

    if !fake_only {
        let mut adapter = adapter_or_err()?;
        // 用含凭据的正常负载驱动：敏感字段过滤验的是「真实负载经过宿主脱敏管道」，
        // 而不是让适配器自己挑一份不含秘密的样本来免责。
        adapter.use_conformance_payload(now);
        let descriptor = adapter.descriptor().clone();
        let live = run_live_suite(&mut adapter, now);
        sections.push(SectionedReport::build(&live, Some(&descriptor), now));
    }

    if json {
        let body: Vec<String> = sections.iter().map(SectionedReport::to_json).collect();
        return Ok(format!(
            "{{\n  \"reports\": [\n{}\n  ]\n}}\n",
            body.join(",\n")
        ));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "# bod conformance（{} 个适配器，各自独立分项）\n",
        sections.len()
    );
    let _ = writeln!(
        out,
        "整体结论: 不提供（每个适配器按能力与用例逐项判定；未测项标 unknown / not_applicable）\n"
    );
    for section in &sections {
        out.push_str(&section.to_markdown_at(2));
        out.push('\n');
    }
    Ok(out)
}

/// `bod adapter release-check`：发布验收（P2 任务 4.5）。
///
/// 只做两件事：把**真实取得的**证据交给 4.5 的判定，缺的记 `not_evidenced`；以及在三处
/// 之间比对能力缺失。命令不打开业务库（P0 单库约束），所以「重启意图仍在」与「账号预算
/// 可评估」在本机恒为未核对——这是结论，不是遗漏。
fn release_check(flags: &[String]) -> Result<String, String> {
    let mut json = false;
    let mut need: Option<String> = None;
    let mut logs_path: Option<String> = None;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--json" => {
                json = true;
                index += 1;
            }
            "--need" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| format!("--need 需要 l1 / l2 / l3\n\n{USAGE}"))?;
                need = Some(value.clone());
                index += 2;
            }
            "--logs" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| format!("--logs 需要一个日志文件路径\n\n{USAGE}"))?;
                logs_path = Some(value.clone());
                index += 2;
            }
            other => {
                return Err(format!(
                    "adapter release-check 不支持参数 {other}\n\n{USAGE}"
                ));
            }
        }
    }

    // 先解析等级：参数错了不该去启适配器。
    let level = match need.as_deref() {
        None => HandoffLevel::L1,
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "l1" => HandoffLevel::L1,
            "l2" => HandoffLevel::L2,
            "l3" => HandoffLevel::L3,
            other => {
                return Err(format!(
                    "--need 只接受 l1 / l2 / l3，收到 {other}\n\n{USAGE}"
                ));
            }
        },
    };

    let now = now_ms();
    let mut adapter = adapter_or_err()?;
    // 与 conformance / capabilities 用同一份标准负载：同一个适配器在不同命令下得到
    // 不同的 enablement，本身就是 4.5「三处一致」要防的那种不一致。
    adapter.use_conformance_payload(now);
    let descriptor = adapter.descriptor().clone();
    let live = run_live_suite(&mut adapter, now);
    let report = SectionedReport::build(&live, Some(&descriptor), now);

    let mut evidence = ReleaseEvidence {
        adapter_id: descriptor.adapter_id.clone(),
        adapter_version: descriptor.adapter_version.clone(),
        platform: descriptor.platform.clone(),
        operations: descriptor
            .operations
            .iter()
            .map(|operation| operation.as_str().to_string())
            .collect(),
        // 三项都从本机真实用例取：not_applicable 就是「没取得证据」，不补默认值。
        stop_confirmed: case_signal(&live, "cancel-request-vs-confirm"),
        durable_intents: None,
        dedup_retention_ms: descriptor.dedup_retention_ms,
        reply_lost_reconciled: case_signal(&live, "start-reply-lost"),
        effect_class: Some(descriptor.effect_class.as_str().to_string()),
        authorization_refused: case_signal(&live, "auth-expired"),
        budget: None,
        report: Some(report.clone()),
        log_lines: Vec::new(),
    };
    if let Some(path) = &logs_path {
        let text =
            fs::read_to_string(path).map_err(|err| format!("读取日志 {path} 失败：{err}"))?;
        evidence.log_lines = text.lines().map(|line| line.to_string()).collect();
    }

    let required = RequiredGuarantees::for_handoff(level);
    let verdict = report.enablement.clone();
    let selection = select(
        &required,
        &[Candidate {
            descriptor: &descriptor,
            enablement: &verdict,
        }],
        now,
    );
    let acceptance = ReleaseAcceptance::evaluate(&evidence, &required, Some(&selection), now);
    if json {
        return Ok(acceptance.to_json());
    }

    let mut out = String::new();
    let _ = writeln!(out, "# bod adapter release-check\n");
    let _ = writeln!(
        out,
        "接续等级: {level}（所需保证{}）",
        if required.is_empty() {
            "无".to_string()
        } else {
            format!(
                ": {}",
                required
                    .iter()
                    .map(|item| item.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    );
    let _ = writeln!(out, "{}\n", selection.notice.render());
    out.push_str(&acceptance.to_markdown());
    Ok(out)
}

/// 用例结果 → 证据信号：`not_applicable` 与「没有该用例」都返回 `None`，即未取得证据。
fn case_signal(report: &bod_app::adapter_conformance::ConformanceReport, id: &str) -> Option<bool> {
    report
        .outcomes
        .iter()
        .find(|outcome| outcome.id == id)
        .and_then(|outcome| match &outcome.status {
            CaseStatus::Pass { .. } => Some(true),
            CaseStatus::Fail { .. } => Some(false),
            CaseStatus::NotApplicable { .. } => None,
        })
}

/// 读命令的库来源：**只读挂载一个已存在的库**（P8 7.7.3）。
///
/// 三个读命令（`observe` / `tracking` / `sources`）的 help 一直写着「只读」，
/// 实现却走 `SqliteStore::open`——每次打开都把 20 个迁移跑一遍，目标路径不存在时
/// 还会 `create_dir_all` 建库。后果有两个，都不是「反正幂等」能带过去的：
/// 一是**改 schema 这种写操作悄悄发生在一次读取里**；二是路径写错被伪装成「库里没数据」，
/// 读者会去查数据而不是查路径。
///
/// 换成只读挂载后，缺库当场报 `MissingDatabase`，库比代码旧时读列会失败而不是被静默升级。
/// 代价是老库必须先跑一次写命令（或任意会迁移的命令）才能被读——这是有意的：
/// 读命令不该替业务库决定 schema 版本。
fn open_readonly_for(
    db: &std::path::Path,
    command: &str,
) -> Result<bod_app::store::SqliteStore, String> {
    bod_app::store::SqliteStore::open_existing_readonly(db, &BodConfig::default())
        .map_err(|err| format!("{command} 打开数据库失败：{err}"))
}

/// `bod observe`：从既有表算 §9 的观测读数（CR-002 第 3 步）。
///
/// 只读：只读挂载 + 只做 SELECT（见 `open_readonly_for`）。算不出来的项在输出里单列
/// （`not_measured`），不填 0——报表里的 0 会被读成「测到了，且是零」。
fn observe(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--db 需要一个路径".to_string())?;
                db = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            "--company" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--company 需要一个 ID".to_string())?;
                company = value.clone();
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("observe 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("observe 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let store = open_readonly_for(&db, "observe")?;
    let snapshot = bod_app::observability::snapshot(&store, &company, now_ms())
        .map_err(|err| format!("采集失败：{err}"))?;
    if json {
        return Ok(format!("{}\n", snapshot_json(&snapshot)));
    }
    Ok(snapshot.render())
}

/// 观测快照的机器可读形态。字段与 `render` 的段落一一对应，
/// 不额外加派生指标——派生会让两处口径分叉。
fn snapshot_json(snapshot: &bod_app::observability::ObservationSnapshot) -> serde_json::Value {
    let queue = snapshot
        .queue
        .iter()
        .map(|row| {
            serde_json::json!({
                "state": &row.state,
                "count": row.count,
                "oldest_due_at_ms": row.oldest_due_at_ms,
            })
        })
        .collect::<Vec<_>>();
    let blocked = snapshot
        .blocked_reasons
        .iter()
        .map(|row| serde_json::json!({ "reason": &row.reason, "count": row.count }))
        .collect::<Vec<_>>();
    let deliveries = snapshot
        .deliveries
        .iter()
        .map(|row| {
            serde_json::json!({
                "status": &row.status,
                "count": row.count,
                "oldest_created_at_ms": row.oldest_created_at_ms,
                "max_wait_ms": row.max_wait_ms,
            })
        })
        .collect::<Vec<_>>();
    let reservations = snapshot
        .reservations
        .iter()
        .map(|row| {
            serde_json::json!({
                "dimension": &row.dimension,
                "reserved": row.reserved,
                "risk": row.risk,
                "rows": row.rows,
            })
        })
        .collect::<Vec<_>>();
    let not_measured = snapshot
        .not_measured
        .iter()
        .map(|item| serde_json::json!({ "item": item.item, "reason": item.reason }))
        .collect::<Vec<_>>();
    serde_json::json!({
        "company_id": &snapshot.company_id,
        "captured_at_ms": snapshot.captured_at_ms,
        "queue": queue,
        "blocked_reasons": blocked,
        "deliveries": deliveries,
        "reservations": reservations,
        "audit": {
            "allowed": snapshot.audit_allowed,
            "denied": snapshot.audit_denied,
        },
        "not_measured": not_measured,
    })
}

/// `bod tracking`：读交付跟踪项与覆盖结论（P8 3.1）。
///
/// 只读：打开库后只做 SELECT。覆盖结论由 `coverage_receipt::judge_coverage` 在读取时算出，
/// 不从表里读——库里没有「覆盖结论」这一列，也不该有（design D1）。
///
/// 为什么先给命令行而不是先开放 `GET /api/v1/delivery-tracking/{id}`：那条契约承诺
/// 「按调用者授权目标过滤对客户不可见的目标」，而 §34.12 的主体判定尚未实现；
/// 现在开放就是把不该给的客户给出去。命令行是同一台机器上的操作者视图，
/// 不涉及跨主体过滤，也没有把未实现的判定说成已实现。
fn tracking(flags: &[String]) -> Result<String, String> {
    // `tracking import` / `tracking link` 是另**一些**命令：它们写库，而 `tracking` 只读。
    // 分派放在这里而不是 main 的 `match`，是因为它们共用 `tracking` 这个词根，
    // 拆成多个 `match` 分支会让「读/写」的差别看起来像几个无关的命令。
    match flags.first().map(String::as_str) {
        Some("import") => return tracking_import(&flags[1..]),
        Some("import-git") => return tracking_import_git(&flags[1..]),
        Some("link") => return tracking_link(&flags[1..]),
        Some("observe") => return tracking_observe(&flags[1..]),
        Some("draft") => return tracking_draft(&flags[1..]),
        Some("send") => return tracking_send(&flags[1..]),
        Some("send-check") => return tracking_send_check(&flags[1..]),
        Some("upload") => return tracking_upload(&flags[1..]),
        Some("send-reconcile") => return tracking_send_reconcile(&flags[1..]),
        Some("dispatch") => return tracking_dispatch(&flags[1..]),
        Some("dispatch-check") => return tracking_dispatch_check(&flags[1..]),
        Some("deploy-correct") => return tracking_deploy_correct(&flags[1..]),
        Some("correct") => return tracking_correct(&flags[1..]),
        Some("delegate") => return tracking_delegate(&flags[1..]),
        Some("delegate-revoke") => return tracking_delegate_revoke(&flags[1..]),
        Some("evidence") => return tracking_evidence(&flags[1..]),
        Some("versions") => return tracking_versions(&flags[1..]),
        _ => {}
    }
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut id: Option<String> = None;
    let mut limit = 50usize;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--db 需要一个路径".to_string())?;
                db = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            "--company" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--company 需要一个 ID".to_string())?;
                company = value.clone();
                index += 2;
            }
            "--id" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--id 需要一个跟踪项 ID".to_string())?;
                id = Some(value.clone());
                index += 2;
            }
            "--limit" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--limit 需要一个正整数".to_string())?;
                limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("--limit 需要正整数，收到 {value}"))?;
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("tracking 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let store = open_readonly_for(&db, "tracking")?;

    if let Some(tracking_id) = id {
        let view = store
            .delivery_tracking_view(&company, &tracking_id)
            .map_err(|err| format!("读取失败：{err}"))?
            .ok_or_else(|| format!("{company} 下没有跟踪项 {tracking_id}"))?;
        // 主体与事实在这里装配（P8 7.5.3）：CLI 面从 `bod tracking import` 起真的有入口了，
        // 所以「允许动作」不能再用一个固定的空切片敷衍过去。
        let (principal, allowed) = cli_allowed_actions(&store, &company, &view)?;
        if json {
            let dto = view
                .to_dto(allowed)
                .map_err(|err| format!("投影失败：{err}"))?;
            let rendered =
                serde_json::to_string(&dto).map_err(|err| format!("序列化失败：{err}"))?;
            return Ok(format!("{rendered}\n"));
        }
        let mut out = bod_app::delivery_tracking::render_one(&view, &allowed);
        let _ = writeln!(out, "\n允许动作按本机主体 {principal} 判定（CLI 面）。");
        return Ok(out);
    }

    let rows = store
        .list_delivery_tracking(&company, limit)
        .map_err(|err| format!("读取失败：{err}"))?;
    if json {
        let items: Vec<serde_json::Value> = rows
            .iter()
            .map(|(tracking, target_count)| {
                serde_json::json!({
                    "tracking_id": &tracking.tracking_id,
                    "project_id": &tracking.project_id,
                    "owner": if tracking.owner_id.trim().is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::Value::String(tracking.owner_id.clone())
                    },
                    "version": tracking.resource_version,
                    "state": tracking.state.as_str(),
                    // 键名带 `_count`：契约里 `targets` 是数组，这里给数字不能同名，
                    // 否则复用模型的人会以为拿到了目标列表。
                    "target_count": target_count,
                })
            })
            .collect();
        let rendered = serde_json::json!({
            "company_id": &company,
            "limit": limit,
            "trackings": items,
        });
        return Ok(format!("{rendered}\n"));
    }
    Ok(bod_app::delivery_tracking::render_list(&company, &rows))
}

/// `bod tracking evidence`：读单个客户目标的三证（v1.3.3 §一之一；阶段 3）。
///
/// 只读。三组证据并列输出，**不给覆盖结论**：覆盖只有 `bod tracking --id` 那条判定链
/// 能算，这里再算一次就会长出第二份会漂移的结论（I-72）。
///
/// 为什么要求显式 `--target`：三证是**逐目标**的。一个跟踪项下多个目标时，
/// 「这条跟踪项三证齐了吗」没有答案——把第一个目标的结果当跟踪项结论，是这类
/// 读模型最常见的撒谎方式。
fn tracking_evidence(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut target_id: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--target" => {
                target_id = Some(flag_arg(flags, index, "--target")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("tracking evidence 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking evidence 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking evidence 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let target_id =
        target_id.ok_or_else(|| format!("tracking evidence 需要 --target <目标>\n\n{USAGE}"))?;

    let store = open_readonly_for(&db, "tracking evidence")?;
    let view = store
        .delivery_evidence_view(&company, &tracking_id, &target_id)
        .map_err(|err| format!("读取失败：{err}"))?
        .ok_or_else(|| {
            format!("{company} 下没有跟踪项 {tracking_id} 的目标 {target_id}（先 `bod tracking --id {tracking_id}` 看目标清单）")
        })?;
    if json {
        let rendered =
            serde_json::to_string(&view.to_json()).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    Ok(view.render())
}

/// `bod tracking versions`：目标级验收 / 分发 / 生效各列哪一版（P10 2.3）。
fn tracking_versions(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut target_id: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--target" => {
                target_id = Some(flag_arg(flags, index, "--target")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("tracking versions 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking versions 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking versions 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let target_id =
        target_id.ok_or_else(|| format!("tracking versions 需要 --target <目标>\n\n{USAGE}"))?;
    let store = open_readonly_for(&db, "tracking versions")?;
    let view = store
        .dispatch_version_view(&company, &tracking_id, &target_id)
        .map_err(|err| format!("读取失败：{err}"))?
        .ok_or_else(|| format!("{company} 下没有跟踪项 {tracking_id} 的目标 {target_id}"))?;
    if json {
        let rendered =
            serde_json::to_string(&view.to_json()).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    Ok(view.render())
}

/// CLI 面的主体：本机账户名，与 `serve` 读同一个来源（ADR-0007 第 6 条）。
///
/// **不提供 `--as`**：命令行上能改写主体，等于把审计归属交给调用方。取不到就报错，
/// 不编一个 `local-user` 之类的占位主体——占位主体会让每次判定都去查一个不存在的成员，
/// 把「装不上主体」写成「没有权限」。
fn cli_principal() -> Result<bod_app::authorization::Principal, String> {
    let id = bod_app::host_handshake::local_principal_id().ok_or_else(|| {
        "无法确定本机主体：USERNAME / USER / LOGNAME 都不存在。\
         交付写入与允许动作判定都要记到具体主体上，不猜。"
            .to_string()
    })?;
    Ok(bod_app::authorization::Principal {
        id: bod_app::domain::DomainId::new(id),
        kind: bod_app::authorization::PrincipalKind::User,
        claimed_roles: Vec::new(),
    })
}

/// 装配主体事实并按 CLI 面算「允许动作」（P8 7.5.3 / 7.8）。
///
/// 事实装不上就报错，不退回空集：空事实的表现是「什么都不能做」，
/// 而那与「你没权限」在界面上长得一模一样（`StageFactsError` 的模块注释）。
fn cli_allowed_actions(
    store: &bod_app::store::SqliteStore,
    company: &str,
    view: &bod_app::delivery_tracking::TrackingView,
) -> Result<(String, Vec<&'static str>), String> {
    let principal = cli_principal()?;
    let facts = store
        .stage_facts(company, &principal.id)
        .map_err(|err| format!("授权事实装配失败（{}）：{}", err.as_code(), err.explain()))?;
    let project = bod_app::domain::DomainId::new(view.tracking.project_id.clone());
    let allowed = bod_app::delivery_api::select_allowed(
        &view.action_candidates(),
        &bod_app::delivery_api::available_on(bod_app::delivery_api::ActionSurface::Cli),
        &facts,
        &principal,
        Some(&project),
    );
    Ok((principal.id.as_str().to_string(), allowed))
}

/// 取 `--flag` 后面那个值。`tracking import` 的参数多，逐个写 `get(index + 1)` 会把
/// 「缺值」的报错文案散成十几份。
fn flag_arg(flags: &[String], index: usize, name: &str) -> Result<String, String> {
    flags
        .get(index + 1)
        .cloned()
        .ok_or_else(|| format!("{name} 需要一个值"))
}

/// 写命令失败的统一呈现：`StoreError` 的自述 + 稳定码（有的话）+ 命令给的下一步。
///
/// 不再叠一层「xxx 失败：」前缀——`StoreError` 的每个变体已经说清是哪一类失败，
/// 叠一层只会输出「追加关联失败：关联追加失败: …」这种读起来像 bug 的句子。
///
/// 码放在自述之后而不是之前：终端里先看到的是「什么错了」，往下才是可以拿去搜文档的码。
fn write_failure(err: &bod_app::store::StoreError, hint: String) -> String {
    match err.as_code() {
        Some(code) => format!("{err}（{code}）{hint}"),
        None => format!("{err}{hint}"),
    }
}

/// 拒绝留痕所需的上下文：只有调用方知道「谁、在哪家公司、哪条链、什么时刻」。
///
/// 不给默认值：这四个字段都能从命令自身的参数取到（`--company`、本机账户、
/// `--correlation`、`--decided-at`）。拿空串顶上会让审计行看起来齐全但什么都没说，
/// 而 `AuditEvent::validate` 会在写库那一刻才拒收——错误离现场太远。
struct RejectionTrace<'a> {
    company_id: &'a str,
    actor_id: &'a str,
    correlation_id: &'a str,
    decided_at: &'a str,
    /// 命令确实知道项目时带上；只知道跟踪项时留 `None`。
    ///
    /// 很多拒绝恰恰是「这条跟踪项不存在」——为了凑一个项目 ID 去读一行刚被判定
    /// 不能操作的数据，就是拿猜测填审计。范围列可空（`audit_events.scope_project`），
    /// 所以「不知道」可以如实写成空。
    project_id: Option<&'a str>,
}

/// 业务写入被拒后补一条拒绝审计（P8 3.5「拒绝路径留痕」）。
///
/// **必须在事务之外调用**：拒绝会让业务事务回滚，同事务里的审计行跟着消失，
/// 于是「谁在什么时候被拒绝、因为什么」反而查不到。`UnitOfWork` 持有
/// `&mut Connection`，它活着时编译不过——顺序不是靠自觉。
///
/// 三条判定，每条都对应一种会让人误读的做法：
/// - **没有稳定码的错误不记 `denied`**：IO/SQL/pragma 是故障，记成拒绝等于把
///   「重试可能有用」写成「这件事不该做」；
/// - **留痕失败只加一句告警，不换掉原错误**：拒绝已经发生，改报别的错会误导调用方；
/// - **沿用命令自己的 `--correlation`**：同一次动作的拒绝与后续回执要能串成一条链，
///   另起一个 ID 等于把一次动作劈成两件。
///
/// 返回 `Some(告警)` 表示这次拒绝没能留痕。**不吞掉**：审计是 §8 的要求，
/// 静默失败会让「拒绝无痕」从已知缺口变成看不见的缺口。
fn trace_write_rejection(
    store: &bod_app::store::SqliteStore,
    action: bod_app::audit_log::AuditAction,
    trace: &RejectionTrace<'_>,
    err: &bod_app::store::StoreError,
) -> Option<String> {
    let code = err.as_code()?;
    let reason = err.rejection_reason().unwrap_or_else(|| err.to_string());
    let event = bod_app::audit_log::AuditEvent::for_rejection(
        trace.company_id,
        trace.correlation_id,
        bod_app::domain::DomainId::new(trace.actor_id),
        action,
        bod_app::domain::Scope {
            company_id: bod_app::domain::DomainId::new(trace.company_id),
            project_id: trace.project_id.map(bod_app::domain::DomainId::new),
            issue_id: None,
        },
        code,
        reason,
        trace.decided_at,
    );
    let event = match event {
        Ok(event) => event,
        Err(rejection) => {
            return Some(format!(
                "\n拒绝已发生，但没能构造留痕事件：{}",
                rejection.explain()
            ));
        }
    };
    match store.record_write_rejection(&event, now_ms()) {
        Ok(_) => None,
        Err(err) => Some(format!(
            "\n拒绝已发生，但审计留痕失败：{err}（这次拒绝只存在于本机输出里）"
        )),
    }
}

/// 写命令的事务壳：成功就提交，失败就让 `UnitOfWork` 析构回滚，把错误原样交回。
///
/// 单独抽出来是为了让「拒绝留痕必须在事务之外」在调用点看得见：这里先结束事务，
/// 调用方再补审计。顺序反过来的话，审计行会跟着业务行一起回滚——正是这条缺口
/// 原本的样子。
fn commit_or_rollback<T>(
    store: &mut bod_app::store::SqliteStore,
    body: impl FnOnce(&bod_app::store::UnitOfWork<'_>) -> Result<T, bod_app::store::StoreError>,
) -> Result<T, bod_app::store::StoreError> {
    let uow = store.transaction()?;
    match body(&uow) {
        Ok(value) => {
            uow.commit()?;
            Ok(value)
        }
        Err(err) => {
            // 显式丢弃：`Drop` 里发的 ROLLBACK 才是这段事务真正的结局。
            drop(uow);
            Err(err)
        }
    }
}

/// `bod tracking import`：登记一个外部来源并挂到跟踪项上（P8 7.5.3 第一条）。
///
/// **谁在什么时候跑它**：本机操作者（项目成员）在收到一个外部交付信号之后跑——
/// 例如客户报了一个缺陷、某个 PR 合进了客户分支——把「这件事发生在哪」变成可跟踪的来源。
/// HTTP 的五条 `POST` 已 `served`（切片 1 / 3.1）；生产 `serve` 写端口装配在 3.2。
/// 本命令仍直连业务库，5.x 改为打宿主。
///
/// 为什么这是**写**命令，与前三个读命令相反：它调 `SqliteStore::open`，会建库、会跑迁移。
/// 读命令缺库当场失败（`open_readonly_for`），这里缺库就该建——不然一台新机器上
/// 第一条交付记录永远写不进去。
///
/// 判定边界（**已知缺口，写在这里比藏起来好**）：本命令**不判项目成员资格**。
/// `allowed_actions` 会在读取时按成员资格决定要不要推荐 `link-source`，
/// 但写入侧没有对应的闸门——因为 `project_members` 至今没有生产写入者，
/// 加上闸门会让所有人都导不进来（包括该导的人）。这条与「CLI 是同一台机器上的操作者视图」
/// 是同一立场，等 `project_members` 有入口（7.5.3 后续与 B3）再收紧。
fn tracking_import(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut key: Option<String> = None;
    let mut project: Option<String> = None;
    let mut locator: Option<String> = None;
    let mut connection_id = String::new();
    let mut object_type: Option<String> = None;
    let mut provider_object_id: Option<String> = None;
    let mut title: Option<String> = None;
    let mut requirement = String::new();
    let mut owner: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--project" => {
                project = Some(flag_arg(flags, index, "--project")?);
                index += 2;
            }
            "--locator" => {
                locator = Some(flag_arg(flags, index, "--locator")?);
                index += 2;
            }
            "--connection" => {
                connection_id = flag_arg(flags, index, "--connection")?;
                index += 2;
            }
            "--object-type" => {
                object_type = Some(flag_arg(flags, index, "--object-type")?);
                index += 2;
            }
            "--provider-object-id" => {
                provider_object_id = Some(flag_arg(flags, index, "--provider-object-id")?);
                index += 2;
            }
            "--title" => {
                title = Some(flag_arg(flags, index, "--title")?);
                index += 2;
            }
            "--requirement" => {
                requirement = flag_arg(flags, index, "--requirement")?;
                index += 2;
            }
            "--owner" => {
                owner = Some(flag_arg(flags, index, "--owner")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            // `--as` 明确拒绝而不是「不认识」：这个参数看起来太合理了，
            // 静默忽略会让调用方以为归属被改了。
            "--as" => {
                return Err(
                    "tracking import 不接受 --as：主体由本机账户确定，命令行上不得自报".to_string(),
                );
            }
            other => return Err(format!("tracking import 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    let db = db.ok_or_else(|| format!("tracking import 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| {
        format!("tracking import 需要 --key <幂等键>（重试要落回同一次导入）\n\n{USAGE}")
    })?;
    let project =
        project.ok_or_else(|| format!("tracking import 需要 --project <项目>\n\n{USAGE}"))?;
    let locator =
        locator.ok_or_else(|| format!("tracking import 需要 --locator <定位>\n\n{USAGE}"))?;
    // 主体先取：取不到就根本不该碰库。`imported_by` 与审计归属都来自它。
    let principal = cli_principal()?;
    let imported_by = principal.id.as_str().to_string();

    let command = bod_app::delivery_source::ImportSourceCommand {
        idempotency_key: key,
        company_id: company.clone(),
        project_id: project,
        connection_id,
        object_type,
        provider_object_id,
        // 标题缺省取定位：空标题会让列表里出现一行空白，编一个名字又比定位更难核对。
        title: title.unwrap_or_else(|| locator.clone()),
        requirement,
        // 负责人缺省是导入者本身：导入的人先兜着，之后由 `--owner` 指定或另行指派。
        owner_id: owner.unwrap_or_else(|| imported_by.clone()),
        // 三个 ID 由来源身份派生（`with_derived_ids`）：它们进载荷指纹，
        // 每次随机生成会让「同键重试」变成「同键异载荷」。
        new_tracking_id: String::new(),
        new_source_id: String::new(),
        new_candidate_id: String::new(),
        imported_by,
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now_ms())),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now_ms())),
        locator,
    }
    .with_derived_ids();

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking import 打开数据库失败：{err}"))?;
    // 写入走事务而不是直连：`import_delivery_source` 内部用 SAVEPOINT 保证
    // 「业务写入 + 回执 + 审计」同生共死，但外层事务仍要由调用方开——回执与审计
    // 的可见性以提交为准，半途失败不许留下「命令已生效」的印象。
    //
    // 拒绝则相反：事务回滚会把审计一起带走，所以拒绝留痕在事务**之外**补写。
    // 这两句合起来才是 3.5 的全部：成功同生共死，失败另起一段。
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.imported_by.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        // 导入命令必须给 `--project`，所以这里的项目是已知事实，不是猜的。
        project_id: Some(command.project_id.as_str()),
    };
    let outcome = match commit_or_rollback(&mut store, |uow| {
        uow.import_delivery_source(&command, now_ms())
    }) {
        Ok(outcome) => outcome,
        Err(err) => {
            let mut message = write_failure(&err, String::new());
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::ImportSource,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "company_id".to_string(),
                serde_json::Value::String(company.clone()),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    match (&outcome.tracking_id, &outcome.candidate_id) {
        (Some(tracking_id), _) => {
            let _ = writeln!(
                out,
                "跟踪项 {tracking_id}（{}）",
                if outcome.created_tracking {
                    "新建"
                } else {
                    "已有，未新建"
                }
            );
            let _ = writeln!(
                out,
                "来源 {}（{}）",
                outcome.source_id.as_deref().unwrap_or("—"),
                if outcome.created_source {
                    "新建"
                } else {
                    "已有，未新建"
                }
            );
        }
        (None, Some(candidate_id)) => {
            // 只有定位时进候选：它不是身份，也就撑不起结论。这一支必须说清楚，
            // 否则调用方会以为「命令成功 = 已经能跟踪了」。
            let _ = writeln!(
                out,
                "候选 {candidate_id}（{}）：只有定位，还不是来源身份，需负责人确认",
                if outcome.created_candidate {
                    "新建"
                } else {
                    "已有"
                }
            );
        }
        (None, None) => {
            let _ = writeln!(out, "导入完成，但既没有跟踪项也没有候选——这不该发生");
        }
    }
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的载荷已经执行过，没有再次写入。"
        );
    }
    Ok(out)
}

/// `bod tracking import-git`：从已登记仓库读一次真实提交并登记来源身份。
///
/// 与 `tracking import` 的差别：这里不接受调用方声称的对象 ID 或摘要，引用只是定位。
/// 现有 import 不判成员资格，不能当成本命令的授权入口。
fn tracking_import_git(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut key: Option<String> = None;
    let mut project: Option<String> = None;
    let mut connection: Option<String> = None;
    let mut path: Option<std::path::PathBuf> = None;
    let mut git_ref: Option<String> = None;
    let mut title = String::new();
    let mut requirement = String::new();
    let mut owner = String::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--project" => {
                project = Some(flag_arg(flags, index, "--project")?);
                index += 2;
            }
            "--connection" => {
                connection = Some(flag_arg(flags, index, "--connection")?);
                index += 2;
            }
            "--path" => {
                path = Some(std::path::PathBuf::from(flag_arg(flags, index, "--path")?));
                index += 2;
            }
            "--ref" => {
                git_ref = Some(flag_arg(flags, index, "--ref")?);
                index += 2;
            }
            "--title" => {
                title = flag_arg(flags, index, "--title")?;
                index += 2;
            }
            "--requirement" => {
                requirement = flag_arg(flags, index, "--requirement")?;
                index += 2;
            }
            "--owner" => {
                owner = flag_arg(flags, index, "--owner")?;
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err(
                    "tracking import-git 不接受 --as：主体由本机账户确定，命令行上不得自报"
                        .to_string(),
                );
            }
            "--commit" | "--digest" | "--object-type" | "--provider-object-id" => {
                return Err(format!(
                    "tracking import-git 不接受 {}：提交对象与摘要必须从仓库读出，不能由调用方声称",
                    flags[index]
                ));
            }
            other => return Err(format!("tracking import-git 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    let db = db.ok_or_else(|| format!("tracking import-git 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| {
        format!("tracking import-git 需要 --key <幂等键>（重试要落回同一次导入）\n\n{USAGE}")
    })?;
    let project =
        project.ok_or_else(|| format!("tracking import-git 需要 --project <项目>\n\n{USAGE}"))?;
    let connection = connection
        .ok_or_else(|| format!("tracking import-git 需要 --connection <已登记仓库>\n\n{USAGE}"))?;
    let path =
        path.ok_or_else(|| format!("tracking import-git 需要 --path <仓库路径>\n\n{USAGE}"))?;
    let git_ref =
        git_ref.ok_or_else(|| format!("tracking import-git 需要 --ref <引用>\n\n{USAGE}"))?;
    let principal = cli_principal()?;
    let decided_at = decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now_ms()));
    let correlation =
        correlation.unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now_ms()));
    let request = bod_app::git_commit_source::GitCommitImportRequest {
        company_id: company.clone(),
        project_id: project.clone(),
        connection_id: connection,
        path,
        git_ref,
        idempotency_key: key,
        title,
        requirement,
        owner_id: owner,
        actor: principal.clone(),
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
    };

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking import-git 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: company.as_str(),
        actor_id: principal.id.as_str(),
        correlation_id: correlation.as_str(),
        decided_at: decided_at.as_str(),
        project_id: Some(project.as_str()),
    };
    let imported =
        match bod_app::git_commit_source::import_git_commit(&mut store, &request, now_ms()) {
            Ok(imported) => imported,
            Err(err) => {
                let mut message = write_failure(&err, String::new());
                if let Some(note) = trace_write_rejection(
                    &store,
                    bod_app::audit_log::AuditAction::ImportSource,
                    &trace,
                    &err,
                ) {
                    message.push_str(&note);
                }
                return Err(message);
            }
        };

    if json {
        let rendered =
            serde_json::to_string(&imported).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    if let Some(tracking_id) = &imported.tracking_id {
        let _ = writeln!(
            out,
            "跟踪项 {tracking_id}（{}）",
            if imported.created_tracking {
                "新建"
            } else {
                "已有，未新建"
            }
        );
    }
    let _ = writeln!(
        out,
        "来源 {}（{}）",
        imported.source_id.as_deref().unwrap_or("—"),
        if imported.created_source {
            "新建"
        } else {
            "已有，未新建"
        }
    );
    let _ = writeln!(
        out,
        "提交 {}（{}） 内容 sha256 {}",
        imported.object_id, imported.object_format, imported.content_sha256
    );
    let _ = writeln!(out, "外发 {}", imported.outbound);
    if imported.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的载荷已经执行过，没有再次写入。"
        );
    }
    Ok(out)
}

/// `bod tracking link`：给跟踪项补挂一个来源身份或内部工作包（P8 7.5.3 第二条）。
///
/// **谁在什么时候跑它**：操作者在「这条交付对应哪个工作包 / 哪个外部 PR」确定之后补挂。
/// 导入只回答「这件事发生在哪」，`link` 回答「它对应我们哪一段工作」——
/// 两者分开是因为它们常常不是同时知道的：缺陷先到，归属后定。
///
/// **`--expected-version` 必填，不从库里自动读**。这一条看着不友好，但它就是 3.4 的全部：
/// 命令行的「读一次再写」没有原子性，若让本命令自己读当前版本，读和写之间那段窗口里
/// 别人的写入会被静默吞进本次决定——闸门 100% 不会触发，等于把期望版本删了。
/// 所以操作流程是两步：先 `bod tracking --id <跟踪项> --json` 读 `version`，再带上来写。
/// 版本过期是**正常结果**，不是 bug：它的含义是「你按旧状态下的决定在写」。
/// 冲突时错误信息带当前版本，重读一次再提交即可。
///
/// 与前两条命令一样：主体取本机账户（`--as` 明确拒绝），写库走
/// `transaction → append_delivery_link → commit`（`SAVEPOINT` 在里层）。
fn tracking_link(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut source: Option<String> = None;
    let mut work_package: Option<String> = None;
    let mut expected_version: Option<u64> = None;
    let mut targets: Vec<bod_app::delivery_api::TargetRef> = Vec::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--source" => {
                source = Some(flag_arg(flags, index, "--source")?);
                index += 2;
            }
            "--work-package" => {
                work_package = Some(flag_arg(flags, index, "--work-package")?);
                index += 2;
            }
            "--expected-version" => {
                let raw = flag_arg(flags, index, "--expected-version")?;
                // 自增版本号从 1 开始：收到 0 说明调用方在拿「没读过」当默认值。
                let parsed = raw.parse::<u64>().map_err(|_| {
                    format!("--expected-version 需要正整数（当前跟踪项版本），收到 {raw}")
                })?;
                expected_version = Some(parsed);
                index += 2;
            }
            "--target" => {
                targets.push(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            // 同 `import`：`--as` 看起来合理，静默忽略会让调用方以为归属改了。
            "--as" => {
                return Err(
                    "tracking link 不接受 --as：主体由本机账户确定，命令行上不得自报".to_string(),
                );
            }
            other => return Err(format!("tracking link 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    let db = db.ok_or_else(|| format!("tracking link 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking link 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| {
        format!("tracking link 需要 --key <幂等键>（重试要落回同一次追加）\n\n{USAGE}")
    })?;
    let expected_version = expected_version.ok_or_else(|| {
        format!(
            "tracking link 需要 --expected-version <当前版本>：\
             先跑 `bod tracking --id <跟踪项> --json` 读 version。\
             本命令不会替你读——那样读与写之间的写入会被静默吞掉\n\n{USAGE}"
        )
    })?;
    // 二选一交给 `LinkRef::from_options`：它已经区分「都没给」与「都给了」，
    // 在这里重写一遍判断，就等于多一处会与它漂移的规则。
    let link = bod_app::delivery_link::LinkRef::from_options(source, work_package)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;

    let principal = cli_principal()?;
    let linked_by = principal.id.as_str().to_string();
    let now = now_ms();

    let command = bod_app::delivery_link::AppendLinkCommand {
        idempotency_key: key,
        company_id: company.clone(),
        tracking_id: tracking_id.clone(),
        link,
        targets,
        expected_version,
        linked_by,
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking link 打开数据库失败：{err}"))?;
    // 项目留空：本命令只知道跟踪项 ID，项目是事务里才解析出来的。
    // 版本冲突这类拒绝恰恰可能发生在「这条跟踪项不存在」时——为凑一个项目 ID
    // 去读一行刚被判定不能操作的数据，就是拿猜测填审计。
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.linked_by.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: None,
    };
    let outcome =
        match commit_or_rollback(&mut store, |uow| uow.append_delivery_link(&command, now)) {
            Ok(outcome) => outcome,
            Err(err) => {
                // 版本冲突是这条命令**预期会**给出的答案，不是「系统坏了」：
                // 把下一步动作写进提示里，否则它会被当成 bug 报上来。
                let hint = match &err {
                    bod_app::store::StoreError::Link(
                        bod_app::delivery_link::LinkError::VersionConflict { current, .. },
                    ) => format!(
                        "\n当前版本是 {current}。下一步：重跑 `bod tracking --db {} --id {}` \
                     确认状态仍是你以为的那样，再带 --expected-version {current} 重试。",
                        db.display(),
                        tracking_id
                    ),
                    _ => String::new(),
                };
                let mut message = write_failure(&err, hint);
                if let Some(note) = trace_write_rejection(
                    &store,
                    bod_app::audit_log::AuditAction::AppendLink,
                    &trace,
                    &err,
                ) {
                    message.push_str(&note);
                }
                return Err(message);
            }
        };

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "company_id".to_string(),
                serde_json::Value::String(company.clone()),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "跟踪项 {tracking_id}  关联 {}（{}）",
        outcome.link_id,
        if outcome.appended {
            "已追加"
        } else {
            "已存在，未重复写"
        }
    );
    if !outcome.created_targets.is_empty() {
        let _ = writeln!(
            out,
            "新建目标 {} 个：{}",
            outcome.created_targets.len(),
            outcome.created_targets.join(", ")
        );
    }
    let _ = writeln!(out, "版本：{}", outcome.version);
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的命令已经执行过，没有再次写入。\
             版本是当时的版本（{0}），不是现在读到的版本。",
            outcome.version
        );
    } else if !outcome.appended {
        // 纯重复不推进版本（3.4 第 1 条）：说清楚，否则「版本没变」看起来像没生效。
        let _ = writeln!(
            out,
            "关系与目标本来就在，版本没有推进——这不是失败，重复上报不该让别人的期望版本过期。"
        );
    }
    Ok(out)
}

/// `bod tracking observe`：给某个客户目标登记一条观察（P8 7.5.3.3 第三条写入口）。
///
/// **谁在什么时候跑它**：操作者在「客户那边确实发生了什么」确定之后跑——连接器报了
/// 一次部署、现场把版本回滚了、离线安装的回执今天才拿到。它把「发生了什么」记到
/// 时间轴上，与 `import`（这件事在哪）和 `link`（对应我们哪段工作）三件事分开：
/// 三者常常不是同时知道的，合进一个命令就得逼操作者在一个还不知道的时刻填另一个。
///
/// 与 `bod observe` 的区别：那条读的是**宿主自身**的观测读数（队列、预算、交付计数），
/// 只读；这条往**某条交付**的证据时间轴上追加一行。
///
/// **写库的只有宿主**（切片 1 / 5.1）：本命令读描述文件、换会话密钥、把请求交给本机
/// `bod serve`，自己不 `SqliteStore::open`。没有宿主就是 `BOD_HOST_UNAVAILABLE`，
/// 不会退化成直连——「第二把写连接不存在」才叫唯一写者，靠约定禁止不算。
/// 因此 `--db` 与 `--company` 在这里被明确拒绝：库由宿主决定，公司由宿主的本机主体解析。
///
/// 三个判断写在这里，因为它们在命令行上会直接被使用者撞到：
///
/// 1. **`--observed-at` 必填**。业务时间是来源时间，不是入库时间。默认「现在」会让
///    晚到的补录把一周前的部署记成今天，于是「回滚是否晚于部署」翻结论，而且不报错。
/// 2. **没有 `--expected-version`**，也不推进版本。追加事实不是「照着某个状态做的决定」：
///    两个人同时各记一条，两条都该留下。`link` 要版本是因为它改关系集合，这里不改。
/// 3. **没有 `--authorized`**。授权范围是 §34.12 的判定结果；写入口给这个开关，
///    「授权」就变成被审者自己打的勾。未授权的人工补证不会让覆盖变成「已覆盖」，
///    这是安全的一侧——输出里明写，免得操作者以为补证生效了。
fn tracking_observe(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_api::{
        ArtifactRef, DeliveryObservationRequest, DeliveryObservationResponse,
        ObservationKind as ApiObservationKind, SourceRef, TargetRef,
    };
    use bod_app::delivery_tracking::ObservationKind;
    use bod_app::host_client::HostClient;

    let mut descriptor: Option<std::path::PathBuf> = None;
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut targets: Vec<TargetRef> = Vec::new();
    let mut kind: Option<ObservationKind> = None;
    let mut observed_at_raw: Option<String> = None;
    let mut source_kind: Option<&'static str> = None;
    let mut source_ref = String::new();
    let mut source_revision: Option<String> = None;
    let mut artifact_revision: Option<String> = None;
    let mut digest = String::new();
    let mut revision = String::new();
    let mut note = String::new();
    let mut delegation_id: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--descriptor" => {
                descriptor = Some(std::path::PathBuf::from(flag_arg(
                    flags,
                    index,
                    "--descriptor",
                )?));
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--target" => {
                targets.push(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--delegation" => {
                delegation_id = Some(flag_arg(flags, index, "--delegation")?);
                index += 2;
            }
            "--kind" => {
                let raw = flag_arg(flags, index, "--kind")?;
                kind = Some(
                    ObservationKind::parse(&raw)
                        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?,
                );
                index += 2;
            }
            "--observed-at" => {
                observed_at_raw = Some(flag_arg(flags, index, "--observed-at")?);
                index += 2;
            }
            "--source-kind" => {
                let raw = flag_arg(flags, index, "--source-kind")?;
                source_kind = Some(
                    bod_app::delivery_tracking::parse_source_kind(&raw)
                        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?,
                );
                index += 2;
            }
            "--source-ref" => {
                source_ref = flag_arg(flags, index, "--source-ref")?;
                index += 2;
            }
            "--source-revision" => {
                source_revision = Some(flag_arg(flags, index, "--source-revision")?);
                index += 2;
            }
            "--artifact-revision" => {
                artifact_revision = Some(flag_arg(flags, index, "--artifact-revision")?);
                index += 2;
            }
            "--digest" => {
                digest = flag_arg(flags, index, "--digest")?;
                index += 2;
            }
            "--revision" => {
                revision = flag_arg(flags, index, "--revision")?;
                index += 2;
            }
            "--note" => {
                note = flag_arg(flags, index, "--note")?;
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            // 下面三条不是「不支持」，而是「不再由本命令决定」。只说「不支持」会让人
            // 以为换个写法还能用，所以每条都给出替代动作。
            "--db" => {
                return Err(
                    "tracking observe 不再直接打开数据库：写库的只有本机宿主。\n\
                     先运行 `bod serve --db <库>`，再重跑本命令。宿主描述文件默认 \
                     $BOD_HOME/host.endpoint.json，也可以用 --descriptor 指定。"
                        .to_string(),
                );
            }
            "--company" => {
                return Err(
                    "tracking observe 不接受 --company：公司归属由宿主的本机主体解析，\
                     命令行上不得自报（请求体里也没有这个字段）"
                        .to_string(),
                );
            }
            "--as" => {
                return Err(
                    "tracking observe 不接受 --as：主体由宿主所在机器的账户确定，\
                     命令行上不得自报"
                        .to_string(),
                );
            }
            other => return Err(format!("tracking observe 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    // 先在本地把「命令本身写错了」判掉：缺业务时间、坏时间、多目标都不需要宿主参与，
    // 先拒掉就不会让「宿主没起」盖住「命令写错了」——那是最难查的一类误导。
    let tracking_id = tracking_id.ok_or_else(|| {
        format!("tracking observe 需要 --id <跟踪项>（跟踪项由宿主所在库决定）\n\n{USAGE}")
    })?;
    let key = key.ok_or_else(|| {
        format!("tracking observe 需要 --key <幂等键>（重试要落回同一条观察）\n\n{USAGE}")
    })?;
    let kind = kind.ok_or_else(|| {
        format!(
            "tracking observe 需要 --kind deployment|rollback|manual-evidence：\
             部署与回滚是两件不同的事实，没有可以顶替的缺省\n\n{USAGE}"
        )
    })?;
    let observed_at_raw = observed_at_raw.ok_or_else(|| {
        format!(
            "tracking observe 需要 --observed-at <RFC3339>：这条事实是**什么时候**发生的。\
             不默认取现在——晚到的补录不能记成今天\n\n{USAGE}"
        )
    })?;
    if targets.len() != 1 {
        return Err(format!(
            "tracking observe 需要恰好一个 --target（收到 {} 个）：一条事实落在多个客户目标上时，\
             请分多条命令各自登记——按目标各有一份证据才能各自判定\n\n{USAGE}",
            targets.len()
        ));
    }
    let target = targets.remove(0);
    // 本地只做格式校验（不落库、不判定）：坏时间要在连宿主之前被指出来，
    // 而且错误码必须与宿主那边一致，否则同一份输入在两条路径上给两个码。
    bod_app::delivery_observation::parse_observed_at(&observed_at_raw)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;

    let request = DeliveryObservationRequest {
        tracking_id: Some(tracking_id.clone()),
        // 直指跟踪项时该字段不参与反查，留空即可：项目归属由宿主按跟踪项取。
        project_id: String::new(),
        targets: vec![target.clone()],
        artifact: if artifact_revision.is_some() || !digest.trim().is_empty() {
            Some(ArtifactRef {
                artifact_revision: artifact_revision.clone(),
                digest: (!digest.trim().is_empty()).then(|| digest.clone()),
            })
        } else {
            None
        },
        source: SourceRef {
            // 命令行的 `--source-ref` 是「来源引用」文本，不是连接实例 ID；
            // 真正参与落库的是下面显式的 `source_ref`，这里只是让结构不缺字段。
            connection_id: source_ref.clone(),
            // 命令行不声明来源对象类型，也不该猜一个上游对象类（PR / commit / build）。
            // `tracking_id` 直指跟踪项时它不参与身份派生；写 `manual` 表示这条观察由人工录入。
            object_type: "manual".to_string(),
            object_id: None,
            url: None,
            digest: None,
            observed_at: observed_at_raw.clone(),
        },
        // 命令行没有「来源内序号」这个概念：乱序重排是连接器路径的事。
        source_sequence: 1,
        kind: match kind {
            ObservationKind::Deployment => ApiObservationKind::Deployment,
            ObservationKind::Rollback => ApiObservationKind::Rollback,
            ObservationKind::ManualEvidence => ApiObservationKind::ManualEvidence,
        },
        source_kind: source_kind.map(str::to_string),
        revision: revision.clone(),
        source_ref: (!source_ref.trim().is_empty()).then(|| source_ref.clone()),
        source_revision: source_revision.clone(),
        delegation_id: delegation_id.clone(),
        correlation_id: correlation.clone(),
        decided_at: decided_at.clone(),
        note: note.clone(),
        idempotency_key: key.clone(),
    };

    let descriptor = descriptor.unwrap_or_else(bod_app::host_handshake::default_descriptor_path);
    // 连不上宿主就是「没有可写的一方」，不是「库里有问题」：一个码、一句下一步。
    let client = HostClient::attach(&descriptor, HostClient::DEFAULT_TIMEOUT)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let payload = serde_json::to_string(&request).map_err(|err| format!("序列化失败：{err}"))?;
    let (status, body) = client
        .post_json("/api/v1/delivery-observations", &payload)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    if status != 200 {
        return Err(observation_rejection(&body, &tracking_id, &target));
    }
    let outcome: DeliveryObservationResponse = serde_json::from_str(&body)
        .map_err(|err| format!("宿主回执不是合法 JSON：{err}（{body}）"))?;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            // 回执里的 `target_id` 是库里那一行；这里补上操作者刚给的目标身份，
            // 免得读输出的人还得再去查一次 `target_id` 对应哪个客户。
            object.insert(
                "target".to_string(),
                serde_json::json!({
                    "customer_id": target.customer_id,
                    "environment": target.environment,
                    "deployment_unit": target.deployment_unit,
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let source_kind_label =
        source_kind.unwrap_or_else(|| bod_app::delivery_observation::default_source_kind(kind));
    let unit_label = target
        .deployment_unit
        .as_deref()
        .filter(|unit| !unit.is_empty())
        .unwrap_or("整个环境");
    let mut out = String::new();
    let _ = writeln!(out, "宿主 {}（{}）", client.instance_id(), client.address());
    let _ = writeln!(
        out,
        "跟踪项 {tracking_id}  目标 {}（{} / {} / {}）",
        outcome.target_id, target.customer_id, target.environment, unit_label
    );
    let _ = writeln!(
        out,
        "观察 {}（{}，来源 {}）业务时间 {}",
        outcome.observation_id,
        kind.as_str(),
        source_kind_label,
        observed_at_raw
    );
    if outcome.recorded {
        let _ = writeln!(out, "已写入时间轴。");
    } else {
        let _ = writeln!(
            out,
            "同一事实已在库里（同一条观察 ID），本次没有重复写入——\
             重复上报不该让时间线多出一行。"
        );
    }
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的命令已经执行过，返回的是当时的结果。"
        );
    }
    if let Some(correction) = &outcome.correction_id {
        let _ = writeln!(
            out,
            "已追加更正 {correction}：原答复标为失效（覆盖范围 partial，已知下游只到「待通知」）。\
             原答复正文、原证据引用与原时点确认逐字未改。"
        );
    }
    let _ = writeln!(
        out,
        "版本：{}（未推进——追加事实不需要乐观并发闸门，所以也没有 --expected-version）",
        outcome.version
    );
    if kind == ObservationKind::ManualEvidence {
        let _ = writeln!(
            out,
            "授权：authorized={}。授权范围由 §34.12 的主体与目标判定给出，当前未实现；\
             这条补证只会留下 install-receipt-unauthorized，不会让覆盖变成「已覆盖」。",
            outcome.authorized
        );
    }
    Ok(out)
}

/// 宿主拒绝之后能照抄的下一步。
///
/// 业务判定留在宿主（它才知道库里有什么、委任还活不活）；这里只把**稳定码**翻成
/// 命令行的下一个动作。不在客户端重判一遍：两份判定迟早各自演化，而界面上看起来一样。
fn observation_rejection(
    body: &str,
    tracking_id: &str,
    target: &bod_app::delivery_api::TargetRef,
) -> String {
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let code = parsed["error"].as_str().unwrap_or("BOD_HOST_UNEXPECTED");
    let reason = parsed["reason"].as_str().unwrap_or("");
    let target_label = match target.deployment_unit.as_deref() {
        Some(unit) if !unit.is_empty() => {
            format!("{}:{}:{unit}", target.customer_id, target.environment)
        }
        _ => format!("{}:{}", target.customer_id, target.environment),
    };
    let hint = match code {
        "DELIVERY_TARGET_NOT_IN_TRACKING" => format!(
            "\n下一步：先把这个目标挂到跟踪项上——`bod tracking link --id {tracking_id} \
             --key <新键> --expected-version <版本> --target {target_label}`。\
             本命令不会替你建目标：凭一条观察建客户记录，会把笔误变成承诺。"
        ),
        "OBSERVATION_CONNECTOR_WITHOUT_SOURCE" => {
            "\n下一步：要么给 --source-revision <来源修订>（先 `bod sources --db <库>` 找到它），\
             要么用 --source-kind manual 声明这是人工观察。"
                .to_string()
        }
        "DELIVERY_MANUAL_EVIDENCE_WITHOUT_NOTE" => {
            "\n下一步：人工补证要写清授权范围与复验依据，用 --note 给出。\
             空备注的补证不构成证据。"
                .to_string()
        }
        "DELEGATION_NOT_FOUND" => format!(
            "\n下一步：先登记委任——`bod tracking delegate --id {tracking_id} ...`。\
             没有委任就没有持续观察，但一次性补证不需要委任。"
        ),
        "DELEGATION_NOT_ACTIVE" => "\n下一步：这条委任已到期/耗尽/中断。历史观察仍可查；\
             要继续持续观察请用新的 `--key` 登记一条新委任。"
            .to_string(),
        "DELEGATION_PRINCIPAL_REVOKED" => "\n下一步：委任主体已被撤权。先重新授权并登记新委任；\
             不要把一次补证当成恢复持续观察。"
            .to_string(),
        "DELEGATION_TARGET_MISMATCH" => "\n下一步：这条委任不覆盖该目标；为这个目标单独登记委任，\
             不要拿别的客户的授权来记这条观察。"
            .to_string(),
        "BOD_NOT_FOUND" => "\n下一步：这个跟踪项在该宿主的库里不存在（或当前主体看不到）。\
             先 `bod tracking --db <库>` 看有哪些跟踪项。"
            .to_string(),
        "BOD_API_DENIED" => "\n下一步：宿主没有可用的主体或写端口。用本机账户重新启动 \
             `bod serve --db <库>`（主体在装配时读取，不接受请求自报）。"
            .to_string(),
        _ => String::new(),
    };
    let suffix = if reason.is_empty() {
        String::new()
    } else {
        format!("；{reason}")
    };
    format!("宿主拒绝写入（{code}{suffix}）{hint}")
}

/// `bod tracking draft`：装配一份草稿，**不外发**（P8 7.5.3.4）。
///
/// 与 `observe` 一样，它不是「推进状态」，而是往时间轴上加一个可审的对象；
/// 与 `link` 不同，它**没有 `--expected-version`**：草稿不推进跟踪项版本，
/// 两个人同时起草不会互相吞掉决定（版本是给「改关系集合」用的闸门）。
///
/// 证据修订与缺口都不由命令行给出：前者从当前决定性观察派生，后者是事实缺口与
/// 人工补充的并集。让他们自己填，等于让被审者自己写「我依据哪一版」。
///
/// 命令**不判项目成员资格**，与 import/link/observe 同一条已知缺口——
/// `project_members` 没有生产写入者，加了闸门会让所有人（包括该起草的人）都失败。
/// 但 `allowed_actions` 已经把 `draft` 列为成员可见动作：那就是「推荐可做」，
/// 不是「写入侧已放行」，两者不能混为一谈。
fn tracking_draft(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_draft::{CreateDraftCommand, DraftError};
    use bod_app::delivery_tracking::DeliveryError;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut targets: Vec<bod_app::delivery_api::TargetRef> = Vec::new();
    let mut purpose: Option<String> = None;
    let mut recipients: Vec<String> = Vec::new();
    let mut references: Vec<String> = Vec::new();
    let mut gaps: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--target" => {
                targets.push(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--purpose" => {
                purpose = Some(flag_arg(flags, index, "--purpose")?);
                index += 2;
            }
            "--recipient" => {
                recipients.push(flag_arg(flags, index, "--recipient")?);
                index += 2;
            }
            "--reference" => {
                references.push(flag_arg(flags, index, "--reference")?);
                index += 2;
            }
            "--gap" => {
                gaps.push(flag_arg(flags, index, "--gap")?);
                index += 2;
            }
            "--text" => {
                text = flag_arg(flags, index, "--text")?;
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            // 与其余写命令同源：主体由本机账户确定，命令行不得自报。
            "--as" => {
                return Err(
                    "draft 不接受 --as：主体由本机账户确定，自报会让审计归属可被调用方改写。\
                     用运行本命令的 OS 账户区分起草人。"
                        .to_string(),
                );
            }
            other => return Err(format!("tracking draft 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    let db = db.ok_or_else(|| format!("tracking draft 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking draft 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| format!("tracking draft 需要 --key <幂等键>\n\n{USAGE}"))?;
    let purpose = purpose.ok_or_else(|| {
        format!("tracking draft 需要 --purpose <用途>，例如 fixed-notice\n\n{USAGE}")
    })?;
    // 恰好一个目标：一条答复对应一个客户目标；写多个会让判定按目标收窄时出错。
    if targets.len() != 1 {
        return Err(format!(
            "tracking draft 的 --target 必须恰好一个，收到 {} 个。\
             一条事实落在多个目标上时请分条装配，否则打错的目标会被同一份答复顺带覆盖。",
            targets.len()
        ));
    }
    let target = targets.remove(0);

    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let command = CreateDraftCommand {
        idempotency_key: key,
        company_id: company.clone(),
        tracking_id: tracking_id.clone(),
        target: target.clone(),
        purpose,
        recipients,
        references,
        gaps,
        text,
        actor_id,
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
        // 由存储层从当前决定性观察派生；命令行不接受这个字段。
        evidence_revision: String::new(),
    };

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking draft 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: None,
    };
    let outcome =
        match commit_or_rollback(&mut store, |uow| uow.create_delivery_draft(&command, now)) {
            Ok(outcome) => outcome,
            Err(err) => {
                let hint = match &err {
                    bod_app::store::StoreError::Delivery(DeliveryError::TargetNotInTracking {
                        target_id,
                        tracking_id,
                    }) => format!(
                        "\n目标 {target_id} 不在跟踪项 {tracking_id} 里。\
                     下一步：先挂上它——`bod tracking link --db {} --id {} \
                     --key <新键> --expected-version <版本> --target {}:{}`；\
                     本命令不会凭一份草稿替你建客户记录。",
                        db.display(),
                        tracking_id,
                        target.customer_id,
                        target.environment,
                    ),
                    bod_app::store::StoreError::Draft(DraftError::NoEvidence) => format!(
                        "\n下一步：先给这个目标登记一条观察，例如 `bod tracking observe \
                     --id {} --key <新键> --target {}:{} --kind deployment \
                     --observed-at <RFC3339>`（observe 走宿主，不再接受 --db；\
                     没有宿主时先起 `bod serve --db {}`）；没有证据修订就无法在发送时重验。",
                        tracking_id,
                        target.customer_id,
                        target.environment,
                        db.display(),
                    ),
                    bod_app::store::StoreError::Draft(DraftError::RecipientRequired) => {
                        "\n下一步：至少给一个 --recipient <收件人>；没有收件人的草稿不可审。"
                            .to_string()
                    }
                    _ => String::new(),
                };
                let mut message = write_failure(&err, hint);
                if let Some(note) = trace_write_rejection(
                    &store,
                    bod_app::audit_log::AuditAction::CreateDraft,
                    &trace,
                    &err,
                ) {
                    message.push_str(&note);
                }
                return Err(message);
            }
        };

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "company_id".to_string(),
                serde_json::Value::String(company.clone()),
            );
            object.insert(
                "target".to_string(),
                serde_json::json!({
                    "customer_id": target.customer_id,
                    "environment": target.environment,
                    "deployment_unit": target.deployment_unit,
                }),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "草稿 {}  跟踪项 {}  目标 {}  版本 {}",
        outcome.draft_id, outcome.tracking_id, outcome.target_id, outcome.version
    );
    let _ = writeln!(
        out,
        "依据证据修订 {}  草稿修订 {}  状态 {}",
        outcome.evidence_revision, outcome.revision, outcome.status
    );
    let _ = writeln!(out, "起草人 {}", outcome.authored_by);
    let _ = writeln!(out, "规则摘要：\n{}", outcome.summary);
    if outcome.recorded {
        let _ = writeln!(
            out,
            "草稿已保存。**本次没有任何外发或渠道调用**；发送是 `bod tracking send` 的事。"
        );
    } else {
        let _ = writeln!(out, "同 ID 草稿已在库里，本次没有写第二份。");
    }
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一幂等键的命令已经执行过，返回当时的结果。"
        );
    }
    Ok(out)
}

/// `bod tracking send`：受理发送意图（P8 7.5.3.5）。**只登记，不调用渠道。**
///
/// 回传已审的文本修订与证据修订，两者任一与库里/当前事实不一致就拒绝。
/// 授权需求是发布操作人（Release），不是项目成员（Membership）：发送有对外后果。
fn tracking_send(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_send::SendDraftCommand;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut draft_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut revision: Option<u64> = None;
    let mut evidence: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--draft" => {
                draft_id = Some(flag_arg(flags, index, "--draft")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--text-revision" => {
                let text = flag_arg(flags, index, "--text-revision")?;
                revision =
                    Some(text.parse::<u64>().map_err(|_| {
                        format!("--text-revision 需要正整数，收到 {text}\n\n{USAGE}")
                    })?);
                index += 2;
            }
            "--evidence-revision" => {
                evidence = Some(flag_arg(flags, index, "--evidence-revision")?);
                index += 2;
            }
            "--target-channel" => {
                channel = Some(flag_arg(flags, index, "--target-channel")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err(
                    "send 不接受 --as：主体由本机账户确定，自报会让对外动作归属可改写。"
                        .to_string(),
                );
            }
            other => return Err(format!("tracking send 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking send 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking send 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let draft_id =
        draft_id.ok_or_else(|| format!("tracking send 需要 --draft <草稿 ID>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| format!("tracking send 需要 --key <幂等键>\n\n{USAGE}"))?;
    let revision = revision
        .ok_or_else(|| format!("tracking send 需要 --text-revision <已审修订>\n\n{USAGE}"))?;
    let evidence = evidence.ok_or_else(|| {
        format!("tracking send 需要 --evidence-revision <已审证据修订>\n\n{USAGE}")
    })?;
    let channel = channel
        .ok_or_else(|| format!("tracking send 需要 --target-channel <渠道标识>\n\n{USAGE}"))?;
    // 对账结果不在这里提供：发送永不写送达结论。

    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let command = SendDraftCommand {
        idempotency_key: key,
        company_id: company.clone(),
        tracking_id: tracking_id.clone(),
        draft_id: draft_id.clone(),
        text_revision: revision,
        evidence_revision: evidence.clone(),
        target_channel: channel.clone(),
        actor_id: actor_id.clone(),
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking send 打开数据库失败：{err}"))?;
    let facts = store.stage_facts(&company, &principal.id).map_err(|err| {
        format!(
            "授权事实装配失败（{}）：{}\n\n下一步：发送需要发布操作人授权；\\
             名单无生产写入者，先在 release_operators 里登记本机主体。",
            err.as_code(),
            err.explain()
        )
    })?;
    // 项目留空：发送只带跟踪项 ID。意图登记成功时项目由事务解析，拒绝时也未必解析成功。
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: None,
    };
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        // 注意顺序：受理前证据失效时，存储层已经把草稿转待重审并记了审计。
        // 必须先提交这份状态变更，再把拒绝呈现给调用方——在 `map_err` 里提前返回
        // 会让 UnitOfWork 走析构回滚，把「已转待重审」变成「什么都没发生」。
        //
        // 提交之后再补拒绝审计，于是「证据失效」会留两行：`block-send`（allowed，
        // 记状态变更发生了）与 `send-draft`（denied，记这次请求被拒）。两件事不合并——
        // 把拒绝写成 allowed，拒绝率统计就再也读不出来了。
        let attempted = uow.send_delivery_draft(&command, &facts, now);
        uow.commit().map_err(|err| format!("提交失败：{err}"))?;
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            use bod_app::delivery_send::SendError;
            let hint = match &err {
                bod_app::store::StoreError::Send(SendError::NotReleaseOperator) => {
                    format!(
                        "\n下一步：本机主体 {actor_id} 不在 {company} 的发布操作人名单里；\
                     写入侧按 Release 判定，项目成员身份不够。"
                    )
                }
                bod_app::store::StoreError::Send(SendError::EvidenceChanged { .. }) => {
                    "\n下一步：证据已变，旧草稿已转待重审。重新登记观察并重新装配、审签草稿。"
                        .to_string()
                }
                bod_app::store::StoreError::Send(SendError::DraftNotFound(_)) => {
                    "\n下一步：用 `bod tracking --db <path> --id <跟踪项> --json` 查草稿；\
                     草稿 ID 由 draft 命令返回。"
                        .to_string()
                }
                bod_app::store::StoreError::Send(SendError::RevisionMismatch { .. })
                | bod_app::store::StoreError::Send(SendError::EvidenceMismatch { .. }) => {
                    "\n下一步：回传草稿里实际存的 text_revision 与 evidence_revision；\
                     发送命令不能替你改这两项。"
                        .to_string()
                }
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::SendDraft,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };
    let _ = db;

    if json {
        let mut value =
            serde_json::to_value(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        if let Some(object) = value.as_object_mut() {
            object.insert(
                "company_id".to_string(),
                serde_json::Value::String(company.clone()),
            );
            object.insert(
                "tracking_id".to_string(),
                serde_json::Value::String(tracking_id.clone()),
            );
        }
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "发送意图 {}  草稿 {}  文本修订 {}",
        outcome.send_intent_id, outcome.draft_id, outcome.text_revision
    );
    let _ = writeln!(
        out,
        "依据证据修订 {}  渠道 {}  状态 {}",
        outcome.evidence_revision, outcome.target_channel, outcome.status
    );
    let _ = writeln!(
        out,
        "送达状态 unknown：本次只登记意图，**没有渠道调用、没有外发**；渠道结果要另查。"
    );
    if outcome.replayed {
        let _ = writeln!(out, "本次是重放：返回首次受理的结果，没有第二个意图。");
    }
    Ok(out)
}

/// `bod tracking dispatch`：受理制品分发意图（P10 2.1）。只登记六项绑定，不外调。
fn tracking_dispatch(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_dispatch::{AcceptDispatchCommand, NewDispatch};

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut target_id: Option<String> = None;
    let mut project_id: Option<String> = None;
    let mut artifact_revision: Option<String> = None;
    let mut verdict: Option<String> = None;
    let mut verdict_evidence: Option<String> = None;
    let mut channel: Option<String> = None;
    let mut dest_environment: Option<String> = None;
    let mut dest_identity: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--target" => {
                target_id = Some(flag_arg(flags, index, "--target")?);
                index += 2;
            }
            "--project" => {
                project_id = Some(flag_arg(flags, index, "--project")?);
                index += 2;
            }
            "--artifact-revision" => {
                artifact_revision = Some(flag_arg(flags, index, "--artifact-revision")?);
                index += 2;
            }
            "--verdict" => {
                verdict = Some(flag_arg(flags, index, "--verdict")?);
                index += 2;
            }
            "--verdict-evidence" => {
                verdict_evidence = Some(flag_arg(flags, index, "--verdict-evidence")?);
                index += 2;
            }
            "--channel" => {
                channel = Some(flag_arg(flags, index, "--channel")?);
                index += 2;
            }
            "--dest-environment" => {
                dest_environment = Some(flag_arg(flags, index, "--dest-environment")?);
                index += 2;
            }
            "--dest-identity" => {
                dest_identity = Some(flag_arg(flags, index, "--dest-identity")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err(
                    "dispatch 不接受 --as：主体由本机账户确定，自报会让对外动作归属可改写。"
                        .to_string(),
                );
            }
            other => return Err(format!("tracking dispatch 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking dispatch 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking dispatch 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let target_id =
        target_id.ok_or_else(|| format!("tracking dispatch 需要 --target <目标 ID>\n\n{USAGE}"))?;
    let project_id =
        project_id.ok_or_else(|| format!("tracking dispatch 需要 --project <项目>\n\n{USAGE}"))?;
    let artifact_revision = artifact_revision.ok_or_else(|| {
        format!("tracking dispatch 需要 --artifact-revision <已接受制品版本>\n\n{USAGE}")
    })?;
    let verdict =
        verdict.ok_or_else(|| format!("tracking dispatch 需要 --verdict <当前判定>\n\n{USAGE}"))?;
    let verdict_evidence = verdict_evidence.ok_or_else(|| {
        format!("tracking dispatch 需要 --verdict-evidence <判定依据的证据修订>\n\n{USAGE}")
    })?;
    let channel =
        channel.ok_or_else(|| format!("tracking dispatch 需要 --channel <获准通道>\n\n{USAGE}"))?;
    let dest_environment = dest_environment
        .ok_or_else(|| format!("tracking dispatch 需要 --dest-environment <环境>\n\n{USAGE}"))?;
    let dest_identity = dest_identity
        .ok_or_else(|| format!("tracking dispatch 需要 --dest-identity <部署身份>\n\n{USAGE}"))?;

    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let command = AcceptDispatchCommand {
        dispatch: NewDispatch {
            company_id: company.clone(),
            project_id: project_id.clone(),
            tracking_id: tracking_id.clone(),
            target_id: target_id.clone(),
            artifact_revision: artifact_revision.clone(),
            verdict: verdict.clone(),
            verdict_evidence_revision: verdict_evidence.clone(),
            channel: channel.clone(),
            dest_environment: dest_environment.clone(),
            dest_identity: dest_identity.clone(),
            actor_id: actor_id.clone(),
        },
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking dispatch 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: command.dispatch.company_id.as_str(),
        actor_id: command.dispatch.actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: Some(command.dispatch.project_id.as_str()),
    };
    // 2.4：拒绝必须先回滚业务事务，再在事务外 `trace_write_rejection`。
    let outcome = match commit_or_rollback(&mut store, |uow| {
        uow.accept_delivery_dispatch(&command, now)
    }) {
        Ok(outcome) => outcome,
        Err(err) => {
            let hint = match &err {
                bod_app::store::StoreError::Dispatch(
                    bod_app::delivery_dispatch::DispatchError::ArtifactNotAccepted { .. },
                ) => "\n下一步：先接受该制品版本，再带着同一修订来分发。".to_string(),
                bod_app::store::StoreError::Dispatch(
                    bod_app::delivery_dispatch::DispatchError::VerdictMissing { .. }
                    | bod_app::delivery_dispatch::DispatchError::VerdictMismatch { .. },
                ) => {
                    "\n下一步：用 `bod tracking --db <path> --id <跟踪项> --json` 读当前判定再回传。"
                        .to_string()
                }
                bod_app::store::StoreError::Dispatch(
                    bod_app::delivery_dispatch::DispatchError::TargetUnauthorized { .. }
                    | bod_app::delivery_dispatch::DispatchError::ApprovalRequired { .. }
                    | bod_app::delivery_dispatch::DispatchError::PolicyMissing { .. },
                ) => "\n下一步：由项目负责人授予该目的地（必要时留下逐次批准）后再受理。".to_string(),
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::CreateDispatch,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };

    if json {
        let value = serde_json::json!({
            "dispatch_id": outcome.dispatch_id,
            "company_id": company,
            "project_id": outcome.project_id,
            "tracking_id": outcome.tracking_id,
            "target_id": outcome.target_id,
            "artifact_revision": outcome.artifact_revision,
            "verdict": outcome.verdict,
            "verdict_evidence_revision": outcome.verdict_evidence_revision,
            "channel": outcome.channel,
            "dest_environment": outcome.dest_environment,
            "dest_identity": outcome.dest_identity,
            "replayed": outcome.replayed,
            "delivery_status": "unknown",
        });
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "分发意图 {}  目标 {}  制品 {}",
        outcome.dispatch_id, outcome.target_id, outcome.artifact_revision
    );
    let _ = writeln!(
        out,
        "判定 {}  通道 {}  目的地 {}:{}",
        outcome.verdict, outcome.channel, outcome.dest_environment, outcome.dest_identity
    );
    let _ = writeln!(
        out,
        "送达状态 unknown：本次只登记意图，**没有渠道调用、没有外发**。"
    );
    if outcome.replayed {
        let _ = writeln!(
            out,
            "本次是重放：同一组绑定返回首次受理的结果，没有第二行。"
        );
    }
    Ok(out)
}

/// `bod tracking dispatch-check`：出站前按原绑定重验（P10 2.2）。不外发。
fn tracking_dispatch_check(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_dispatch::RecheckDispatchCommand;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut dispatch_id: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--dispatch" => {
                dispatch_id = Some(flag_arg(flags, index, "--dispatch")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => {
                return Err(format!(
                    "tracking dispatch-check 不支持参数 {other}\n\n{USAGE}"
                ));
            }
        }
    }
    let db =
        db.ok_or_else(|| format!("tracking dispatch-check 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let dispatch_id = dispatch_id
        .ok_or_else(|| format!("tracking dispatch-check 需要 --dispatch <分发意图>\n\n{USAGE}"))?;
    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking dispatch-check 打开数据库失败：{err}"))?;
    let correlation_id =
        correlation.unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now));
    let decided_at = decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now));
    let command = RecheckDispatchCommand {
        company_id: company.clone(),
        dispatch_id: dispatch_id.clone(),
        actor_id: actor_id.clone(),
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        let attempted = uow.recheck_delivery_dispatch(&command, now);
        uow.commit().map_err(|err| format!("提交失败：{err}"))?;
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            let note = if err.as_code() == Some(bod_app::delivery_dispatch::BLOCKED_CODE) {
                None
            } else {
                trace_write_rejection(
                    &store,
                    bod_app::audit_log::AuditAction::BlockDispatch,
                    &RejectionTrace {
                        company_id: &company,
                        actor_id: &actor_id,
                        correlation_id: &correlation_id,
                        decided_at: &decided_at,
                        project_id: None,
                    },
                    &err,
                )
            };
            let mut message = write_failure(
                &err,
                "\n下一步：分发意图已转待复核、仍可查；核对通道策略或当前判定后再重新受理。\
                     不要重发旧意图。"
                    .to_string(),
            );
            if let Some(note) = note {
                message.push_str(&note);
            }
            return Err(message);
        }
    };
    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "分发意图 {}  重验通过 {}",
        outcome.dispatch_id, outcome.ready
    );
    let _ = writeln!(out, "{}", outcome.note);
    Ok(out)
}

/// `bod tracking deploy-correct`：受理部署纠正意图（P11 2.2 / MP-T6）。只登记，不外发。
///
/// 与 `tracking correct`（P8 答复更正）是两条命令：那边改的是「发给客户的答复」，
/// 绑发送意图与替代草稿；这边是「已落到环境的部署要回滚或重部署」，绑原分发行、
/// 要独立授权，原行只被引用不被改写（design D3）。
///
/// 安装点接受的四项输入**刻意很少**：原动作、获准修订、授权、幂等键。目标与目的地
/// 由原动作决定，不接受调用方另填——MP-T6 要防的正是「纠正时把东西投到另一个地方」。
fn tracking_deploy_correct(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_deploy_correction::{AcceptDeployCorrectionCommand, NewDeployCorrection};

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut original: Option<String> = None;
    let mut revision: Option<String> = None;
    let mut grant: Option<String> = None;
    let mut approval: Option<String> = None;
    let mut key: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--dispatch" => {
                original = Some(flag_arg(flags, index, "--dispatch")?);
                index += 2;
            }
            "--revision" => {
                revision = Some(flag_arg(flags, index, "--revision")?);
                index += 2;
            }
            "--grant" => {
                grant = Some(flag_arg(flags, index, "--grant")?);
                index += 2;
            }
            "--approval" => {
                approval = Some(flag_arg(flags, index, "--approval")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err(
                    "deploy-correct 不接受 --as：纠正的请求人由本机账户确定，自报会让这次部署的\
                     归属可改写。"
                        .to_string(),
                );
            }
            "--target" | "--dest-environment" | "--dest-identity" => {
                return Err(
                    "deploy-correct 不接受目标或目的地参数：纠正只能针对原动作的那个目标与\
                     目的地，另行指定就等于把纠正变成一次新分发。"
                        .to_string(),
                );
            }
            other => {
                return Err(format!(
                    "tracking deploy-correct 不支持参数 {other}\n\n{USAGE}"
                ));
            }
        }
    }
    let db =
        db.ok_or_else(|| format!("tracking deploy-correct 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let original = original.ok_or_else(|| {
        format!("tracking deploy-correct 需要 --dispatch <原分发意图>\n\n{USAGE}")
    })?;
    let revision = revision
        .ok_or_else(|| format!("tracking deploy-correct 需要 --revision <获准修订>\n\n{USAGE}"))?;
    let grant = grant
        .ok_or_else(|| format!("tracking deploy-correct 需要 --grant <部署授予>\n\n{USAGE}"))?;
    let key =
        key.ok_or_else(|| format!("tracking deploy-correct 需要 --key <幂等键>\n\n{USAGE}"))?;

    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let command = AcceptDeployCorrectionCommand {
        correction: NewDeployCorrection {
            company_id: company.clone(),
            original_dispatch_id: original.clone(),
            approved_revision: revision.clone(),
            grant_id: grant.clone(),
            approval_id: approval.clone(),
            idempotency_key: key.clone(),
            requested_by: actor_id.clone(),
        },
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking deploy-correct 打开数据库失败：{err}"))?;
    // 拒绝留痕要挂到项目上，但拒绝发生时原动作可能根本不存在——那时 `None` 是事实。
    let project = store
        .dispatch_project_of(company.as_str(), original.as_str())
        .map_err(|err| format!("tracking deploy-correct 读原动作失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: company.as_str(),
        actor_id: actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: project.as_deref(),
    };
    let outcome = match commit_or_rollback(&mut store, |uow| {
        uow.accept_deploy_correction(&command, now)
    }) {
        Ok(outcome) => outcome,
        Err(err) => {
            use bod_app::delivery_deploy_correction::DeployCorrectionError as Dce;
            let hint = match &err {
                bod_app::store::StoreError::DeployCorrection(Dce::OriginalOutcomeUnknown {
                    ..
                }) => "\n下一步：先用回执或环境证据确认这次分发到底有没有落地；对账完成前既不要重发，也不要另起纠正。"
                    .to_string(),
                bod_app::store::StoreError::DeployCorrection(Dce::OriginalNotFound {
                    ..
                }) => "\n下一步：核对 --dispatch 是否抄错；该跟踪项的分发记录可用 `bod tracking versions` 查看。"
                    .to_string(),
                bod_app::store::StoreError::DeployCorrection(Dce::RevisionNotAccepted {
                    ..
                }) => "\n下一步：先接受该制品版本（验收记录未被取代），再带着同一修订来纠正。"
                    .to_string(),
                bod_app::store::StoreError::DeployCorrection(
                    Dce::GrantNotLive { .. }
                    | Dce::ApprovalRequired { .. }
                    | Dce::ApprovalNotOfGrant { .. }
                    | Dce::PolicyMissing { .. }
                    | Dce::PolicyDisabled { .. },
                ) => "\n下一步：由项目负责人为该目的地补一条当前有效的授予（必要时留下逐次批准）后再提交。"
                    .to_string(),
                bod_app::store::StoreError::DeployCorrection(Dce::IdempotencyConflict {
                    ..
                }) => "\n下一步：重放请原样重提；要改内容就换 --key。".to_string(),
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::CreateDeployCorrection,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };

    if json {
        let value = serde_json::json!({
            "correction_id": outcome.correction_id,
            "company_id": outcome.company_id,
            "project_id": outcome.project_id,
            "tracking_id": outcome.tracking_id,
            "target_id": outcome.target_id,
            "original_dispatch_id": outcome.original_dispatch_id,
            "approved_revision": outcome.approved_revision,
            "grant_id": outcome.grant_id,
            "approval_id": outcome.approval_id,
            "dest_environment": outcome.dest_environment,
            "dest_identity": outcome.dest_identity,
            "replayed": outcome.replayed,
            "outbound": "none",
        });
        let rendered = serde_json::to_string(&value).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "纠正 {}  原分发 {}  目标 {}",
        outcome.correction_id, outcome.original_dispatch_id, outcome.target_id
    );
    let _ = writeln!(
        out,
        "获准修订 {}  目的地 {}:{}",
        outcome.approved_revision, outcome.dest_environment, outcome.dest_identity
    );
    let _ = writeln!(
        out,
        "{}",
        if outcome.replayed {
            "同一幂等键重放：未新增行，原分发行也未改写。"
        } else {
            "已登记纠正意图：原分发行未被改写；本次未外发，落地与否要看环境证据。"
        }
    );
    Ok(out)
}

/// `bod tracking upload`：把已审草稿正文写入已登记的本地目录。
/// 受理是 `send`；本命令才外调。结果未知不得再写。
fn tracking_upload(flags: &[String]) -> Result<String, String> {
    use bod_app::file_upload_channel::{FileUploadRequest, upload_file};

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut project: Option<String> = None;
    let mut connection: Option<String> = None;
    let mut path: Option<std::path::PathBuf> = None;
    let mut intent: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--project" => {
                project = Some(flag_arg(flags, index, "--project")?);
                index += 2;
            }
            "--connection" => {
                connection = Some(flag_arg(flags, index, "--connection")?);
                index += 2;
            }
            "--path" => {
                path = Some(std::path::PathBuf::from(flag_arg(flags, index, "--path")?));
                index += 2;
            }
            "--intent" => {
                intent = Some(flag_arg(flags, index, "--intent")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err(
                    "tracking upload 不接受 --as：主体由本机账户确定，自报会让外发归属可改写。"
                        .to_string(),
                );
            }
            "--digest" | "--commit" => {
                return Err(
                    "tracking upload 不接受调用方声称的摘要：必须由写出后读回得到。".to_string(),
                );
            }
            other => return Err(format!("tracking upload 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking upload 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let project =
        project.ok_or_else(|| format!("tracking upload 需要 --project <项目>\n\n{USAGE}"))?;
    let connection = connection
        .ok_or_else(|| format!("tracking upload 需要 --connection <已登记渠道>\n\n{USAGE}"))?;
    let path =
        path.ok_or_else(|| format!("tracking upload 需要 --path <目的地目录>\n\n{USAGE}"))?;
    let intent =
        intent.ok_or_else(|| format!("tracking upload 需要 --intent <发送意图>\n\n{USAGE}"))?;
    let principal = cli_principal()?;
    let now = now_ms();
    let correlation_id =
        correlation.unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now));
    let decided_at = decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now));
    let request = FileUploadRequest {
        company_id: company.clone(),
        project_id: project.clone(),
        channel_id: connection,
        path,
        intent_id: intent,
        actor: principal.clone(),
        correlation_id: correlation_id.clone(),
        decided_at: decided_at.clone(),
    };
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking upload 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: request.company_id.as_str(),
        actor_id: principal.id.as_str(),
        correlation_id: correlation_id.as_str(),
        decided_at: decided_at.as_str(),
        project_id: Some(project.as_str()),
    };
    let receipt = match upload_file(&mut store, &request, now) {
        Ok(receipt) => receipt,
        Err(err) => {
            let hint = match err.as_code() {
                Some("FILE_UPLOAD_UNKNOWN_NO_RESEND") => {
                    "\n下一步：先 `bod tracking send-reconcile --result unknown|not-dispatched`，不要再 upload。"
                        .to_string()
                }
                Some("FILE_UPLOAD_UNAUTHORIZED") => {
                    format!(
                        "\n下一步：本机主体 {} 不在发布操作人名单里。",
                        principal.id.as_str()
                    )
                }
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            let note = if err.as_code() == Some(bod_app::delivery_send::BLOCKED_CODE) {
                None
            } else {
                trace_write_rejection(
                    &store,
                    bod_app::audit_log::AuditAction::UploadFile,
                    &trace,
                    &err,
                )
            };
            if let Some(note) = note {
                message.push_str(&note);
            }
            return Err(message);
        }
    };
    if json {
        let rendered =
            serde_json::to_string(&receipt).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "发送意图 {}  渠道 {}  文件 {}  sha256 {}",
        receipt.send_intent_id, receipt.channel_id, receipt.dest_file, receipt.content_sha256
    );
    let _ = writeln!(
        out,
        "外调 {}  状态 {}",
        receipt.outbound_calls, receipt.delivery_status
    );
    if receipt.replayed {
        let _ = writeln!(out, "本次是重放：已有回执，没有再次写入。");
    }
    Ok(out)
}

/// `bod tracking send-check`：出站工作者的重验点，**不执行外发**。
/// 重验通过只表示可以进入渠道；真实文件上传走 `bod tracking upload`。
fn tracking_send_check(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut intent: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--intent" => {
                intent = Some(flag_arg(flags, index, "--intent")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("tracking send-check 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking send-check 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let intent =
        intent.ok_or_else(|| format!("tracking send-check 需要 --intent <发送意图>\n\n{USAGE}"))?;
    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking send-check 打开数据库失败：{err}"))?;
    let facts = store
        .stage_facts(&company, &principal.id)
        .map_err(|err| format!("授权事实装配失败（{}）：{}", err.as_code(), err.explain()))?;
    // 链 ID 与时刻先算成 String：拒绝留痕要用同一份，`unwrap_or_else` 就地消费掉
    // `Option` 之后，事后补审计就只能另起一个 ID——那会把一次动作劈成两件。
    let correlation_id =
        correlation.unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now));
    let decided_at = decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now));
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        // 与受理点同理：阻断时状态变更先提交，再返回错误。
        let attempted = uow.recheck_send_intent(
            &company,
            &intent,
            &facts,
            &actor_id,
            &correlation_id,
            &decided_at,
            now,
        );
        uow.commit().map_err(|err| format!("提交失败：{err}"))?;
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            // 阻断路径已在同一段已提交事务里写过 `block-send` 审计（带真实原因），
            // 这里再补一条 `denied` 会把一次阻断记成两条。只有**零写入**的拒绝
            // （意图不存在、状态本就不适用）才需要补留痕。
            let note = if err.as_code() == Some(bod_app::delivery_send::BLOCKED_CODE) {
                None
            } else {
                trace_write_rejection(
                    &store,
                    bod_app::audit_log::AuditAction::BlockSend,
                    &RejectionTrace {
                        company_id: &company,
                        actor_id: &actor_id,
                        correlation_id: &correlation_id,
                        decided_at: &decided_at,
                        // 走到这里还没读到跟踪项：项目范围如实留空。
                        project_id: None,
                    },
                    &err,
                )
            };
            let mut message = write_failure(
                &err,
                "\n下一步：意图与草稿已转待重审、仍可查；核对差异后重新审签。\
                     不要重发旧意图。"
                    .to_string(),
            );
            if let Some(note) = note {
                message.push_str(&note);
            }
            return Err(message);
        }
    };
    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "发送意图 {}  重验通过 {}",
        outcome.send_intent_id, outcome.ready
    );
    let _ = writeln!(out, "{}", outcome.note);
    Ok(out)
}

/// `bod tracking send-reconcile`：回包丢失后的对账登记，不推断送达。
fn tracking_send_reconcile(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_send::ReconcileResult;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut intent: Option<String> = None;
    let mut result: Option<ReconcileResult> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--intent" => {
                intent = Some(flag_arg(flags, index, "--intent")?);
                index += 2;
            }
            "--result" => {
                let text = flag_arg(flags, index, "--result")?;
                result =
                    Some(ReconcileResult::parse(&text).map_err(|err| {
                        format!("{}（{}）\n\n{USAGE}", err.explain(), err.code())
                    })?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => {
                return Err(format!(
                    "tracking send-reconcile 不支持参数 {other}\n\n{USAGE}"
                ));
            }
        }
    }
    let db =
        db.ok_or_else(|| format!("tracking send-reconcile 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let intent = intent
        .ok_or_else(|| format!("tracking send-reconcile 需要 --intent <发送意图>\n\n{USAGE}"))?;
    let result = result.ok_or_else(|| {
        format!("tracking send-reconcile 需要 --result unknown|not-dispatched\n\n{USAGE}")
    })?;
    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking send-reconcile 打开数据库失败：{err}"))?;
    let correlation_id =
        correlation.unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now));
    let decided_at = decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now));
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        let attempted = uow.reconcile_send_intent(
            &company,
            &intent,
            result,
            &actor_id,
            &correlation_id,
            &decided_at,
            now,
        );
        match attempted {
            Ok(_) => {
                uow.commit().map_err(|err| format!("提交失败：{err}"))?;
            }
            // 对账被拒时一行都没写：让 `uow` 析构回滚，再在事务之外补留痕。
            Err(_) => drop(uow),
        }
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            let note = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::ReconcileSend,
                &RejectionTrace {
                    company_id: &company,
                    actor_id: &actor_id,
                    correlation_id: &correlation_id,
                    decided_at: &decided_at,
                    // 对账被拒多半是「意图不存在」：项目范围无从得知，如实留空。
                    project_id: None,
                },
                &err,
            );
            let mut message = write_failure(&err, String::new());
            if let Some(note) = note {
                message.push_str(&note);
            }
            return Err(message);
        }
    };
    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "发送意图 {}  对账 {}",
        outcome.send_intent_id, outcome.result
    );
    let _ = writeln!(out, "意图状态 {}  送达状态 unknown", outcome.intent_status);
    let _ = writeln!(out, "{}", outcome.note);
    Ok(out)
}

/// `bod tracking correct`：追加更正对象（P8 7.2.1）。
///
/// **谁在什么时候跑它**：原先那版答复的依据被撤回、或需要用新答复替代旧答复时，
/// 本机操作者用它留下一条独立更正记录。它不是「重发」，也不是「改草稿」：
/// 原答复、原证据引用、原时点确认全部保留。
///
/// 刻意不提供 `--coverage`：覆盖范围由系统判定。仓里没有渠道登记表，
/// 一份下游列表不能证明穷举，所以当前恒 `partial`——调用方说「已全部通知」无效。
/// 也不提供投递动作：没有渠道适配器时写「已送达」就是造数据。
fn tracking_correct(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_correction::{
        CorrectionError, CorrectionOperation, CreateCorrectionCommand,
    };

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut previous: Option<String> = None;
    let mut operation: Option<CorrectionOperation> = None;
    let mut reason: Option<String> = None;
    let mut replacement = String::new();
    let mut targets: Vec<bod_app::delivery_api::TargetRef> = Vec::new();
    let mut downstreams: Vec<String> = Vec::new();
    let mut downstream_open = false;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--previous" => {
                previous = Some(flag_arg(flags, index, "--previous")?);
                index += 2;
            }
            "--operation" => {
                let text = flag_arg(flags, index, "--operation")?;
                operation = Some(CorrectionOperation::parse(&text).ok_or_else(|| {
                    format!("--operation 只接受 withdraw 或 supersede，收到 {text}")
                })?);
                index += 2;
            }
            "--reason" => {
                reason = Some(flag_arg(flags, index, "--reason")?);
                index += 2;
            }
            "--replacement" => {
                replacement = flag_arg(flags, index, "--replacement")?;
                index += 2;
            }
            "--target" => {
                targets.push(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--downstream" => {
                downstreams.push(flag_arg(flags, index, "--downstream")?);
                index += 2;
            }
            "--downstream-open" => {
                downstream_open = true;
                index += 1;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err(
                    "correct 不接受 --as：主体由本机账户确定，自报会让更正归属可改写。".to_string(),
                );
            }
            other => return Err(format!("tracking correct 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking correct 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking correct 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| format!("tracking correct 需要 --key <幂等键>\n\n{USAGE}"))?;
    let previous = previous
        .ok_or_else(|| format!("tracking correct 需要 --previous <发送意图>\n\n{USAGE}"))?;
    let operation =
        operation.ok_or_else(|| format!("tracking correct 需要 --operation\n\n{USAGE}"))?;
    let reason =
        reason.ok_or_else(|| format!("tracking correct 需要 --reason <原因>\n\n{USAGE}"))?;

    let principal = cli_principal()?;
    let actor_id = principal.id.as_str().to_string();
    let now = now_ms();
    let command = CreateCorrectionCommand {
        idempotency_key: key,
        company_id: company.clone(),
        tracking_id: tracking_id.clone(),
        previous_send_intent_id: previous,
        operation,
        reason,
        affected: targets,
        replacement_draft_id: replacement,
        known_downstreams: downstreams,
        downstreams_open: downstream_open,
        actor_id,
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking correct 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: None,
    };
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        let attempted = uow.create_delivery_correction(&command, now);
        uow.commit().map_err(|err| format!("提交失败：{err}"))?;
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            let hint = match &err {
                bod_app::store::StoreError::Correction(
                    CorrectionError::PreviousNotFound(_),
                ) => "\n下一步：--previous 必须是 `bod tracking send` 返回的 send_intent_id，且属于这条跟踪项。".to_string(),
                bod_app::store::StoreError::Correction(
                    CorrectionError::ReplacementNotFound(_),
                ) => "\n下一步：supersede 的 --replacement 必须是同一跟踪项下 `bod tracking draft` 产出的草稿 ID。".to_string(),
                bod_app::store::StoreError::Correction(
                    CorrectionError::TargetNotFound(_),
                ) => "\n下一步：先用 `bod tracking link` 把该客户目标挂到这条跟踪项；更正不会凭空建客户记录。".to_string(),
                bod_app::store::StoreError::Correction(
                    CorrectionError::SupersedeNeedsReplacement,
                ) => "\n下一步：supersede 必须给 --replacement；只要撤回请用 --operation withdraw。".to_string(),
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::CreateCorrection,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };

    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "更正 {}  跟踪项 {}  操作 {}",
        outcome.correction_id, outcome.tracking_id, outcome.operation
    );
    let _ = writeln!(
        out,
        "被更正意图 {}  覆盖 {}  状态 {}",
        outcome.previous_send_intent_id, outcome.coverage, outcome.status
    );
    let _ = writeln!(
        out,
        "受影响目标 {}  已知下游 {}（均为待通知，未尝试投递）",
        outcome.affected_count, outcome.downstream_count
    );
    if outcome.replayed {
        let _ = writeln!(out, "幂等重放：返回首次执行结果，未新增记录。");
    }
    Ok(out)
}

/// 登记一条持续观察委任（P8 7.3.1）。
///
/// 六要素缺一不可：目标、期限、频率、预算、允许动作、停止条件。缺委任时
/// `tracking observe --delegation` 无从启动；一次性补证不需要委任，也不该被这条闸门挡住。
/// 被委任主体由 `--principal` 明写（这是委任的内容），而记录人仍由本机账户确定。
fn tracking_delegate(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_delegation::CreateDelegationCommand;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut tracking_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut target: Option<bod_app::delivery_api::TargetRef> = None;
    let mut principal: Option<String> = None;
    let mut expires_at_raw: Option<String> = None;
    let mut frequency_secs: Option<i64> = None;
    let mut budget: Option<i64> = None;
    let mut allowed_actions: Vec<String> = Vec::new();
    let mut stop_conditions: Vec<String> = Vec::new();
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--id" => {
                tracking_id = Some(flag_arg(flags, index, "--id")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--target" => {
                if target.is_some() {
                    return Err(
                        "delegate 只接受一个 --target：一条委任对应一个客户目标".to_string()
                    );
                }
                target = Some(parse_target(&flag_arg(flags, index, "--target")?)?);
                index += 2;
            }
            "--principal" => {
                principal = Some(flag_arg(flags, index, "--principal")?);
                index += 2;
            }
            "--expires-at" => {
                expires_at_raw = Some(flag_arg(flags, index, "--expires-at")?);
                index += 2;
            }
            "--frequency-secs" => {
                frequency_secs = Some(
                    flag_arg(flags, index, "--frequency-secs")?
                        .parse::<i64>()
                        .map_err(|err| format!("--frequency-secs 必须是整数秒：{err}"))?,
                );
                index += 2;
            }
            "--budget" => {
                budget = Some(
                    flag_arg(flags, index, "--budget")?
                        .parse::<i64>()
                        .map_err(|err| format!("--budget 必须是整数条数：{err}"))?,
                );
                index += 2;
            }
            "--allowed-action" => {
                allowed_actions.push(flag_arg(flags, index, "--allowed-action")?);
                index += 2;
            }
            "--stop-condition" => {
                stop_conditions.push(flag_arg(flags, index, "--stop-condition")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err("delegate 不接受 --as：记录人由本机账户确定。--principal 是委任的主体，不是自报记录人。".to_string());
            }
            other => return Err(format!("tracking delegate 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("tracking delegate 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let tracking_id =
        tracking_id.ok_or_else(|| format!("tracking delegate 需要 --id <跟踪项>\n\n{USAGE}"))?;
    let key = key.ok_or_else(|| format!("tracking delegate 需要 --key <幂等键>\n\n{USAGE}"))?;
    let target = target.ok_or_else(|| {
        format!("tracking delegate 需要恰好一个 --target <客户>:<环境>[:<部署单元>]\n\n{USAGE}")
    })?;
    let principal =
        principal.ok_or_else(|| format!("tracking delegate 需要 --principal <主体>\n\n{USAGE}"))?;
    let expires_at_raw = expires_at_raw.ok_or_else(|| {
        format!(
            "tracking delegate 需要 --expires-at <RFC3339>：没有期限的持续观察不会自己停\n\n{USAGE}"
        )
    })?;
    // 解析在 CLI 做一次，模块再解析一次：两处都从同一个纯函数取结果，不会分叉。
    let (expires_at, _) = bod_app::delivery_observation::parse_observed_at(&expires_at_raw)
        .map_err(|err| format!("{}（{}）", err.explain(), err.code()))?;
    let frequency_secs = frequency_secs
        .ok_or_else(|| format!("tracking delegate 需要 --frequency-secs <秒>\n\n{USAGE}"))?;
    let budget =
        budget.ok_or_else(|| format!("tracking delegate 需要 --budget <条数>\n\n{USAGE}"))?;

    let actor = cli_principal()?;
    let now = now_ms();
    let command = CreateDelegationCommand {
        idempotency_key: key,
        company_id: company.clone(),
        tracking_id: tracking_id.clone(),
        target: target.clone(),
        principal_id: principal,
        expires_at,
        frequency_secs,
        budget,
        allowed_actions,
        stop_conditions,
        actor_id: actor.id.as_str().to_string(),
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking delegate 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: None,
    };
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        let attempted = uow.create_observation_delegation(&command, now);
        uow.commit().map_err(|err| format!("提交失败：{err}"))?;
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            let hint = match &err {
                bod_app::store::StoreError::Delegation(
                    bod_app::delivery_delegation::DelegationError::TargetNotFound(_),
                ) => "\n下一步：先用 `bod tracking link` 把该目标挂到这条跟踪项；委任不会凭空建客户记录。".to_string(),
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::CreateDelegation,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };

    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "委任 {}  跟踪项 {}  主体 {}",
        outcome.delegation_id, outcome.tracking_id, outcome.principal_id
    );
    let _ = writeln!(
        out,
        "目标 {}  至 {}  当前状态 {}",
        outcome.target_id, outcome.expires_at, outcome.state
    );
    if outcome.replayed {
        let _ = writeln!(out, "幂等重放：返回首次执行结果，未新增记录。");
    }
    Ok(out)
}

/// 撤销持续观察委任（P8 7.3.3）。原委任不改写，撤权是另一条追加事件。
fn tracking_delegate_revoke(flags: &[String]) -> Result<String, String> {
    use bod_app::delivery_delegation::RevokeDelegationCommand;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut delegation_id: Option<String> = None;
    let mut key: Option<String> = None;
    let mut reason: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--delegation" => {
                delegation_id = Some(flag_arg(flags, index, "--delegation")?);
                index += 2;
            }
            "--key" => {
                key = Some(flag_arg(flags, index, "--key")?);
                index += 2;
            }
            "--reason" => {
                reason = Some(flag_arg(flags, index, "--reason")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--as" => {
                return Err("delegate-revoke 不接受 --as：记录人由本机账户确定。".to_string());
            }
            other => {
                return Err(format!(
                    "tracking delegate-revoke 不支持参数 {other}\n\n{USAGE}"
                ));
            }
        }
    }
    let db =
        db.ok_or_else(|| format!("tracking delegate-revoke 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let delegation_id = delegation_id.ok_or_else(|| {
        format!("tracking delegate-revoke 需要 --delegation <委任 ID>\n\n{USAGE}")
    })?;
    let key =
        key.ok_or_else(|| format!("tracking delegate-revoke 需要 --key <幂等键>\n\n{USAGE}"))?;
    let reason = reason
        .ok_or_else(|| format!("tracking delegate-revoke 需要 --reason <原因>\n\n{USAGE}"))?;

    let actor = cli_principal()?;
    let now = now_ms();
    let command = RevokeDelegationCommand {
        idempotency_key: key,
        company_id: company.clone(),
        delegation_id: delegation_id.clone(),
        reason,
        actor_id: actor.id.as_str().to_string(),
        correlation_id: correlation
            .unwrap_or_else(|| format!("cli-{}-{}", std::process::id(), now)),
        decided_at: decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now)),
    };

    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("tracking delegate-revoke 打开数据库失败：{err}"))?;
    let trace = RejectionTrace {
        company_id: command.company_id.as_str(),
        actor_id: command.actor_id.as_str(),
        correlation_id: command.correlation_id.as_str(),
        decided_at: command.decided_at.as_str(),
        project_id: None,
    };
    let attempted = {
        let uow = store
            .transaction()
            .map_err(|err| format!("开启事务失败：{err}"))?;
        let attempted = uow.revoke_observation_delegation(&command, now);
        uow.commit().map_err(|err| format!("提交失败：{err}"))?;
        attempted
    };
    let outcome = match attempted {
        Ok(outcome) => outcome,
        Err(err) => {
            let hint = match &err {
                bod_app::store::StoreError::Delegation(
                    bod_app::delivery_delegation::DelegationError::AlreadyRevoked(_),
                ) => "\n下一步：这条委任已撤销；历史仍可查。要恢复持续观察请登记一条新委任。"
                    .to_string(),
                _ => String::new(),
            };
            let mut message = write_failure(&err, hint);
            if let Some(note) = trace_write_rejection(
                &store,
                bod_app::audit_log::AuditAction::RevokeDelegation,
                &trace,
                &err,
            ) {
                message.push_str(&note);
            }
            return Err(message);
        }
    };

    if json {
        let rendered =
            serde_json::to_string(&outcome).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }
    let mut out = String::new();
    let _ = writeln!(out, "公司 {company}  库 {}", db.display());
    let _ = writeln!(
        out,
        "委任 {}  已撤销 {}  时间 {}",
        outcome.delegation_id, outcome.revoked, outcome.revoked_at
    );
    if outcome.replayed {
        let _ = writeln!(out, "幂等重放：返回首次执行结果，未新增记录。");
    }
    Ok(out)
}

/// `--target <客户>:<环境>[:<部署单元>]` → 一个目标。
///
/// 分隔符选 `:` 而不是空白：目标身份三段里没有一段允许空格（`environment` 空白即拒绝），
/// 而 shell 里 `--target acme:prod` 不用引号。第三段缺省与空串都表示「整个环境」，
/// 与存储层只有一种写法这件事对齐（`NormalizedTarget` 的注释）。
fn parse_target(raw: &str) -> Result<bod_app::delivery_api::TargetRef, String> {
    let mut parts = raw.splitn(3, ':');
    let customer_id = parts.next().unwrap_or_default().to_string();
    let environment = parts.next().ok_or_else(|| {
        format!("--target 需要 <客户>:<环境>[:<部署单元>]，收到 {raw}（缺环境就不知道是哪个目标）")
    })?;
    let unit = parts.next();
    Ok(bod_app::delivery_api::TargetRef {
        customer_id,
        environment: environment.to_string(),
        deployment_unit: match unit {
            None | Some("") => None,
            Some(value) => Some(value.to_string()),
        },
    })
}

/// `bod sources`：只读列出已确认的来源身份、修订条数与待确认候选（P8 3.2）。
///
/// 为什么先给 CLI 而不是 `POST /delivery-tracking/{id}/links`：那条契约要按 §34.12
/// 的主体与目标判定授权，而判定还没实现。候选确认是「谁把定位认成身份」的责任动作，
/// 在没有主体判定前开放写入口，等于让任何本机会话都能替别人认身份。
/// 只读视图不涉及这个决定，先让人看见「哪些定位还在候选里等着」。
fn sources(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut project: Option<String> = None;
    let mut limit = 50usize;
    let mut with_candidates = false;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--db 需要一个路径".to_string())?;
                db = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            "--company" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--company 需要一个 ID".to_string())?;
                company = value.clone();
                index += 2;
            }
            "--project" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--project 需要一个项目 ID".to_string())?;
                project = Some(value.clone());
                index += 2;
            }
            "--limit" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--limit 需要一个正整数".to_string())?;
                limit = value
                    .parse::<usize>()
                    .map_err(|_| format!("--limit 需要正整数，收到 {value}"))?;
                index += 2;
            }
            "--candidates" => {
                with_candidates = true;
                index += 1;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("sources 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("sources 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let store = open_readonly_for(&db, "sources")?;

    let rows = store
        .list_sources(&company, project.as_deref(), limit)
        .map_err(|err| format!("读取来源失败：{err}"))?;
    let candidates = if with_candidates {
        Some(
            store
                .list_source_candidates(&company, project.as_deref(), false, limit)
                .map_err(|err| format!("读取候选失败：{err}"))?,
        )
    } else {
        None
    };

    if json {
        let sources: Vec<serde_json::Value> = rows
            .iter()
            .map(|(source, revision_count)| {
                serde_json::json!({
                    "source_id": &source.source_id,
                    "project_id": &source.project_id,
                    "connection_id": &source.connection_id,
                    "object_type": &source.object_type,
                    "provider_object_id": &source.provider_object_id,
                    "locator": &source.locator,
                    "confirmed_by": &source.confirmed_by,
                    "confirmed_at_ms": source.confirmed_at_ms,
                    "revision_count": revision_count,
                })
            })
            .collect();
        let mut payload = serde_json::json!({
            "company_id": &company,
            "project_id": project,
            "limit": limit,
            "sources": sources,
        });
        if let Some(candidates) = &candidates {
            payload["candidates"] = serde_json::Value::Array(
                candidates
                    .iter()
                    .map(|candidate| {
                        serde_json::json!({
                            "candidate_id": &candidate.candidate_id,
                            "project_id": &candidate.project_id,
                            "connection_id": &candidate.connection_id,
                            "object_type": &candidate.object_type,
                            "locator": &candidate.locator,
                            "proposed_by": &candidate.proposed_by,
                            "proposed_at_ms": candidate.proposed_at_ms,
                            "state": candidate.state.as_str(),
                            "resolved_source_id": candidate.resolved_source_id,
                        })
                    })
                    .collect(),
            );
        }
        let rendered =
            serde_json::to_string(&payload).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = bod_app::delivery_source::render_sources(&rows);
    if let Some(candidates) = &candidates {
        out.push_str(&bod_app::delivery_source::render_candidates(candidates));
    }
    Ok(out)
}

/// 控制面默认库位置：与描述文件同目录（`$BOD_HOME`）。
///
/// 文件名沿用各命令行子命令的约定（`--db` 指向同一份文件），不另起一套命名。
const DEFAULT_DATABASE_FILE: &str = "bod.db";

fn default_database_path() -> std::path::PathBuf {
    bod_app::host_handshake::default_home().join(DEFAULT_DATABASE_FILE)
}

/// 产品接口的装配结果。
///
/// `principal_id` 只用于启动说明与报告，**不参与判定**——判定读的是 `actor`。
/// 读与写是同一把 `StoreTrackingRead` 锁；只读副本不把写端口交给 `HostServer`。
struct DeliveryWiring {
    read: std::sync::Arc<dyn bod_app::delivery_api::TrackingRead>,
    write: std::sync::Arc<dyn bod_app::delivery_api::TrackingWrite>,
    actor: bod_app::delivery_api::DeliveryActor,
    principal_id: String,
}

/// 数据库来源：显式 `--db` 是硬要求，缺省只在默认库**已经存在**时才挂。
///
/// 两种缺失分开处理，因为它们的原因不同：
/// - 显式给了路径却不存在 → 配置错了，当场失败（否则会建空库，把所有请求变成 404）；
/// - 没给路径且默认库不存在 → 正常状态（还没导过数据），控制面照常起，产品接口 401。
fn resolve_database(
    explicit: Option<std::path::PathBuf>,
    default_path: &std::path::Path,
) -> Result<Option<std::path::PathBuf>, String> {
    match explicit {
        Some(path) if path.is_file() => Ok(Some(path)),
        Some(path) => Err(format!(
            "--db 指向的数据库不存在：{}\n不创建库；先用命令把数据写进该库，再让控制面挂载。",
            path.display()
        )),
        None if default_path.is_file() => Ok(Some(default_path.to_path_buf())),
        None => Ok(None),
    }
}

/// 装配产品接口：主体 + 已打开的业务库端口。
///
/// 主体取本机账户名（`host_handshake::local_principal_id`），**不提供任何命令行或
/// 请求级覆盖**。给了 `--as` 之类的开关，就等于把「谁是主体」交给启动者，
/// 而启动者与 HTTP 调用方在桌面环境里常常是同一个进程树——ADR-0007 第 6 条否决的
/// 正是这条路。取不到账户名时报错，不退化成占位主体。
///
/// 库连接由调用方打开：写宿主取锁后交出可写连接，只读副本交出
/// `open_existing_readonly` 的连接。这里不再自己打开，以免绕过写锁或再开第二条连接。
fn delivery_wiring(
    store: bod_app::store::SqliteStore,
    company: &str,
) -> Result<DeliveryWiring, String> {
    use bod_app::delivery_api::DeliveryActor;

    let principal_id = bod_app::host_handshake::local_principal_id().ok_or_else(|| {
        "无法确定本机主体（USERNAME / USER / LOGNAME 都为空）：产品接口不装配。\n\
         不提供自报主体的开关——那会让租户隔离与审计归属同时失效（ADR-0007 第 6 条）。"
            .to_string()
    })?;
    let port = std::sync::Arc::new(bod_app::store::read_port::StoreTrackingRead::new(store));
    let actor = DeliveryActor {
        company_id: company.to_string(),
        principal: bod_app::authorization::Principal {
            id: bod_app::domain::DomainId::new(principal_id.as_str()),
            kind: bod_app::authorization::PrincipalKind::User,
            claimed_roles: Vec::new(),
        },
    };
    Ok(DeliveryWiring {
        read: port.clone(),
        write: port,
        actor,
        principal_id,
    })
}

/// 退出时撤掉描述文件（正常停止与启动中途失败都走这条路径）。
///
/// `HostServer` 自己的 `Drop` 也会删一次，重复删除无害；这里管的是**还没走到 `run`
/// 就失败**的那些路径：装配产品接口、打印就绪行。
struct DescriptorCleanup {
    path: std::path::PathBuf,
}

impl Drop for DescriptorCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `bod serve` 挂载业务库的结果。写宿主持锁；只读副本不持锁、不推进 epoch。
struct ServeMount {
    store: Option<bod_app::store::SqliteStore>,
    lock: Option<bod_app::host_lease::WriteLock>,
    epoch: Option<i64>,
    replica: bool,
}

/// 在写出描述文件之前完成挂载。只读走 `open_existing_readonly`（`query_only`），
/// 写宿主走 `claim_write_host`。缺库的只读副本当场失败，不建空库。
fn mount_for_serve(
    database: Option<&std::path::Path>,
    company: &str,
    config: &BodConfig,
    readonly: bool,
) -> Result<ServeMount, String> {
    match (database, readonly) {
        (None, true) => {
            Err("只读副本需要既有业务库：传入 --db，或先有默认库。不创建库、不取写锁。".to_string())
        }
        (None, false) => Ok(ServeMount {
            store: None,
            lock: None,
            epoch: None,
            replica: false,
        }),
        (Some(path), true) => {
            let store = bod_app::store::SqliteStore::open_existing_readonly(path, config)
                .map_err(|err| format!("只读挂载失败：{err}"))?;
            Ok(ServeMount {
                store: Some(store),
                lock: None,
                epoch: None,
                replica: true,
            })
        }
        (Some(path), false) => {
            let claimed = bod_app::host_lease::claim_write_host(path, company, config)
                .map_err(|err| format!("{}：{err}", err.as_code()))?;
            let parts = claimed.into_parts();
            Ok(ServeMount {
                store: Some(parts.store),
                lock: Some(parts.lock),
                epoch: Some(parts.runtime.epoch),
                replica: false,
            })
        }
    }
}

/// `bod serve`：起本地控制面，阻塞到收到带会话密钥的停止请求。
///
/// 默认可写：本进程是该库的**唯一写宿主**（ADR-0011），先取写锁再打开可写连接，
/// 再写出描述文件。第二份写 `serve` 在产生任何业务写入之前以 `BOD_HOST_ALREADY_RUNNING`
/// 失败。`--readonly` 是显式只读副本：不取写锁、不改 epoch，可与写宿主并存；
/// 产品写入回 `BOD_HOST_READ_ONLY`。未挂载时产品接口一律 401——装配缺失不等于
/// 「匿名用户可以访问」。
fn serve(flags: &[String]) -> Result<String, String> {
    use bod_app::host_handshake::{HostServer, default_descriptor_path};

    let mut listen: Option<String> = None;
    let mut descriptor_path: Option<std::path::PathBuf> = None;
    let mut db: Option<std::path::PathBuf> = None;
    let mut company: Option<String> = None;
    let mut json = false;
    let mut readonly = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--listen" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--listen 需要一个地址".to_string())?;
                listen = Some(value.clone());
                index += 2;
            }
            "--descriptor" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--descriptor 需要一个路径".to_string())?;
                descriptor_path = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            "--db" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--db 需要一个路径".to_string())?;
                db = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            "--company" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--company 需要一个公司 ID".to_string())?;
                company = Some(value.clone());
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--readonly" => {
                readonly = true;
                index += 1;
            }
            other => return Err(format!("serve 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    let config = BodConfig::default();
    // CR-002：诊断日志装到 stderr（stdout 留给就绪行与命令结果）。
    // 装不上只报告，不让宿主拒绝启动——日志参数错不该等于服务起不来。
    if let Err(err) = bod_app::telemetry::init_from_env() {
        eprintln!("{err}");
    }
    let listen = listen.unwrap_or_else(|| config.server.listen.clone());
    let descriptor_path = descriptor_path.unwrap_or_else(default_descriptor_path);
    let company = company.unwrap_or_else(|| {
        bod_app::authorization::default_company()
            .id
            .as_str()
            .to_string()
    });
    // 显式 `--db` 必须存在：路径写错时宁可启动失败，也不要建出一个空库让所有请求变 404。
    let database = resolve_database(db, &default_database_path())?;
    // 写锁（或只读挂载）必须在描述文件之前完成：否则第二进程会先改写/删除别人的就绪凭证。
    // `_write_lock` 声明在 `server` 之前，Drop 时先关可写连接（在 server 里）再放锁。
    let mount = mount_for_serve(database.as_deref(), &company, &config, readonly)?;
    let replica = mount.replica;
    let epoch = mount.epoch;
    let opened_store = mount.store;
    let _write_lock = mount.lock;
    // 事件源就是 `GET /_bod/events` 的 SSE 基线订阅来源；宿主自己发布的事件也走同一条序列。
    let feed = std::sync::Arc::new(bod_app::event_stream::MemoryFeed::with_capacity(1024));
    let mut server = HostServer::bind_with_feed(&listen, &descriptor_path, now_ms(), feed.clone())
        .map_err(|err| format!("宿主启动失败：{err}"))?;
    // 描述文件是**就绪凭证**：写出之后任何启动步骤失败，都必须把它撤掉。
    // 留在盘上就等于对外声称「这个地址在服务」，而实际连接会被拒（Windows 上是 10061）——
    // 消费方（spawner、测试、别的守护进程）只能看到一个说谎的文件。
    // 用 RAII 而不是在每个 `?` 前手工删：漏一处就又留下一个说谎的文件。
    let _descriptor_cleanup = DescriptorCleanup {
        path: descriptor_path.clone(),
    };
    // 产品接口装配（P8 7.6.2）：主体在**这里**定一次，请求无权改。
    let product_api = match (database.as_ref(), opened_store, replica) {
        (Some(path), Some(store), true) => {
            let wiring = delivery_wiring(store, &company)?;
            let note = format!(
                "产品接口：GET /api/v1/delivery-tracking/{{id}}（主体 {} / 公司 {company} / 库 {} 只读副本，不取写锁）",
                wiring.principal_id,
                path.display()
            );
            server = server.with_readonly_delivery(wiring.read, wiring.actor);
            note
        }
        (Some(path), Some(store), false) => {
            let wiring = delivery_wiring(store, &company)?;
            let epoch = epoch.expect("取锁成功则必有 epoch");
            let note = format!(
                "产品接口：GET/POST /api/v1/delivery-*（主体 {} / 公司 {company} / 库 {} 可写 epoch={epoch}）",
                wiring.principal_id,
                path.display()
            );
            server = server.with_writable_delivery(wiring.read, wiring.write, wiring.actor);
            note
        }
        (None, None, false) => format!(
            "产品接口未装配：默认库 {} 不存在（不创建库）；用 --db 指向既有库。在此之前 /api/v1/* 一律 401。",
            default_database_path().display()
        ),
        _ => {
            return Err("内部错误：业务库路径与挂载结果不一致".to_string());
        }
    };
    let ready_sequence = feed.publish(
        "host.ready",
        serde_json::json!({
            "address": server.descriptor().address,
            "instance_id": server.descriptor().instance_id,
            "protocol": bod_app::host_handshake::PROTOCOL,
        })
        .to_string(),
    );
    let summary = server.descriptor().public_summary();
    if json {
        let line = serde_json::json!({
            "ready": true,
            "address": server.descriptor().address,
            "pid": server.descriptor().pid,
            "instance_id": server.descriptor().instance_id,
            "descriptor": descriptor_path.display().to_string(),
            "events_sequence": ready_sequence,
            "readonly": replica,
        });
        println!("{line}");
        // 机器可读的那一行保持只有一个 JSON 对象；装配说明走 stderr。
        eprintln!("{product_api}");
    } else {
        println!("控制面已就绪：{summary}");
        println!(
            "描述文件：{}（含握手令牌，权限 0600；不写入日志）",
            descriptor_path.display()
        );
        println!("订阅端点：GET /_bod/events（Bearer 会话密钥，SSE，游标持久）");
        println!("{product_api}");
    }
    // spawner 依赖这一行判断就绪，必须立即刷出。
    use std::io::Write as _;
    let _ = std::io::stdout().flush();

    server.run().map_err(|err| format!("宿主运行失败：{err}"))?;
    Ok("控制面已停止，连接描述已移除\n".to_string())
}

// ---------------------------------------------------------------------------
// 项目协调（P9 4.5b）：装配 → 研判 → 规划 → 提交
// ---------------------------------------------------------------------------
//
// 为什么这三步挤在**一个**命令里：§4.1 把研判定为「事务外」判定，而提交要在事务内
// 做复核。拆成三个命令，就会有人把「研判时说的」当成「提交时的」，中间隔着的证据修订
// 与授权变化没有任何地方能发现。前三步用只读连接读，提交在**一个**事务里做，
// 保存点保证「业务写入与运行记录同生共死」（4.4）。
//
// 这个命令的退出码表示「这次运行跑完了并留下了记录」，**不表示改组成功**：
// 结论可能是不提交（`Continue` / `Blocked`）或被拒（`Rejected`），三者都会写
// `coordination_runs`。要不要据此做下一步，看输出里的「结论」与 `commit_outcome`。

/// `bod tier`：计算档位的判定与记录（P9 §4.1 / tasks 5.2）。
///
/// 为什么需要这个入口：`bod-core::compute_tier` 是纯判定、`store::tiers` 是写入路径，
/// 两者之间若没有生产入口，「档位会被记录」就只是一句计划——而 reach 也会把新模块
/// 记成孤岛。
fn tier(flags: &[String]) -> Result<String, String> {
    match flags.first().map(String::as_str) {
        Some("decide") => tier_decide(&flags[1..]),
        None => Err(format!(
            "tier 需要子命令：decide（按给定事实判一次档位，并按需写库）\n\n{USAGE}"
        )),
        Some(other) => Err(format!("tier 不支持子命令 {other}\n\n{USAGE}")),
    }
}

/// 13 个触发事实的合法名。
///
/// **必须校验**：拼错一个名字会被当成「没观察到」，于是结论从「缺能力」悄悄变成
/// 「快路径」——命令不报错，只是给出另一个答案。这是最不该静默的一类错误。
const TIER_TRIGGER_NAMES: &[&str] = &[
    "deterministic-input",
    "evidence-valid",
    "required-checks-available",
    "counter-evidence",
    "evidence-gap",
    "incumbent-eligible",
    "capability-missing",
    "authorization-missing",
    "handover-requested",
    "check-value-declining",
    "window-exhausted",
    "budget-exhausted",
    "rounds-exhausted",
];

/// `bod tier decide`。
///
/// 三个「事实开关」的分工：`--trigger` 表示该事实成立，`--missing` 表示查过但没有这条记录，
/// `--unknown` 表示记录在但不足以判定。**都没写的事实按「没观察到」处理**（`Known(false)`），
/// 这是安全的默认方向——它只会让结论更保守，不会凭空触发一次升档。
fn tier_decide(flags: &[String]) -> Result<String, String> {
    use bod_app::domain::compute_tier::{
        self, AutonomyLevel, ComputeTier, ResumeCondition, RiskClass, TierInput, Triggers,
    };
    use bod_app::domain::coordination::Fact;
    use bod_app::store::tiers::TierChangeRequest;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut project: Option<String> = None;
    let mut issue: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut required_raw: Option<String> = None;
    let mut current_raw: Option<String> = None;
    let mut ceiling_raw: Option<String> = None;
    let mut autonomy_raw: Option<String> = None;
    let mut risk_raw: Option<String> = None;
    let mut window: Option<String> = None;
    let mut policy = "policy-r1".to_string();
    let mut resume_condition: Option<String> = None;
    let mut resume_owner: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut fired: Vec<String> = Vec::new();
    let mut unsettled: Vec<String> = Vec::new();
    let mut absent: Vec<String> = Vec::new();
    let mut dry_run = false;
    let mut index = 0;

    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--project" => {
                project = Some(flag_arg(flags, index, "--project")?);
                index += 2;
            }
            "--issue" => {
                issue = Some(flag_arg(flags, index, "--issue")?);
                index += 2;
            }
            "--correlation" => {
                correlation = Some(flag_arg(flags, index, "--correlation")?);
                index += 2;
            }
            "--required" => {
                required_raw = Some(flag_arg(flags, index, "--required")?);
                index += 2;
            }
            "--current" => {
                current_raw = Some(flag_arg(flags, index, "--current")?);
                index += 2;
            }
            "--ceiling" => {
                ceiling_raw = Some(flag_arg(flags, index, "--ceiling")?);
                index += 2;
            }
            "--autonomy" => {
                autonomy_raw = Some(flag_arg(flags, index, "--autonomy")?);
                index += 2;
            }
            "--risk" => {
                risk_raw = Some(flag_arg(flags, index, "--risk")?);
                index += 2;
            }
            "--window" => {
                window = Some(flag_arg(flags, index, "--window")?);
                index += 2;
            }
            "--policy" => {
                policy = flag_arg(flags, index, "--policy")?;
                index += 2;
            }
            "--resume-condition" => {
                resume_condition = Some(flag_arg(flags, index, "--resume-condition")?);
                index += 2;
            }
            "--resume-owner" => {
                resume_owner = Some(flag_arg(flags, index, "--resume-owner")?);
                index += 2;
            }
            "--decided-at" => {
                decided_at = Some(flag_arg(flags, index, "--decided-at")?);
                index += 2;
            }
            "--trigger" => {
                fired.push(flag_arg(flags, index, "--trigger")?);
                index += 2;
            }
            "--unknown" => {
                unsettled.push(flag_arg(flags, index, "--unknown")?);
                index += 2;
            }
            "--missing" => {
                absent.push(flag_arg(flags, index, "--missing")?);
                index += 2;
            }
            "--dry-run" => {
                dry_run = true;
                index += 1;
            }
            other => return Err(format!("tier decide 不认识参数 {other}\n\n{USAGE}")),
        }
    }

    for name in fired.iter().chain(unsettled.iter()).chain(absent.iter()) {
        if !TIER_TRIGGER_NAMES.contains(&name.as_str()) {
            return Err(format!(
                "未知的触发事实 {name}：可用的是 {}\n\n{USAGE}",
                TIER_TRIGGER_NAMES.join(", ")
            ));
        }
    }

    let db = db.ok_or_else(|| format!("tier decide 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let issue = issue.ok_or_else(|| format!("tier decide 需要 --issue <工作包>\n\n{USAGE}"))?;
    // 主体从本机账户认，**不给命令行自报的口子**（与 `cli_principal` 同一条理由：
    // 能改写主体就等于把审计归属交给调用方）。
    let principal = cli_principal()?;
    let actor = principal.id.as_str().to_string();
    let window =
        window.ok_or_else(|| format!("tier decide 需要 --window <观察窗口>\n\n{USAGE}"))?;

    // 先打开库读当前档位：调用方手填 `--current` 是最容易错的一格——
    // 填旧了会把「维持」判成「升档」，填新了会把「升档」判成「维持」。
    // 所以默认从库里读，`--current` 只在需要显式覆盖时给。
    // 代价：`--dry-run` 也会开库（不存在就建），因为它同样要知道当前档位才能判。
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("打开数据库失败：{err}"))?;
    let existing = store
        .latest_tier(&issue)
        .map_err(|err| format!("读当前档位失败：{err}"))?;

    let tier_arg = |flag: &str, raw: Option<&str>| -> Result<Option<ComputeTier>, String> {
        match raw {
            None => Ok(None),
            Some(text) => ComputeTier::parse(text)
                .map(Some)
                .ok_or_else(|| format!("{flag} 只能是 G0 / G1 / G2 / G3，收到 {text}\n\n{USAGE}")),
        }
    };

    let triggers = Triggers {
        deterministic_input: fact_value("deterministic-input", &fired, &absent, &unsettled),
        evidence_valid: fact_value("evidence-valid", &fired, &absent, &unsettled),
        required_checks_available: fact_value(
            "required-checks-available",
            &fired,
            &absent,
            &unsettled,
        ),
        counter_evidence: fact_value("counter-evidence", &fired, &absent, &unsettled),
        evidence_gap: fact_value("evidence-gap", &fired, &absent, &unsettled),
        incumbent_eligible: fact_value("incumbent-eligible", &fired, &absent, &unsettled),
        capability_missing: fact_value("capability-missing", &fired, &absent, &unsettled),
        authorization_missing: fact_value("authorization-missing", &fired, &absent, &unsettled),
        handover_requested: fired.iter().any(|item| item == "handover-requested"),
        check_value_declining: fact_value("check-value-declining", &fired, &absent, &unsettled),
        window_exhausted: fact_value("window-exhausted", &fired, &absent, &unsettled),
        budget_exhausted: fact_value("budget-exhausted", &fired, &absent, &unsettled),
        rounds_exhausted: fact_value("rounds-exhausted", &fired, &absent, &unsettled),
    };

    // 恢复条件与责任人必须成对：只给一半的话，「写明责任人」这条要求会落空一半。
    let resume = match (resume_condition, resume_owner) {
        (None, None) => None,
        (Some(condition), Some(owner)) => Some(ResumeCondition { condition, owner }),
        _ => {
            return Err(format!(
                "--resume-condition 与 --resume-owner 必须同时给（只给一半等于没写恢复条件）\n\n{USAGE}"
            ));
        }
    };

    let input = TierInput {
        required: match tier_arg("--required", required_raw.as_deref())? {
            Some(tier) => Fact::Known(tier),
            // 不给 --required 就是「判不了」：判不了不该被当成 G0，那会让结论偏乐观。
            None => Fact::Missing,
        },
        current: match tier_arg("--current", current_raw.as_deref())? {
            // 显式给了就用给的（用于演练或纠正库里明显不对的值）。
            Some(tier) => Some(tier),
            // 否则取库里那行的值：这才让「重复触发且无新证据 → 维持」自然成立，
            // 而不是每次都要调用方自己记住上次是哪一档。
            None => existing.as_ref().and_then(|row| row.compute_tier),
        },
        ceiling: tier_arg("--ceiling", ceiling_raw.as_deref())?,
        autonomy: match autonomy_raw.as_deref() {
            None => Fact::Missing,
            Some(text) => Fact::Known(AutonomyLevel::parse(text).ok_or_else(|| {
                format!("--autonomy 只能是 L1 / L2 / L3，收到 {text}\n\n{USAGE}")
            })?),
        },
        risk: match risk_raw.as_deref() {
            None => Fact::Missing,
            Some(text) => Fact::Known(RiskClass::parse(text).ok_or_else(|| {
                format!("--risk 只能是 low / medium / high，收到 {text}\n\n{USAGE}")
            })?),
        },
        triggers,
        observation_window: window,
        policy_revision: policy,
        resume,
    };

    let decision = compute_tier::decide(&input);

    let mut lines = vec![
        format!(
            "判定：{}（{}）",
            decision.conversion.as_str(),
            decision.disposition.as_str()
        ),
        match (input.current, decision.tier) {
            (Some(before), Some(after)) => {
                format!("档位：{} → {}", before.as_str(), after.as_str())
            }
            (None, Some(after)) => format!("档位：首次写定 {}", after.as_str()),
            (_, None) => "档位：（待决，不写库）".to_string(),
        },
        format!(
            "上限截断：{}",
            if decision.capped_by_ceiling {
                "是"
            } else {
                "否"
            }
        ),
        format!("依据：{}", decision.basis),
        format!(
            "退出边界：保留 [{}]；更新 [{}]",
            decision.exit.keeps.join(", "),
            decision.exit.updates.join(", ")
        ),
    ];
    if let Some(key) = decision.exit.dedupe_key.as_deref() {
        lines.push(format!("去重键：{key}"));
    }
    if let Some(text) = decision.exit.resume_condition.as_deref() {
        lines.push(format!("恢复条件：{text}"));
    }

    if dry_run {
        lines.push("写入：跳过（--dry-run）".to_string());
        return Ok(lines.join("\n"));
    }
    if !decision.disposition.writes_tier() {
        lines.push("写入：跳过（结论是待决，不写库）".to_string());
        return Ok(lines.join("\n"));
    }

    let now = now_ms();
    let decided_at = decided_at.unwrap_or_else(|| bod_app::conformance_report::utc_stamp(now));
    let correlation = correlation.unwrap_or_else(|| format!("tier-{issue}-{now}"));
    let uow = store
        .transaction()
        .map_err(|err| format!("开启事务失败：{err}"))?;
    let request = TierChangeRequest {
        company_id: company.as_str(),
        project_id: project.as_deref(),
        issue_uid: issue.as_str(),
        actor: actor.as_str(),
        correlation_id: correlation.as_str(),
        decision: &decision,
        decided_at: decided_at.as_str(),
        recorded_at_ms: now,
    };
    let row = uow
        .record_tier_change(&request)
        .map_err(|err| match err.as_code() {
            Some(code) => format!("写档位被拒（{code}）：{err}"),
            None => format!("写档位失败：{err}"),
        })?;
    uow.commit()
        .map_err(|err| format!("提交档位变化失败：{err}"))?;

    lines.push(format!(
        "写入：issue={} 代次={} 档位={}",
        row.issue_uid,
        row.generation,
        row.compute_tier
            .map(ComputeTier::as_str)
            .unwrap_or("（未写）")
    ));
    Ok(lines.join("\n"))
}

/// 把一个事实名映射成三态。写在命令层而不是 `compute_tier` 里，
/// 是因为「没写这个参数」只有命令行知道它的含义。
fn fact_value(
    name: &str,
    fired: &[String],
    absent: &[String],
    unsettled: &[String],
) -> bod_app::domain::coordination::Fact<bool> {
    use bod_app::domain::coordination::Fact;
    if fired.iter().any(|item| item == name) {
        Fact::Known(true)
    } else if absent.iter().any(|item| item == name) {
        Fact::Missing
    } else if unsettled.iter().any(|item| item == name) {
        Fact::Unknown
    } else {
        Fact::Known(false)
    }
}

fn coordination(flags: &[String]) -> Result<String, String> {
    match flags.first().map(String::as_str) {
        Some("gaps") => coordination_gaps(&flags[1..]),
        Some("resume") => coordination_resume(&flags[1..]),
        Some("regroup") => coordination_regroup(&flags[1..]),
        None => Err(format!(
            "coordination 需要子命令：gaps（列开放缺口，只读）| resume（接续投影，只读）| regroup（跑一次协调运行）\n\n{USAGE}"
        )),
        Some(other) => Err(format!("coordination 不支持子命令 {other}\n\n{USAGE}")),
    }
}

/// `bod coordination resume`：从持久记录装配接续视图（P11 / LR01）。
///
/// 只读。工作包和缺口按项目装配；未知动作按公司列出，不折成已确认。
fn coordination_resume(flags: &[String]) -> Result<String, String> {
    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut project: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--project" => {
                project = Some(flag_arg(flags, index, "--project")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("coordination resume 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("coordination resume 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let project = project.ok_or_else(|| {
        format!("coordination resume 需要 --project <项目>：工作包和缺口按项目装配\n\n{USAGE}")
    })?;
    let store = open_readonly_for(&db, "coordination resume")?;
    let snapshot = store
        .inspect_resume(&company, &project)
        .map_err(|err| format!("coordination resume 装配失败：{err}"))?;

    if json {
        let packages: Vec<serde_json::Value> = snapshot
            .packages
            .iter()
            .map(|pkg| {
                serde_json::json!({
                    "issue_uid": &pkg.issue_uid,
                    "generation": pkg.generation,
                    "revision_id": pkg.revision_id,
                    "owner_id": pkg.owner_id,
                    "phase": &pkg.phase,
                })
            })
            .collect();
        let gaps: Vec<serde_json::Value> = snapshot
            .open_gaps
            .iter()
            .map(|gap| {
                serde_json::json!({
                    "subject_id": &gap.subject_id,
                    "state": &gap.state,
                    "rule_revision": &gap.rule_revision,
                    "trigger_source": &gap.trigger_source,
                    "window_key": &gap.window_key,
                })
            })
            .collect();
        let unknown: Vec<serde_json::Value> = snapshot
            .unknown_actions
            .iter()
            .map(|row| {
                serde_json::json!({
                    "event_or_command_id": &row.event_or_command_id,
                    "destination_id": &row.destination_id,
                    "attempts": row.attempts,
                    "project_id": &row.project_id,
                    "target_id": &row.target_id,
                    "status": "unknown",
                })
            })
            .collect();
        let rendered = serde_json::json!({
            "company_id": snapshot.company_id,
            "project_id": snapshot.project_id,
            "generation": snapshot.generation,
            "packages": packages,
            "open_gaps": gaps,
            "unknown_actions_scope": "company",
            "unknown_actions": unknown,
        });
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "接续：company={} project={} 代次={}",
        snapshot.company_id, snapshot.project_id, snapshot.generation
    );
    let _ = writeln!(out, "工作包：{} 个", snapshot.packages.len());
    for pkg in &snapshot.packages {
        let revision = pkg.revision_id.as_deref().unwrap_or("-");
        let owner = pkg.owner_id.as_deref().unwrap_or("-");
        let _ = writeln!(
            out,
            "  {} 代次={} 修订={} 责任人={} 阶段={}",
            pkg.issue_uid, pkg.generation, revision, owner, pkg.phase
        );
    }
    let _ = writeln!(out, "开放缺口：{} 个", snapshot.open_gaps.len());
    for gap in &snapshot.open_gaps {
        let _ = writeln!(
            out,
            "  {} {} {}:{}:{}",
            gap.subject_id, gap.state, gap.rule_revision, gap.trigger_source, gap.window_key
        );
    }
    let _ = writeln!(
        out,
        "结果未知的外部动作（全公司，未按项目归属）：{} 个（未折成已确认）",
        snapshot.unknown_actions.len()
    );
    for row in &snapshot.unknown_actions {
        let _ = writeln!(
            out,
            "  {} → {} attempts={} 项目={} 目标={}",
            row.event_or_command_id,
            row.destination_id,
            row.attempts,
            row.project_id.as_deref().unwrap_or("未归属"),
            row.target_id.as_deref().unwrap_or("未归属")
        );
    }
    Ok(out)
}

/// `bod coordination gaps`：列出某工作包还开着的缺口，并给出可直接粘贴的 `--gap`。
///
/// 只读。缺口是改组的**触发对象**（组级代次行的复合外键），没有它就没有代次可写，
/// 所以列缺口不是辅助功能：没有这一步，调用方只能自己读库凑那五段键。
fn coordination_gaps(flags: &[String]) -> Result<String, String> {
    use bod_app::store::gaps::SubjectKind;

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut package: Option<String> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--package" => {
                package = Some(flag_arg(flags, index, "--package")?);
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => return Err(format!("coordination gaps 不支持参数 {other}\n\n{USAGE}")),
        }
    }
    let db = db.ok_or_else(|| format!("coordination gaps 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let package = package.ok_or_else(|| {
        format!(
            "coordination gaps 需要 --package <工作包>：缺口按主体列出，不跨主体汇总\n\n{USAGE}"
        )
    })?;
    let store = open_readonly_for(&db, "coordination gaps")?;
    let gaps = {
        let mut store = store;
        let uow = store
            .transaction()
            .map_err(|err| write_failure(&err, String::new()))?;
        // 只读连接上的事务：读完即丢（`Drop` 发 ROLLBACK），不提交任何东西。
        uow.list_open_gaps(&company, SubjectKind::WorkPackage, &package)
            .map_err(|err| write_failure(&err, String::new()))?
    };

    if json {
        let items: Vec<serde_json::Value> = gaps
            .iter()
            .map(|gap| {
                serde_json::json!({
                    "subject_kind": gap.key.subject_kind.as_str(),
                    "subject_id": &gap.key.subject_id,
                    "rule_revision": &gap.key.rule_revision,
                    "trigger_source": &gap.key.trigger_source,
                    "window_key": &gap.key.window_key,
                    "state": gap.state.as_str(),
                    "first_seen_revision": gap.first_seen_revision,
                    "last_seen_revision": gap.last_seen_revision,
                    "gap_arg": gap_arg(&gap.key),
                })
            })
            .collect();
        let rendered = serde_json::json!({
            "company_id": &company,
            "package": &package,
            "gaps": items,
        });
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    if gaps.is_empty() {
        let _ = writeln!(
            out,
            "{company} / {package} 没有开着的缺口。\n\
             改组必须挂在一条真实缺口上（组级代次行的复合外键），所以现在没有可提交的改组。"
        );
        return Ok(out);
    }
    let _ = writeln!(
        out,
        "{company} / {package} 的开放缺口 {} 条：\n",
        gaps.len()
    );
    for (at, gap) in gaps.iter().enumerate() {
        let _ = writeln!(
            out,
            "{}. {} / 规则 {} / 触发 {} / 窗口 {}",
            at + 1,
            gap.state.as_str(),
            gap.key.rule_revision,
            gap.key.trigger_source,
            gap.key.window_key
        );
        let _ = writeln!(
            out,
            "   证据修订 {} → {}（改组带的 --evidence-revision 不得低于后者）",
            gap.first_seen_revision, gap.last_seen_revision
        );
        let _ = writeln!(out, "   --gap {}", gap_arg(&gap.key));
    }
    Ok(out)
}

/// `--gap` 的五段写法：`主体类:主体:规则修订:触发来源:窗口`。
fn gap_arg(key: &bod_app::store::gaps::GapKey) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        key.subject_kind.as_str(),
        key.subject_id,
        key.rule_revision,
        key.trigger_source,
        key.window_key
    )
}

/// 解析 `--gap`。段内不得含冒号：`rule_revision` 与 `window_key` 都是调用方给的键，
/// 若允许段内含冒号，「五段」就会变成「四段或六段」，而错误会拖到写库那一刻才暴露。
fn parse_gap_arg(company: &str, raw: &str) -> Result<bod_app::store::gaps::GapKey, String> {
    use bod_app::store::gaps::SubjectKind;

    let parts: Vec<&str> = raw.split(':').collect();
    let [kind, subject_id, rule_revision, trigger_source, window_key] = parts.as_slice() else {
        return Err(format!(
            "--gap 需要五段（主体类:主体:规则修订:触发来源:窗口），收到 {} 段：{raw}\n\
             用 `bod coordination gaps --db <库> --package <工作包>` 可以拿到可直接粘贴的写法",
            parts.len()
        ));
    };
    let subject_kind = SubjectKind::parse(kind).ok_or_else(|| {
        format!("--gap 的第一段只接受 work_package / issue / project，收到 {kind}")
    })?;
    if subject_id.is_empty()
        || rule_revision.is_empty()
        || trigger_source.is_empty()
        || window_key.is_empty()
    {
        return Err(format!("--gap 的五段都不能为空：{raw}"));
    }
    Ok(bod_app::store::gaps::GapKey {
        company_id: company.to_string(),
        subject_kind,
        subject_id: (*subject_id).to_string(),
        rule_revision: (*rule_revision).to_string(),
        trigger_source: (*trigger_source).to_string(),
        window_key: (*window_key).to_string(),
    })
}

/// 解析 `--budget`：`范围类:范围:维度[:币种]`。
///
/// 为什么不给默认值：六种库存维度单位不可比（§11.1），替调用方挑一维等于替它决定
/// 「这个包受哪一维预算约束」。挑错了不报错，只给一个**看起来合理**的结论。
fn parse_budget_arg(
    raw: &str,
) -> Result<
    (
        bod_app::domain::budget::BudgetScopeKind,
        String,
        bod_app::domain::budget::Dimension,
        String,
    ),
    String,
> {
    use bod_app::domain::budget::{BudgetScopeKind, Dimension};

    let parts: Vec<&str> = raw.split(':').collect();
    let (kind, scope, dimension, currency) = match parts.as_slice() {
        [kind, scope, dimension] => (*kind, *scope, *dimension, ""),
        [kind, scope, dimension, currency] => (*kind, *scope, *dimension, *currency),
        _ => {
            return Err(format!(
                "--budget 需要三段或四段（范围类:范围:维度[:币种]），收到 {} 段：{raw}",
                parts.len()
            ));
        }
    };
    let scope_kind = BudgetScopeKind::parse(kind).ok_or_else(|| {
        format!(
            "--budget 的范围类只接受 company / project / agent / run / work_package，收到 {kind}"
        )
    })?;
    let dimension = Dimension::parse(dimension).ok_or_else(|| {
        format!(
            "--budget 的维度只接受 money_micros / tokens / calls / duration_ms / disk_bytes / \
             concurrency，收到 {dimension}"
        )
    })?;
    if dimension.requires_currency() && currency.trim().is_empty() {
        return Err(format!(
            "--budget 的维度 {} 需要币种（第四段）：金额类不与其它维度混算",
            dimension.as_str()
        ));
    }
    if !dimension.requires_currency() && !currency.trim().is_empty() {
        return Err(format!(
            "--budget 的维度 {} 不带币种，第四段必须为空",
            dimension.as_str()
        ));
    }
    if scope.trim().is_empty() {
        return Err(format!("--budget 的第二段（范围 id）不能为空：{raw}"));
    }
    Ok((
        scope_kind,
        scope.to_string(),
        dimension,
        currency.to_string(),
    ))
}

/// 规划要核的能力项：研判说「能力不满足」时，失败的那个槽名就是这一项。
///
/// 只有这一支给出非空列表：别的缺口（授权/容量/独立性/无现任）不是「能力不够」，
/// 给一个空要求不是「已覆盖」，而是「本次没有能力要求要核」（见 `ReorgCandidate` 的文档）。
fn required_capabilities(
    snapshot: &bod_app::domain::coordination::CoordinationSnapshot,
    assessment: &bod_app::domain::Assessment,
) -> Result<Vec<String>, String> {
    use bod_app::domain::coordination::{Capability, Fact, NextAction, UnmetCondition};

    let NextAction::RequestAdjustment { unmet } = &assessment.next else {
        return Ok(Vec::new());
    };
    if *unmet != UnmetCondition::Capability {
        return Ok(Vec::new());
    }
    match &snapshot.incumbent.capability {
        Fact::Known(Capability::Insufficient {
            missing_capability, ..
        }) => Ok(vec![missing_capability.clone()]),
        Fact::Known(Capability::Expired { slot, .. }) => Ok(vec![slot.clone()]),
        other => Err(format!(
            "研判说「能力不满足」，但快照里没有失败的那个槽名（{other:?}）：\
             规划要核的正是这一项，编不出来就不提交"
        )),
    }
}

/// 本次改组要盖号的包。`Release` 不改写修订（差量里没有新修订可落）。
///
/// 增援的新包 `expected_revision` 为 `None`：它还没有过任何一次改组，
/// 库侧指针本来就是空的，填一个「我看到的修订」反而是假话。
fn packages_for(
    outcome: &bod_app::collaboration_plan::ReorgOutcome,
    package_id: &str,
    next_revision: &str,
    current_revision: &str,
    reinforcement: Option<&str>,
) -> Vec<bod_app::store::generations::PackageAssignment> {
    use bod_app::collaboration_plan::{DeltaKind, ReorgOutcome};
    use bod_app::store::generations::PackageAssignment;

    let ReorgOutcome::Changes(delta) = outcome else {
        return Vec::new();
    };
    match delta.kind {
        DeltaKind::Transfer => vec![PackageAssignment {
            issue_uid: package_id.to_string(),
            revision_id: Some(next_revision.to_string()),
            expected_revision: Some(current_revision.to_string()),
        }],
        DeltaKind::Reinforcement => vec![PackageAssignment {
            issue_uid: reinforcement.unwrap_or(package_id).to_string(),
            revision_id: Some(next_revision.to_string()),
            expected_revision: None,
        }],
        DeltaKind::Release => vec![PackageAssignment {
            issue_uid: package_id.to_string(),
            revision_id: None,
            expected_revision: Some(current_revision.to_string()),
        }],
    }
}

fn coordination_regroup(flags: &[String]) -> Result<String, String> {
    use bod_app::collaboration_plan::{ReorgInput, ReorgOutcome, ReorgPlan};
    use bod_app::coordination_run::{Branch, TriggerKind};
    use bod_app::domain::coordination::{
        Fact, NextAction, TaskAssessment, TriggerReason, WorkPackageRef,
    };
    use bod_app::store::coordination_facts::{BudgetProbe, CoordinationFactsRequest};
    use bod_app::store::generations::{RegroupRequest, RunContext, RunOutcome};

    let mut db: Option<std::path::PathBuf> = None;
    let mut company = "company-default".to_string();
    let mut package: Option<String> = None;
    let mut revision: Option<String> = None;
    let mut next_revision: Option<String> = None;
    let mut evidence_revision: Option<i64> = None;
    let mut budget_raw: Option<String> = None;
    let mut trigger: Option<TriggerReason> = None;
    let mut run_trigger: Option<TriggerKind> = None;
    let mut gap_raw: Option<String> = None;
    let mut reinforcement: Option<String> = None;
    let mut temporary_grants: Vec<String> = Vec::new();
    let mut allow_release = false;
    let mut in_flight_runs: Option<usize> = None;
    let mut declared_generation: Option<u64> = None;
    let mut json = false;
    let mut index = 0;
    while index < flags.len() {
        match flags[index].as_str() {
            "--db" => {
                db = Some(std::path::PathBuf::from(flag_arg(flags, index, "--db")?));
                index += 2;
            }
            "--company" => {
                company = flag_arg(flags, index, "--company")?;
                index += 2;
            }
            "--package" => {
                package = Some(flag_arg(flags, index, "--package")?);
                index += 2;
            }
            "--revision" => {
                revision = Some(flag_arg(flags, index, "--revision")?);
                index += 2;
            }
            "--next-revision" => {
                next_revision = Some(flag_arg(flags, index, "--next-revision")?);
                index += 2;
            }
            "--evidence-revision" => {
                let raw = flag_arg(flags, index, "--evidence-revision")?;
                evidence_revision = Some(
                    raw.parse::<i64>()
                        .map_err(|_| format!("--evidence-revision 需要整数，收到 {raw}"))?,
                );
                index += 2;
            }
            "--budget" => {
                budget_raw = Some(flag_arg(flags, index, "--budget")?);
                index += 2;
            }
            "--trigger" => {
                let raw = flag_arg(flags, index, "--trigger")?;
                trigger = Some(TriggerReason::parse(&raw).ok_or_else(|| {
                    let values: Vec<&str> = TriggerReason::ALL
                        .iter()
                        .map(|item| item.as_str())
                        .collect();
                    format!(
                        "--trigger 只接受研判侧的十种来源（{}），收到 {raw}",
                        values.join(" / ")
                    )
                })?);
                index += 2;
            }
            "--run-trigger" => {
                let raw = flag_arg(flags, index, "--run-trigger")?;
                run_trigger = Some(TriggerKind::parse(&raw).ok_or_else(|| {
                    let values: Vec<&str> =
                        TriggerKind::ALL.iter().map(|item| item.as_str()).collect();
                    format!(
                        "--run-trigger 只接受运行记录的五种来源（{}），收到 {raw}",
                        values.join(" / ")
                    )
                })?);
                index += 2;
            }
            "--gap" => {
                gap_raw = Some(flag_arg(flags, index, "--gap")?);
                index += 2;
            }
            "--reinforcement-package" => {
                reinforcement = Some(flag_arg(flags, index, "--reinforcement-package")?);
                index += 2;
            }
            "--revoke-grant" => {
                temporary_grants.push(flag_arg(flags, index, "--revoke-grant")?);
                index += 2;
            }
            "--allow-release" => {
                allow_release = true;
                index += 1;
            }
            "--expected-generation" => {
                let raw = flag_arg(flags, index, "--expected-generation")?;
                let parsed = raw.parse::<u64>().map_err(|_| {
                    format!(
                        "--expected-generation 需要正整数，收到 {raw}：代次是序号，不是任意整数"
                    )
                })?;
                // 代次从第 1 代起（`latest_generation` 无行时按 1 解释）。声明 0 必然判 stale，
                // 而报错会说「规划时是第 0 代，当前是第 1 代」——把参数错误说成「代次变了」。
                if parsed == 0 {
                    return Err("--expected-generation 不接受 0：组织代次从第 1 代起，\
                         声明 0 只会被读成「代次已变」而不是「参数写错」"
                        .to_string());
                }
                declared_generation = Some(parsed);
                index += 2;
            }
            "--in-flight-runs" => {
                let raw = flag_arg(flags, index, "--in-flight-runs")?;
                in_flight_runs = Some(
                    raw.parse::<usize>()
                        .map_err(|_| format!("--in-flight-runs 需要非负整数，收到 {raw}"))?,
                );
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            other => {
                return Err(format!(
                    "coordination regroup 不支持参数 {other}\n\n{USAGE}"
                ));
            }
        }
    }

    let db = db.ok_or_else(|| format!("coordination regroup 需要 --db <数据库路径>\n\n{USAGE}"))?;
    let package = package
        .ok_or_else(|| format!("coordination regroup 需要 --package <工作包>\n\n{USAGE}"))?;
    let revision = revision.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --revision <工作包当前修订>：\
             研判针对的是**某一版**，不是「这个包」\n\n{USAGE}"
        )
    })?;
    let next_revision = next_revision.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --next-revision <本次要落的修订>：命令不生成标识\n\n{USAGE}"
        )
    })?;
    let evidence_revision = evidence_revision.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --evidence-revision <整数>：运行记录与证据围栏都读它\n\n{USAGE}"
        )
    })?;
    let budget_raw = budget_raw.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --budget <范围类:范围:维度[:币种]>：\
             预算维度不由命令替调用方挑\n\n{USAGE}"
        )
    })?;
    let trigger = trigger.ok_or_else(|| {
        format!("coordination regroup 需要 --trigger <研判侧来源>：为什么现在要研判\n\n{USAGE}")
    })?;
    let run_trigger = run_trigger.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --run-trigger <运行记录来源>：\
             它与研判侧的 --trigger 是两个值域，不互相映射（design D20 四）\n\n{USAGE}"
        )
    })?;
    let gap_raw = gap_raw.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --gap <主体类:主体:规则修订:触发来源:窗口>：\
             改组必须挂在一条真实缺口上\n\n{USAGE}"
        )
    })?;
    let in_flight_runs = in_flight_runs.ok_or_else(|| {
        format!(
            "coordination regroup 需要 --in-flight-runs <n>（可给 0）：\
             在途 Run 决定释放与拆包能不能做，而库里没有这件事的单一权威口径\
             （`runs` 与 `invocations` 的终态集合不同），所以由调用方明确给出，不默认成 0\n\n{USAGE}"
        )
    })?;
    let gap = parse_gap_arg(&company, &gap_raw)?;
    let budget_parts = parse_budget_arg(&budget_raw)?;

    let principal = cli_principal()?;
    let actor = principal.id.as_str().to_string();
    let now = now_ms();
    let mut store = bod_app::store::SqliteStore::open(&db, &BodConfig::default())
        .map_err(|err| format!("coordination regroup 打开数据库失败：{err}"))?;

    // ---- 事务外：装配 → 研判 → 规划（三步都只读） ----
    let (snapshot, assessment, planning) = {
        let port = store.coordination_facts();
        let request = CoordinationFactsRequest {
            company_id: &company,
            package: WorkPackageRef::new(package.clone(), revision.clone()),
            trigger,
            evidence_revision: Fact::Known(evidence_revision.max(0) as u64),
            // 本次命令**不读历史研判基线**：`coordination_runs` 里有上次运行的触发修订，
            // 但「上次运行」是否等于「上次研判」需要一条明确口径，本项不替它定。
            // 缺基线时研判给局部重验，这个方向是安全的（多验一次，不是少验一次）。
            last_assessed_revision: Fact::Missing,
            impact: vec![WorkPackageRef::new(package.clone(), revision.clone())],
            budget: BudgetProbe {
                scope_kind: budget_parts.0,
                scope_id: &budget_parts.1,
                dimension: budget_parts.2,
                currency: &budget_parts.3,
            },
            now_ms: now,
        };
        let snapshot = port
            .assemble(&request)
            .map_err(|err| format!("装配失败：{}（{}）", err.explain(), err.as_code()))?;
        let assessment = TaskAssessment::assess(&snapshot);
        let planning = port
            .planning_candidates(&company, &package)
            .map_err(|err| format!("候选装配失败：{}（{}）", err.explain(), err.as_code()))?;
        (snapshot, assessment, planning)
    };

    // ---- 规划：不调规划就能定的分支先定下来，`planning_calls` 才是真话 ----
    let (outcome, planning_calls) = match ReorgPlan::settle_without_planning(&assessment) {
        Some(outcome) => (outcome, 0),
        None => {
            let required = required_capabilities(&snapshot, &assessment)?;
            let input = ReorgInput {
                package_id: package.clone(),
                // 现任只认认领记录：研判的回落（认领 → 被指派者）在库层做过一次，
                // 但那一层已经决定这条分支走不走得下去——请求调整必然有认领。
                current_assignee: match &snapshot.incumbent.claim {
                    Fact::Known(claim) => Fact::Known(claim.claimant.as_str().to_string()),
                    Fact::Missing => Fact::Missing,
                    Fact::Unknown => Fact::Unknown,
                },
                current_revision: revision.clone(),
                next_revision: next_revision.clone(),
                required_capabilities: required,
                // 范围键取项目 id：候选的 `granted_scopes` 就是按项目键投影的。
                scope: planning.project_id.clone(),
                candidates: planning.candidates.clone(),
                reinforcement_package: reinforcement.clone(),
                temporary_grants: temporary_grants.clone(),
                allow_release,
                in_flight_runs,
            };
            (ReorgPlan::plan(&assessment, &input), 1)
        }
    };

    let branch = Branch::parse(assessment.next.branch_str()).ok_or_else(|| {
        format!(
            "内部分支 {} 不在 Branch 枚举里：运行记录写不下去，不猜一个",
            assessment.next.branch_str()
        )
    })?;
    // 代次 CAS 值：调用方声明优先，没声明才取本次装配的快照。
    //
    // 为什么两者可以不同：研判看的是**现状**（拿过期事实去研判，分支本身就会判错），
    // 而 CAS 比的是**规划者做判断时看到的那一版**——那是调用方才知道的事。
    // 混成一个值，就让「我规划时看到第 1 代」无处表达，D06 的「旧代次结果不能写入」
    // 在命令层根本没有入口（只能在库层传一个旧值，那不算端到端）。
    //
    // 这个参数只**增加**拒绝：库层唯一的代次围栏不变（`expected != current` → `StaleGeneration`），
    // 不传时行为与之前逐字一致。它不构成新的放行路径——声明值比当前值大，同样被拒。
    let expected_generation = match declared_generation {
        Some(declared) => declared,
        None => match snapshot.generation {
            Fact::Known(generation) => generation,
            Fact::Missing | Fact::Unknown => {
                return Err("组织代次读不出来：没有代次就没有可递交的 CAS 值".to_string());
            }
        },
    };
    let considered: Vec<String> = planning
        .candidates
        .iter()
        .map(|candidate| candidate.principal_id.clone())
        .collect();
    let request = RegroupRequest {
        company_id: company.clone(),
        project_id: planning.project_id.clone(),
        actor: actor.clone(),
        gap,
        evidence_revision,
        expected_generation,
        packages: packages_for(
            &outcome,
            &package,
            &next_revision,
            &revision,
            reinforcement.as_deref(),
        ),
        candidates: considered,
        // 排除理由只有一句：`choose` 的结论就是一句话（谁缺哪一项 / 几个明确不合格）。
        // 不在这里逐人编造理由——那会变成第二份判定。
        exclusions: match &outcome {
            ReorgOutcome::Blocked { reason } => vec![reason.clone()],
            _ => Vec::new(),
        },
        created_at_ms: now,
    };
    let run = RunContext {
        run_id: format!("coord-{}-{}", std::process::id(), now),
        trigger_kind: run_trigger,
        branch,
        planning_calls,
        claim_id: match &snapshot.incumbent.claim {
            Fact::Known(claim) => Some(claim.claim_id.as_str().to_string()),
            _ => None,
        },
        recorded_at_ms: now,
    };

    // ---- 事务内：提交 + 同事务留痕（唯一入口） ----
    let settled = commit_or_rollback(&mut store, |uow| {
        // `recheck` 留空是有意的：授权复核（`dispatch_standing`）、证据围栏、修订围栏
        // 与代次 CAS 全在库层，这里再传一个闭包只会变成「看起来复核过」。
        uow.commit_regroup_with_run(&request, &outcome, &run, |_| Ok(()))
    })
    .map_err(|err| write_failure(&err, String::new()))?;

    // 结论一律从**运行记录**读：它是库层根据同一次尝试写下的，
    // 而不是命令这边对结果再解释一遍（解释两遍就会有两份会漂的结论）。
    let record = match &settled {
        RunOutcome::Settled { run, .. } | RunOutcome::Rejected { run, .. } => run,
    };
    let commit_outcome = record.draft.commit_outcome;
    let note = record.draft.commit_note.clone();
    let decision = match &outcome {
        ReorgOutcome::Continue { note } => format!("不调整：{note}"),
        ReorgOutcome::Blocked { reason } => format!("改不了：{reason}"),
        ReorgOutcome::Changes(delta) => format!("{}：{}", delta.kind.as_str(), delta.note),
    };
    let unmet = match &assessment.next {
        NextAction::RequestAdjustment { unmet } => Some(unmet.as_str()),
        _ => None,
    };
    // 重验范围只在局部重验这一支有意义：`package` 是「只碰这个包」，
    // `group` 是「依赖覆盖不足，要扩大复核」。A-T1 要的「直接重验**受影响目标**」
    // 就落在这一格——不给它，「局部」与「扩大」在输出上无法区分。
    let revalidation_scope = match &assessment.next {
        NextAction::LocalRevalidate { scope } => Some(scope.as_str()),
        _ => None,
    };
    let wiring = match assessment.wiring {
        bod_app::domain::coordination::ActionWiring::Wired => "wired",
        bod_app::domain::coordination::ActionWiring::DownstreamUnwired { .. } => {
            "downstream-unwired"
        }
        bod_app::domain::coordination::ActionWiring::JudgmentUnwired { .. } => "judgment-unwired",
    };

    if json {
        let candidates: Vec<serde_json::Value> = planning
            .candidates
            .iter()
            .map(|candidate| {
                serde_json::json!({
                    "principal_id": &candidate.principal_id,
                    "capability": list_fact(&candidate.capabilities),
                    "granted_scopes": list_fact(&candidate.granted_scopes),
                    "capacity": bool_fact(&candidate.capacity_available, "available", "saturated"),
                    "independence": bool_fact(&candidate.independent, "independent", "conflict"),
                })
            })
            .collect();
        let rendered = serde_json::json!({
            "run_id": &record.run_id,
            "company_id": &company,
            "project_id": &request.project_id,
            "package": &package,
            "revision": &revision,
            "next_revision": &next_revision,
            "trigger": trigger.as_str(),
            "run_trigger": run_trigger.as_str(),
            "branch": assessment.next.branch_str(),
            "wiring": wiring,
            "unmet": unmet,
            "revalidation_scope": revalidation_scope,
            "decision": decision,
            // 研判依据逐项给出。待决分支（`pending`）没有 `unmet`——它本来就不是
            // 「哪一项不合格」，而是「判不了」；这时唯一能说明卡在哪的就是这份依据。
            // 只给不合格那一项是不够的：读的人需要看到「前面几项是查过的」。
            "basis": assessment
                .basis
                .iter()
                .map(|item| serde_json::json!({
                    "field": item.field,
                    "observed": item.observed,
                }))
                .collect::<Vec<_>>(),
            "candidates": candidates,
            "commit_outcome": commit_outcome.as_str(),
            "commit_note": &note,
            "generation_before": record.draft.generation_before,
            "generation_after": record.draft.generation_after,
            // 调用方声明的 CAS 值（`null` = 没声明、用的是本次快照）。
            // 与前后代次分开给，否则「声明旧值被拒」会被读成「库里的代次没动」。
            "generation_declared": declared_generation,
        });
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "协调运行 {}：{company} / {} / {package}@{revision} → {next_revision}",
        record.run_id, request.project_id
    );
    let _ = writeln!(
        out,
        "  研判：分支 {}（接线 {wiring}）；触发 {}（运行来源 {}）",
        assessment.next.branch_str(),
        trigger.as_str(),
        run_trigger.as_str()
    );
    if let Some(unmet) = unmet {
        let _ = writeln!(out, "  缺口类别：{unmet}");
    }
    if let Some(scope) = revalidation_scope {
        // 两种范围的处置不同：包级只重验本包，组级说明依赖覆盖不足、要扩大复核（A-T1 原文）。
        let _ = writeln!(
            out,
            "  重验范围：{}（{}）",
            scope,
            if scope == "package" {
                "只碰这个包"
            } else {
                "依赖覆盖不足，要扩大复核"
            }
        );
    }
    // 依据逐项写出，而不是只在「不合格」那一支给一个类别：待决（`pending`）既没有
    // 不合格项也没有类别，别的分支也可能有第二项值得看。不打印依据时，
    // 「预算耗尽」与「能力判不了」在屏幕上长得一样——P01 要求「返回缺口」，
    // 一个说不清缺在哪的回话不算返回了缺口。
    if !assessment.basis.is_empty() {
        let rendered: Vec<String> = assessment
            .basis
            .iter()
            .map(|item| format!("{}={}", item.field, item.observed))
            .collect();
        let _ = writeln!(out, "  研判依据：{}", rendered.join("；"));
    }
    let _ = writeln!(out, "  规划：{decision}");
    if planning.candidates.is_empty() {
        let _ = writeln!(out, "  候选：0 人（本项目没有活跃成员）");
    } else {
        let _ = writeln!(out, "  候选：{} 人", planning.candidates.len());
        for candidate in &planning.candidates {
            let _ = writeln!(
                out,
                "    {} 能力 {} / 授权 {} / 容量 {} / 独立性 {}",
                candidate.principal_id,
                list_fact(&candidate.capabilities),
                list_fact(&candidate.granted_scopes),
                bool_fact(&candidate.capacity_available, "available", "saturated"),
                bool_fact(&candidate.independent, "independent", "conflict")
            );
        }
    }
    let _ = writeln!(
        out,
        "  组织代次：{} → {}",
        record.draft.generation_before, record.draft.generation_after
    );
    // 声明值单独一行：不加这一行，「提交被拒」与「代次没动」看起来是同一件事。
    if let Some(declared) = declared_generation {
        let _ = writeln!(
            out,
            "  代次声明：第 {declared} 代（调用方给的 CAS 值；库层提交前读到的是第 {} 代）",
            record.draft.generation_before
        );
    }
    if note.is_empty() {
        let _ = writeln!(out, "  提交：{}", commit_outcome.as_str());
    } else {
        let _ = writeln!(out, "  提交：{}（{note}）", commit_outcome.as_str());
    }
    if commit_outcome != bod_app::coordination_run::CommitOutcome::Committed {
        let _ = writeln!(
            out,
            "  权威状态没有被写入；这次运行本身已记进 coordination_runs（run_id 见上）。"
        );
    }
    Ok(out)
}

/// 三态列表事实的显示：`missing` / `unknown` / 命中的键（空列表显示 `none`）。
fn list_fact(fact: &bod_app::domain::coordination::Fact<Vec<String>>) -> String {
    match fact {
        bod_app::domain::coordination::Fact::Known(values) if values.is_empty() => {
            "none".to_string()
        }
        bod_app::domain::coordination::Fact::Known(values) => values.join(","),
        bod_app::domain::coordination::Fact::Missing => "missing".to_string(),
        bod_app::domain::coordination::Fact::Unknown => "unknown".to_string(),
    }
}

/// 三态布尔事实的显示：值用调用方给的词，缺依据时如实写缺什么。
fn bool_fact(fact: &bod_app::domain::coordination::Fact<bool>, yes: &str, no: &str) -> String {
    match fact {
        bod_app::domain::coordination::Fact::Known(true) => yes.to_string(),
        bod_app::domain::coordination::Fact::Known(false) => no.to_string(),
        bod_app::domain::coordination::Fact::Missing => "missing".to_string(),
        bod_app::domain::coordination::Fact::Unknown => "unknown".to_string(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(output) => print!("{output}"),
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static FILE_COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_config(content: &str) -> std::path::PathBuf {
        let n = FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("bod-config-test-{}-{n}.toml", std::process::id()));
        fs::write(&path, content).expect("写测试配置应成功");
        path
    }

    #[test]
    fn default_explain_covers_every_schema_field() {
        let args = vec!["config".to_string(), "explain".to_string()];
        let out = run(&args).expect("默认 explain 应成功");
        for field in FIELD_DOCS {
            assert!(out.contains(&format!("[{}]", field.path)));
            assert!(out.contains(field.semantics));
        }
        assert!(out.contains("文件覆盖：0"));
    }

    #[test]
    fn schema_command_lists_all_defaults() {
        let args = vec!["config".to_string(), "schema".to_string()];
        let out = run(&args).expect("schema 应成功");
        for field in FIELD_DOCS {
            assert!(out.contains(field.path));
            assert!(out.contains(field.default));
        }
    }

    #[test]
    fn validate_command_accepts_partial_config() {
        let path = temp_config("[server]\nlisten = \"127.0.0.1:8080\"\n");
        let p = path.to_string_lossy().to_string();
        let args = vec![
            "config".to_string(),
            "validate".to_string(),
            "--file".to_string(),
            p,
        ];
        let out = run(&args).expect("合法配置应通过校验");
        assert!(out.contains("文件覆盖 1 个字段"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn validate_command_rejects_unknown_field() {
        let path = temp_config("[server]\nauth_require = true\n");
        let p = path.to_string_lossy().to_string();
        let args = vec![
            "config".to_string(),
            "validate".to_string(),
            "--file".to_string(),
            p,
        ];
        let err = run(&args).expect_err("未知字段必须被拒绝");
        assert!(err.contains("server.auth_require"), "实际错误: {err}");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn conformance_command_lists_every_section_without_overall_badge() {
        let args = vec!["conformance".to_string(), "--fake-only".to_string()];
        let out = run(&args).expect("conformance --fake-only 应成功");
        for needle in [
            "适配器版本",
            "协议",
            "平台",
            "生成日期",
            "能力分项",
            "用例分项",
            "启用判定",
            "结论口径",
            "不可归约为单一通过标记",
        ] {
            assert!(out.contains(needle), "报告缺少 {needle}:\n{out}");
        }
        assert!(!out.contains("PASS"), "CLI 不得输出整体通过标记:\n{out}");
        // 未测能力如实出现，不被隐藏。
        assert!(out.contains("not_declared") || out.contains("declared_unsupported"));
        assert!(
            out.contains("不提供生产能力"),
            "Fake 的生产能力排除说明必须出现"
        );
    }

    #[test]
    fn conformance_json_is_a_valid_document_without_passing_flag() {
        let args = vec![
            "conformance".to_string(),
            "--fake-only".to_string(),
            "--json".to_string(),
        ];
        let out = run(&args).expect("conformance --json 应成功");
        let value: serde_json::Value =
            serde_json::from_str(&out).expect("输出必须是合法 JSON 文档");
        let reports = value["reports"].as_array().expect("reports 必须是数组");
        assert_eq!(reports.len(), 1);
        assert!(reports[0]["capabilities"].as_array().unwrap().len() >= 13);
        assert!(reports[0]["cases"].as_array().unwrap().len() >= 10);
        assert_eq!(reports[0]["verdict"]["reducible"], false);
        assert!(value.get("passed").is_none(), "不得有单一通过标记");
    }

    #[test]
    fn adapter_capabilities_rejects_unknown_level_before_touching_the_adapter() {
        let args = vec![
            "adapter".to_string(),
            "capabilities".to_string(),
            "--need".to_string(),
            "l9".to_string(),
        ];
        let err = run(&args).expect_err("未知等级必须失败");
        assert!(err.contains("--need 只接受 l1 / l2 / l3"), "{err}");
    }

    #[test]
    fn conformance_rejects_unknown_flag() {
        let args = vec!["conformance".to_string(), "--bogus".to_string()];
        let err = run(&args).expect_err("未知参数必须失败");
        assert!(err.contains("不支持参数 --bogus"));
    }

    #[test]
    fn release_check_lists_every_item_and_never_claims_supported() {
        let args = vec![
            "adapter".to_string(),
            "release-check".to_string(),
            "--need".to_string(),
            "l3".to_string(),
        ];
        let out = run(&args).expect("release-check 应成功");
        for item in [
            "stop_restart",
            "replay_reconnect",
            "effect_authorization",
            "account_budget",
            "acceptance_evidence",
            "log_redaction",
        ] {
            assert!(out.contains(item), "缺少验收项 {item}:\n{out}");
        }
        // 本机适配器未声明去重保留期，这一项必须是 fail 而不是「大概可以」。
        assert!(out.contains("no_dedup_retention"), "{out}");
        assert!(out.contains("结论: blocked"), "{out}");
        assert!(
            !out.contains("结论: releasable"),
            "证据不足时不得给出可发布结论:\n{out}"
        );
        // 三处一致必须真的比对过，并列出范围。
        assert!(out.contains("能力缺失三处一致"), "{out}");
        assert!(out.contains("recovery"), "{out}");
    }

    #[test]
    fn release_check_flags_credentials_in_logs_without_echoing_them() {
        let n = FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("bod-release-log-{}-{n}.log", std::process::id()));
        fs::write(
            &path,
            "boot ok\nAuthorization: Bearer sk-live-abcdefghijklmnopqrstuvwxyz012345\n",
        )
        .expect("写测试日志应成功");
        let args = vec![
            "adapter".to_string(),
            "release-check".to_string(),
            "--logs".to_string(),
            path.to_string_lossy().to_string(),
        ];
        let out = run(&args).expect("release-check --logs 应成功");
        assert!(out.contains("credentials_in_logs"), "{out}");
        assert!(
            !out.contains("sk-live-abcdefghijklmnopqrstuvwxyz012345"),
            "输出不得包含原始凭据:\n{out}"
        );
        assert!(out.contains("<redacted:"), "证据必须保留脱敏后的行:\n{out}");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn release_check_json_is_a_document_with_per_item_states() {
        let args = vec![
            "adapter".to_string(),
            "release-check".to_string(),
            "--need".to_string(),
            "l2".to_string(),
            "--json".to_string(),
        ];
        let out = run(&args).expect("release-check --json 应成功");
        let value: serde_json::Value =
            serde_json::from_str(&out).expect("输出必须是合法 JSON 文档");
        assert_eq!(value["schema"], "bod.release.acceptance/v1");
        let checks = value["checks"].as_array().expect("checks 必须是数组");
        assert_eq!(checks.len(), 6);
        assert_eq!(value["verdict"]["releasable"], false);
        assert!(value.get("passed").is_none(), "不得有单一通过标记");
        assert_eq!(value["alignment"]["compared"], true);
    }

    #[test]
    fn release_check_rejects_unknown_level_before_touching_the_adapter() {
        let args = vec![
            "adapter".to_string(),
            "release-check".to_string(),
            "--need".to_string(),
            "l9".to_string(),
        ];
        let err = run(&args).expect_err("未知等级必须失败");
        assert!(err.contains("--need 只接受 l1 / l2 / l3"), "{err}");
    }

    #[test]
    fn unknown_command_returns_usage() {
        let args = vec!["bogus".to_string()];
        let err = run(&args).expect_err("未知命令必须失败");
        assert!(err.contains("用法"));
    }

    /// 显式 `--db` 指向不存在的文件：必须失败，且不得顺手创建它。
    ///
    /// 这条挡的是「路径写错 → 建出空库 → 每个请求 404」：那时运维会去查权限，
    /// 而真正的原因是控制面读了一份刚被自己造出来的空库。
    #[test]
    fn explicit_database_must_exist_and_is_never_created() {
        let dir = std::env::temp_dir().join(format!("bod-serve-db-{}-missing", std::process::id()));
        let missing = dir.join("absent.db");
        let err = resolve_database(Some(missing.clone()), &dir.join("default.db"))
            .expect_err("显式路径不存在必须失败");
        assert!(err.contains("--db 指向的数据库不存在"), "{err}");
        assert!(!missing.exists(), "不得创建数据库文件");
    }

    /// 写锁已被占用时，`serve --db` 必须在写出描述文件之前失败，且不得改 epoch。
    #[test]
    fn serve_rejects_second_writer_before_writing_descriptor() {
        let dir = std::env::temp_dir().join(format!(
            "bod-serve-lock-{}-{}",
            std::process::id(),
            FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("建临时目录");
        let db = dir.join("bod.db");
        drop(bod_app::store::SqliteStore::open(&db, &BodConfig::default()).unwrap());
        let _held = bod_app::host_lease::try_lock(&db).unwrap();
        let descriptor = dir.join("host.endpoint.json");
        let err = serve(&[
            "--listen".to_string(),
            "127.0.0.1:0".to_string(),
            "--descriptor".to_string(),
            descriptor.display().to_string(),
            "--db".to_string(),
            db.display().to_string(),
        ])
        .expect_err("第二写者必须失败");
        assert!(
            err.contains("BOD_HOST_ALREADY_RUNNING"),
            "稳定拒绝码必须出现在错误里：{err}"
        );
        assert!(!descriptor.exists(), "失败不得留下描述文件");
        let row = bod_app::store::SqliteStore::open_existing_readonly(&db, &BodConfig::default())
            .unwrap()
            .load_host_runtime("company-default")
            .unwrap();
        assert!(row.is_none(), "未成为写宿主不得写入 epoch");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn readonly_serve_without_a_database_fails_before_writing_descriptor() {
        let dir = std::env::temp_dir().join(format!(
            "bod-serve-ro-{}-{}",
            std::process::id(),
            FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("建临时目录");
        let descriptor = dir.join("host.endpoint.json");
        let err = serve(&[
            "--listen".to_string(),
            "127.0.0.1:0".to_string(),
            "--descriptor".to_string(),
            descriptor.display().to_string(),
            "--readonly".to_string(),
        ])
        .expect_err("只读副本缺库必须失败");
        assert!(
            err.contains("只读副本需要既有业务库"),
            "缺库说明必须出现：{err}"
        );
        assert!(!descriptor.exists(), "失败不得留下描述文件");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn readonly_mount_does_not_take_the_write_lock_or_advance_epoch() {
        let dir = std::env::temp_dir().join(format!(
            "bod-serve-ro-lock-{}-{}",
            std::process::id(),
            FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("建临时目录");
        let db = dir.join("bod.db");
        drop(bod_app::store::SqliteStore::open(&db, &BodConfig::default()).unwrap());
        let writer =
            bod_app::host_lease::claim_write_host(&db, "company-default", &BodConfig::default())
                .unwrap();
        let before = writer.runtime.clone();
        let lock_path = writer.lock_path().to_path_buf();

        let mount = mount_for_serve(Some(&db), "company-default", &BodConfig::default(), true)
            .expect("写宿主持锁时只读副本仍应能挂载");
        assert!(mount.replica, "必须标成只读副本");
        assert!(mount.lock.is_none(), "只读副本不得持有写锁");
        assert!(mount.epoch.is_none(), "只读挂载不得推进 epoch");
        let store = mount.store.expect("只读副本应打开库");
        let loaded = store
            .load_host_runtime("company-default")
            .unwrap()
            .expect("写宿主的世代仍在");
        assert_eq!(loaded, before, "只读挂载不得改 epoch 或 instance_id");
        assert!(lock_path.is_file(), "写者的锁文件必须仍在");
        drop(store);

        let second =
            bod_app::host_lease::claim_write_host(&db, "company-default", &BodConfig::default())
                .unwrap_err();
        assert_eq!(
            second.as_code(),
            bod_app::host_lease::ALREADY_RUNNING,
            "只读并存时写者仍唯一"
        );
        drop(writer);
        let _ = fs::remove_dir_all(&dir);
    }

    /// 缺省库存在时自动挂载：控制面不需要额外参数就能读。
    #[test]
    fn default_database_is_mounted_only_when_it_exists() {
        let dir = std::env::temp_dir().join(format!("bod-serve-db-{}-default", std::process::id()));
        fs::create_dir_all(&dir).expect("建临时目录");
        let existing = dir.join("bod.db");
        fs::write(&existing, b"not-a-real-db").expect("写占位文件");

        let mounted = resolve_database(None, &existing).expect("存在时应挂载");
        assert_eq!(mounted.as_deref(), Some(existing.as_path()));

        let absent = dir.join("nothing.db");
        let not_mounted = resolve_database(None, &absent).expect("不存在不是错误");
        assert!(not_mounted.is_none(), "默认库不存在时不挂载，也不建库");
        assert!(!absent.exists(), "不得创建数据库文件");
        let _ = fs::remove_dir_all(&dir);
    }
}
