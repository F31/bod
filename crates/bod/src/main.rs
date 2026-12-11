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
mod management_commands;
mod member_commands;
mod repository_commands;
mod smoke;
mod subject_commands;
mod tracking_writes;

pub(crate) const USAGE: &str = "\
用法:
  bod repository register --project <项目> --repository-id <ID> --path <仓库> [--json]
  bod repository revoke --project <项目> --repository-id <ID> [--json]
  bod channel register --project <项目> --channel-id <ID> --path <目的地目录> [--descriptor <宿主>] [--correlation <id>] [--decided-at <RFC3339>] [--json]   经宿主登记本地文件渠道
  bod channel revoke --project <项目> --channel-id <ID> [--descriptor <宿主>] [--correlation <id>] [--decided-at <RFC3339>] [--json]   经宿主撤销本地文件渠道
  bod management appoint --project <项目> --manager <负责人> --grant-ref <授权> --command <命令>... [--scope <作用域>] [--expires-at <RFC3339>] [--descriptor <宿主>] [--json]
  bod management revoke --appointment <委任 ID> --version <当前版本> [--descriptor <宿主>] [--json]
  bod management status --project <项目> [--scope <作用域>] [--descriptor <宿主>] [--json]
      负责人任命/撤任/查询：经宿主；epoch 由宿主分配，撤任必须带版本
  bod member add --project <项目> --principal <主体> [--kind user|agent] [--json]   经宿主登记项目成员
  bod subject issue --principal <主体> [--kind user|agent] [--expires-at <毫秒>] [--descriptor <宿主>] [--json]
      签发主体凭据：明文只显示一次。只接受宿主会话密钥（本机 OS 身份）；
      凭据主体不能自我签发/撤销，也不接收 --db/--company/--as
  bod subject revoke <credential_id> [--reason <文本>] [--json]   撤销凭据（幂等），旧令牌下一次请求即失效
  bod subject list [--json]   列出 id/主体/状态/到期；不含摘要与明文
  bod session mint   用长期主体凭据（BOD_SUBJECT_CREDENTIAL 或 --credential）换短期令牌
  bod member remove --project <项目> --principal <主体> [--json]   经宿主停用项目成员
  bod operator add --principal <主体> [--json]   经宿主登记发布操作人（公司范围）
  bod operator remove --principal <主体> [--json]   经宿主停用发布操作人
      以上六条不接受 --db / --company：写库的只有本机宿主（先 `bod serve --db <库>`），
      公司由宿主的本机主体解析；--descriptor 可指定宿主描述文件（默认 $BOD_HOME/host.endpoint.json）
  bod repository enqueue --project <项目> --repository-id <ID> --path <仓库> --request <ID> --target-ref <ref> --candidate <commit> --base-target <commit> --claims <JSON文件> [--json]
  bod repository record-plan --project <项目> --repository-id <ID> --file <JSON文件> [--json]
  bod repository enqueue-plan --project <项目> --repository-id <ID> --path <仓库> --request <ID> --target-ref <ref> --base-target <commit> --plan <修订> --package <工作包> --candidate-revision <修订> [--json]
  bod repository claim --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <版本> --target-head <调用方观察commit> [--json]
  bod repository inspect --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository tree-check --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository host-check --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> --checks <JSON文件> [--timeout-ms <毫秒>] [--json]
  bod repository record-verification --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> --checks <JSON文件> [--timeout-ms <毫秒>] [--json]
  bod repository record-acceptance --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository redeem --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository update-ref --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository accept --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository consume --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --merge <合并commit> [--json]
  bod repository rebuild --project <项目> --repository-id <ID> --path <仓库> --request <ID> --version <当前版本> --new-request <新请求> [--json]
  bod repository retire-unbound --project <项目> --repository-id <ID> --request <ID> --version <当前版本> --reason <原因> [--json]
      repository 命令经宿主：用 --descriptor 指定描述文件（默认 $BOD_HOME/host.endpoint.json）；
      不接受 --db / --company / --as；公司由宿主本机主体解析，仓库观察与 CAS 由宿主采集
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
  bod handoff sample --drill <dir> 引用真实演练记录里的接管耗时（唯一算 4.4 证据的来源）
  bod handoff sample --human-minutes 2.5  口述值：写进报告但标注未附演练记录，不算 4.4 证据
  bod handoff sample --json        同上，输出机器可读结果
  bod handoff drill start --root <d> --operator <名> --task <类别>   开始一次真实演练计时
  bod handoff drill mark --root <d> --step <档位> [--note <文本>]   打一个档位（时间戳由系统写）
  bod handoff drill finish --root <d>   封存：由 last_action→handoff_done 算出接管就绪耗时
  bod handoff drill export --root <d> --out <dir>   导出只读交接快照（handoff.md + 摘要）
  bod handoff drill show --root <d>     查看时间线与读数（--json 输出机器可读）
  bod handoff drill arm --root <d> --arm manual|bod --ready-seconds <s> --interruptions <n> \
      --duplicate-runs <n> --manual-minutes <m> [--context-calls <n>]   记录 5.2 对照实验的一侧读数
  bod smoke                        跑通指派→执行→候选登记→重启找回的最小冒烟
  bod smoke --json                 同上，输出机器可读结果
  bod fault-matrix                 执行 P0 五个核心故障场景并输出实测报告
  bod fault-matrix --json          同上，输出机器可读结果
  bod perf                         实测空闲负担与 §38.2 性能预算可测项
  bod verify-index                 输出 I/G 验证索引与 G-50 结论
  bod observe --db <path>          读现有表算 §9 观测读数（只读；算不出的项单列，不填 0）
  bod observe --db <path> --company <id>   指定公司（默认 company-default）
  bod observe --db <path> --json   同上，输出机器可读结果
  bod coordination gaps --db <path> --package <工作包>   列该包还开着的缺口（只读），
      每条给出可直接粘贴的 --gap；改组必须挂在一条真实缺口上（组级代次行的复合外键）
  bod coordination resume --db <path> --project <项目>   从持久记录装配接续视图（只读），
      列出当前代次、工作包、开放缺口与结果未知的外部动作；不写库、不派发
  bod coordination regroup --package <工作包> --revision <当前修订>
      --next-revision <新修订> [--descriptor <描述文件>]   跑一次协调运行：装配 → 研判 → 规划 → 提交（写命令，经宿主）
      不接受 --db / --company：库与公司由本机宿主决定；先 `bod serve --db <库>`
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
  bod tier decide --issue <工作包> --window <观察窗口> [--descriptor <描述文件>]
      [--required G0..G3]   判一次计算档位，并把结论写进 work_package_tiers（写命令，经宿主）
      不接受 --db / --company：库与公司由本机宿主决定；先 `bod serve --db <库>`，
      --descriptor 指定宿主描述文件（默认 $BOD_HOME/host.endpoint.json）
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
  bod tracking import --key <幂等键> --project <项目> --locator <定位> [--descriptor <描述文件>]
      登记一个外部来源并挂到跟踪项上（写命令：经本机宿主落库，不自己打开数据库）
      --connection <id> / --object-type <类型> / --provider-object-id <稳定 ID>  连接器来源的身份
      只给定位不给稳定 ID 时进「候选」，等负责人确认后才成为来源身份
      --digest <内容摘要>   给了就由导入顺带登记一条来源修订（连接器随后的部署观察
      靠它认「依据哪一版」），回执里的 source_revision_id 就是那一行的 ID
      不给只登记身份，随后的连接器观察会被拒
      --target <客户>:<环境>[:<部署单元>]   可重复；导入声明这次交付覆盖谁，缺的建、有的不重建
      --title <标题> / --requirement <用户要求> / --owner <负责人>   缺省：标题取定位、负责人取导入者
      --correlation <id> / --decided-at <RFC3339>   审计用；缺省取宿主受理时刻
      --json   机器可读；与重复执行时的重放结果同形
  bod tracking import-git --descriptor <描述文件> --key <幂等键> --project <项目> --connection <已登记仓库> --path <仓库> --ref <引用>
      从已登记的本地 Git 仓库导入一次真实提交（写命令，经本机宿主）。
      引用是定位，身份是宿主读到的完整对象 ID。--path 是本机路径：宿主与服务同机。
      不接受 --commit / --digest / --object-type / --provider-object-id：那些必须由 Git 读出。
      导入前与入库事务内复核项目成员、连接撤销和目录身份。不外发。
      不接受 --db / --company / --as：库由宿主决定、公司由宿主的本机主体解析、主体不自报。
      --title / --requirement / --owner / --correlation / --decided-at / --json  同 import
  bod tracking link --id <跟踪项> --key <幂等键> --expected-version <版本> [--descriptor <描述文件>]
      追加一条关联（写命令，经本机宿主）：--source <来源 ID> 或 --work-package <工作包修订>，二选一
      --expected-version 取自 `bod tracking --id <跟踪项> --json` 的 version；
      版本不一致会拒绝（并读出当前版本），重读后带上新版本重试即可
      --target <客户>:<环境>[:<部署单元>]   可重复；已有目标按身份命中，缺的才新建
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（含 link_id、appended、version、created_targets、replayed）
  bod tracking accept --id <跟踪项> --target <客户>:<环境>[:<部署单元>] \
      --artifact-revision <修订> --digest <摘要> --accepted-at <RFC3339> \
      --signer <签署人> [--signer-role <角色>] [--note <文本>] --key <幂等键> [--descriptor <描述文件>]
      登记客户签收回执（经宿主）；不写内部接受、不改覆盖判定
  bod retention rotate --record <JSONL 路径> [--keep <N>]
      保留最近 N 行，其余移入 <路径>.1；已有 .1 时拒绝覆盖
  bod retention runs --record <JSONL 路径> [--limit <N>] [--fail-on-anomaly] [--json]
      读取本地运行记录，列出最近运行；有坏行或执行时跳过项即报异常
  bod retention sweep [--apply --confirm <计划摘要>] [--record <JSONL 路径>] [--descriptor <描述文件>] [--json]
      到期材料删除入口（可交 cron）：默认打印计划与摘要；--apply 需摘要匹配，仍逐项走门禁
  bod retention review [--descriptor <描述文件>] [--json]
      只读到期复核：列出当前项目内已到保留期的材料与已导出副本；不删除、不写回执
  bod impact edge --project <项目> --from <依赖方修订> --to <被依赖修订> \
      --kind requires|implements|verifies|built_from|deployed_to --basis <依据> \
      [--scope <范围>] [--descriptor <描述文件>] [--json]
      登记显式依赖边（方向：from 依赖 to）；项目成员才可写
  bod impact preview --project <项目> --revision <工作包修订> [--compare-to <旧修订>] [--descriptor <描述文件>] [--json]
      只读影响预览：有依赖边时按边反向扩散，否则按工作包关联列候选影响面并写未知
  bod tracking attach --id <跟踪项> --target <客户>:<环境>[:<部署单元>] --file <本地文件> \
      --key <幂等键> [--file-name <展示名>] [--content-type <MIME>] [--descriptor <描述文件>]
      登记附件引用（经宿主）：宿主先把字节写入 CAS，再登记材料与目标引用；不写内部接受
  bod tracking observe --id <跟踪项> --key <幂等键> [--descriptor <描述文件>]
      登记一条观察（写命令）：经本机宿主落库，不再自己打开数据库；
      没有宿主时回 BOD_HOST_UNAVAILABLE，不会退化成直连
      --target <客户>:<环境>[:<部署单元>] 恰好一个
      --kind deployment|rollback|manual-evidence   必填：部署与回滚是两件不同的事实
      --observed-at <RFC3339>   必填，业务时间（来源时间）；不默认取现在——晚到补录不能记成今天
      --content-kind execution-report|test-result|customer-environment-observation|customer-signoff
          内容语义（这条证据证明了什么）；省略为未分类，读侧不从来源渠道推断
      --source-kind connector|manual|internal   缺省：人工补证=manual，部署/回滚=connector
      --source-revision <修订 ID>   声称 connector 时必填（导入回执的 source_revision_id，
      形如 dsr-…；内容摘要不是 ID），否则「连接器观察」只是自报
      --source-ref <定位> / --revision <部署修订> / --digest <摘要> / --artifact-revision <制品修订>
      --note <备注>   人工补证的授权范围与复验依据（空备注由写入原语拒绝）
      --delegation <委任 ID>   持续观察才给；到期/撤权/目标不符会拒绝，一次性补证不用给
      本命令不写 authorized：授权范围由 §34.12 判定，未实现前一律 0
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读
  bod tracking draft --id <跟踪项> --key <幂等键> --purpose <用途> [--descriptor <描述文件>]
      装配草稿（写命令，经本机宿主）：--target <客户>:<环境>[:<部署单元>] 恰好一个
      --recipient <收件人>   可重复；缺省取目标客户 ID；--reference / --gap 可重复
      --text <正文>   缺省用规则摘要装配（无模型路径）；不外发——发送是 send 的事
      证据修订与缺口由当前事实派生，不接受命令行自报
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（draft_id、evidence_revision、summary 等）
  bod tracking send --id <跟踪项> --draft <草稿 ID> --key <幂等键> [--descriptor <描述文件>]
      提交发送意图：--text-revision <已审修订> --evidence-revision <已审证据修订>
      --target-channel <渠道标识>   只登记意图，不调用渠道；送达状态恒为 unknown
      需要发布操作人授权（Release），项目成员身份不够
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（send_intent_id、registered、delivery_status）
  bod tracking send-check --intent <发送意图> [--descriptor <描述文件>]
      出站前重验点：授权/证据/目标/账号任一变化即转待重审；放行也不代表已外发
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（ready、note）
  bod tracking upload --intent <发送意图> --project <项目> --connection <已登记渠道> [--descriptor <描述文件>]
      把已审草稿正文写入已登记的本地目录（写命令，经本机宿主）。受理是 send，本命令才外调。
      外调前复核发布授权、证据与目录身份。回执按内容 SHA-256 持久化。结果未知不得重发。
      目的地只在 `bod channel register --path` 时绑定，所以不接受 --path；
      也不接受 --digest / --as：摘要由写出后读回，主体由本机账户确定。
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（send_intent_id、content_sha256、outbound_calls、replayed）
  bod tracking send-reconcile --intent <发送意图> --result unknown|not-dispatched [--descriptor <描述文件>]
      回包丢失先对账；不重发、不记失败、不写送达
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（result、intent_status、delivery_status）
  bod tracking dispatch --id <跟踪项> --target <目标 ID> [--descriptor <描述文件>]
      --project <项目> --artifact-revision <已接受制品版本>
      --verdict <当前判定> --verdict-evidence <判定依据的证据修订>
      --channel deploy --dest-environment <环境> --dest-identity <部署身份>
      受理分发意图：六项任一缺失即拒，不留下可外调意图，不调用渠道
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（dispatch_id、replayed、delivery_status）
  bod tracking dispatch-check --dispatch <分发意图> [--descriptor <描述文件>]
      出站前按原绑定重验：通道策略或判定失效即转待复核；放行也不代表已外发
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（ready、status、note）
  bod tracking deploy-correct --dispatch <原分发意图> [--descriptor <描述文件>]
      --revision <获准修订> --grant <部署授予> [--approval <逐次批准>] --key <幂等键>
      部署纠正（MP-T6）：新动作，关联原分发行，独立授权，不改写原行、不外发
      目标与目的地由原动作决定，不接受调用方另填；原动作结果未知则拒并要求先对账
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（correction_id、replayed、original_dispatch_id）
  bod tracking correct --id <跟踪项> --key <幂等键> [--descriptor <描述文件>]
      追加更正对象（写命令，经本机宿主）：--previous <发送意图> --operation withdraw|supersede --reason <原因>
      --target <客户>:<环境>[:<部署单元>]   至少一个受影响目标，可重复
      --replacement <草稿 ID>   supersede 必填、withdraw 不接受
      --downstream <坐标>   已知下游，可重复；只生成待通知行，不宣称已投递
      --downstream-open   还有列不出来的下游；覆盖范围由系统判定，调用方无 coverage 参数
      --correlation <id> / --decided-at <RFC3339>   审计用
      --json   机器可读（correction_id、coverage、downstream_count）
  bod tracking delegate --descriptor <描述文件> --id <跟踪项> --key <幂等键>
      登记持续观察委任（写命令，经本机宿主）：--target <客户>:<环境>[:<部署单元>] 恰好一个
      --principal <主体>   被委任的主体；与执行指派分开记录
      --expires-at <RFC3339> / --frequency-secs <秒> / --budget <条数>   必填，六要素之三
      --allowed-action <动作> / --stop-condition <条件>   可重复，各至少一条
      --correlation <id> / --decided-at <RFC3339>   审计用
      目标必须已挂在跟踪项上：委任不会凭空建客户记录
      --json   机器可读（delegation_id、target_id、state）
  bod tracking delegate-revoke --descriptor <描述文件> --delegation <委任 ID> --key <幂等键>
      撤销委任（写命令，经本机宿主）：--reason <原因> 必填；原委任不改写，撤权另起追加事件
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
  bod serve --config <path>        读取 TOML 配置（未给时用内置默认；文件不合法则拒绝启动）
  bod serve --bootstrap-admin      把公司范围 ManageScope 授给本机账户（只成功一次；不接受主体参数）
  bod serve --node-listen <addr>   另开节点接入监听（ADR-0016；建议 127.0.0.1:0，由 TLS 代理转发）
  bod serve --node-public-url <u>  节点制品上传的公开 https 前缀（前置 TLS 代理地址）
  bod serve --allow-origin <o>     放行一个浏览器来源（如 http://127.0.0.1:4173），可重复；发布产物不应使用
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

/// `bod serve --config` 的加载：未给文件时用内置默认；给了却读不通就拒绝启动。
///
/// 抽成函数是为了让「配置文件真的接到宿主启动」有一条能跑的断言——
/// 仅仅在 `serve` 里写一句 `load_from_str` 而没人测，等于又一次声明。
fn load_serve_config(path: Option<&str>) -> Result<BodConfig, String> {
    match path {
        Some(path) => {
            let text = read_config_file(path)?;
            load_from_str(&text)
                .map(|loaded| loaded.config)
                .map_err(|err| format!("配置文件 {path} 不生效，拒绝启动：{err}"))
        }
        None => Ok(BodConfig::default()),
    }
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
        [cmd, sub, rest @ ..] if cmd == "impact" && sub == "preview" => {
            tracking_writes::impact_preview(rest)
        }
        [cmd, sub, rest @ ..] if cmd == "impact" && sub == "edge" => {
            tracking_writes::impact_edge(rest)
        }
        [cmd, sub, rest @ ..] if cmd == "retention" && sub == "review" => {
            tracking_writes::retention_review(rest)
        }
        [cmd, sub, rest @ ..] if cmd == "retention" && sub == "sweep" => {
            tracking_writes::retention_sweep(rest)
        }
        [cmd, sub, rest @ ..] if cmd == "retention" && sub == "runs" => {
            tracking_writes::retention_runs(rest)
        }
        [cmd, sub, rest @ ..] if cmd == "retention" && sub == "rotate" => {
            tracking_writes::retention_rotate(rest)
        }
        [cmd, rest @ ..] if cmd == "repository" => repository_commands::run(rest),
        [cmd, rest @ ..] if cmd == "channel" => channel_commands::run(rest),
        [cmd, rest @ ..] if cmd == "management" => management_commands::run(rest),
        [cmd, rest @ ..] if cmd == "subject" => subject_commands::run(rest),
        [cmd, sub, rest @ ..] if cmd == "session" && sub == "mint" => subject_commands::mint(rest),
        [cmd, rest @ ..] if cmd == "member" => member_commands::member(rest),
        [cmd, rest @ ..] if cmd == "operator" => member_commands::operator(rest),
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

fn optional_count_flag(flags: &[String], name: &str) -> Result<Option<u32>, String> {
    match flag_value(flags, name) {
        Some(raw) => raw
            .parse()
            .map(Some)
            .map_err(|_| format!("{name} 需要非负整数，收到 {raw}\n\n{USAGE}")),
        None => Ok(None),
    }
}

/// `bod handoff drill`：真实演练的秒表与对照记录（4.4 接管耗时 / 5.2 对照）。
///
/// 计时不留给人手填：演练者在动作发生时打一档，时间戳由系统时钟写入，读数由两端算出。
fn handoff_drill(flags: &[String]) -> Result<String, String> {
    use bod_app::handoff_drill::{self as drill, Arm, ArmMetrics, DrillStep};

    let action = flags.first().ok_or_else(|| {
        format!("`handoff drill` 需要动作 start / mark / finish / show / arm\n\n{USAGE}")
    })?;
    let rest = &flags[1..];
    // 先抓拼错的参数：演练靠人手敲命令，静默忽略一个错字等于丢掉一档读数。
    const KNOWN: [&str; 13] = [
        "--root",
        "--out",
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
        "--context-calls",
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
                "{}\n\n已封存：接管耗时 {minutes:.1} 分钟（由 last_action → handoff_done 的时间戳算出）\n\
                 下一步：`bod handoff sample --drill {}` 让接续样本报告引用这份读数\n",
                drill::to_markdown(&session),
                root.display()
            ))
        }
        "export" => {
            let out = required_flag(rest, "--out", action)?;
            drill::export(&root, &PathBuf::from(out))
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
                context_calls: optional_count_flag(rest, "--context-calls")?,
            };
            let note = flag_value(rest, "--note").unwrap_or_default();
            let session = drill::record_arm(&root, arm, &metrics, note, now_ms())?;
            Ok(format!(
                "已记录 {} 臂读数（接管就绪 {} s / 中断 {} / 重复 {} / 上下文重建 {} min / 上下文调用 {}）\n\n{}",
                arm.label(),
                metrics.ready_seconds,
                metrics.interruptions,
                metrics.duplicate_runs,
                metrics.manual_minutes,
                metrics
                    .context_calls
                    .map(|item| item.to_string())
                    .unwrap_or_else(|| "未记录".to_string()),
                drill::to_markdown(&session)
            ))
        }
        other => Err(format!(
            "未知动作 {other}；只接受 start / mark / finish / export / show / arm\n\n{USAGE}"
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
    // 缺省是「脚本化，实测无操作者介入」。真实读数只认演练记录（--drill）；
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
/// 读命令原先走 `SqliteStore::open`——每次打开都把全部迁移跑一遍，目标路径不存在时
/// 还会 `create_dir_all` 建库。后果有两个，都不是「反正幂等」能带过去的：
/// 一是**改 schema 这种写操作悄悄发生在一次读取里**；二是路径写错被伪装成「库里没数据」，
/// 读者会去查数据而不是查路径。
///
/// 换成只读挂载后，缺库当场报 `MissingDatabase`，库比代码旧时读列会失败而不是被静默升级。
/// 代价是老库必须先跑一次写命令（或任意会迁移的命令）才能被读——这是有意的：
/// 读命令不该替业务库决定 schema 版本。
///
/// 这一族现在有七条：`observe` / `tracking` / `tracking evidence` / `tracking versions` /
/// `sources` / `coordination gaps` / `coordination resume`。**沿用这个函数的命令就是
/// 这个族的成员**，没有第二份名单：`crates/bod/tests/read_only_cli.rs` 拿同一张表
/// 验「缺库不建库」「不跑迁移」，并核对 help 里的「只读」字样与它一一对应。
/// （5.2 之前 `observe` 的实现是只读的，help 却没写「只读」，正是那张表发现的。）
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
    // `tracking import` / `link` / `observe` / `draft` / `send` / `upload` / `correct`
    // ……是另**一些**命令：它们写库，而 `tracking` 只读。写的那十几条全部走本机宿主
    // （`tracking_writes`），自己不打开可写库——切片 1 / 5.1 之后 `main.rs` 里没有
    // 一行 `SqliteStore::open` 是为了写交付记录。分派放在这里而不是 main 的 `match`，
    // 是因为它们共用 `tracking` 这个词根，拆成多个分支会让「读/写」的差别看起来像
    // 几个无关的命令。
    match flags.first().map(String::as_str) {
        Some("import") => return tracking_writes::import(&flags[1..]),
        Some("import-git") => return tracking_writes::import_git(&flags[1..]),
        Some("link") => return tracking_writes::link(&flags[1..]),
        Some("observe") => return tracking_writes::observe(&flags[1..]),
        Some("accept") => return tracking_writes::accept(&flags[1..]),
        Some("attach") => return tracking_writes::attach(&flags[1..]),
        Some("draft") => return tracking_writes::draft(&flags[1..]),
        Some("send") => return tracking_writes::send(&flags[1..]),
        Some("send-check") => return tracking_writes::send_check(&flags[1..]),
        Some("upload") => return tracking_writes::upload(&flags[1..]),
        Some("send-reconcile") => return tracking_writes::send_reconcile(&flags[1..]),
        Some("dispatch") => return tracking_writes::dispatch(&flags[1..]),
        Some("dispatch-check") => return tracking_writes::dispatch_check(&flags[1..]),
        Some("deploy-correct") => return tracking_writes::deploy_correct(&flags[1..]),
        Some("correct") => return tracking_writes::correct(&flags[1..]),
        Some("delegate") => return tracking_writes::delegate(&flags[1..]),
        Some("delegate-revoke") => return tracking_writes::delegate_revoke(&flags[1..]),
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
pub(crate) fn flag_arg(flags: &[String], index: usize, name: &str) -> Result<String, String> {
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

/// `--target <客户>:<环境>[:<部署单元>]` → 一个目标。
///
/// 分隔符选 `:` 而不是空白：目标身份三段里没有一段允许空格（`environment` 空白即拒绝），
/// 而 shell 里 `--target acme:prod` 不用引号。第三段缺省与空串都表示「整个环境」，
/// 与存储层只有一种写法这件事对齐（`NormalizedTarget` 的注释）。
pub(crate) fn parse_target(raw: &str) -> Result<bod_app::delivery_api::TargetRef, String> {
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
    read: std::sync::Arc<bod_app::store::read_port::StoreTrackingRead>,
    write: std::sync::Arc<bod_app::store::read_port::StoreTrackingRead>,
    node: std::sync::Arc<bod_app::store::node_gateway::StoreNodeGateway>,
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
    cas_root: Option<std::path::PathBuf>,
) -> Result<DeliveryWiring, String> {
    use bod_app::delivery_api::DeliveryActor;

    let principal_id = bod_app::host_handshake::local_principal_id().ok_or_else(|| {
        "无法确定本机主体（USERNAME / USER / LOGNAME 都为空）：产品接口不装配。\n\
         不提供自报主体的开关——那会让租户隔离与审计归属同时失效（ADR-0007 第 6 条）。"
            .to_string()
    })?;
    let port = std::sync::Arc::new(bod_app::store::read_port::StoreTrackingRead::new(store));
    let node = std::sync::Arc::new(bod_app::store::node_gateway::StoreNodeGateway::new(
        port.clone(),
        cas_root,
    ));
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
        node,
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

/// `bod serve --bootstrap-admin`：把公司范围 `ManageScope` 授给本机账户。
///
/// 为什么不是 HTTP 路由：这条路径改的是**管理权本身**。放在 HTTP 上，任何能连到
/// 宿主的调用者都能给自己授权，而宿主默认只监听回环并不能挡住同机的其他进程。
/// 放在启动参数上，前提是「已经持有这个库文件与写锁」——那本来就是最高权限。
///
/// 主体只取本机账户，不接受参数；已经有生效的公司级管理者时拒绝（不重复授权，
/// 也不把 `--bootstrap-admin` 变成一个「默默无效」的开关）。
fn bootstrap_company_admin(
    store: &mut Option<bod_app::store::SqliteStore>,
    company: &str,
) -> Result<String, String> {
    use bod_app::authorization::PrincipalKind;
    use bod_app::bootstrap::{BootstrapCommand, BootstrapOutcome};

    let store = store.as_mut().ok_or_else(|| {
        "--bootstrap-admin 需要可写的业务库：传入 --db <库>（默认库不存在时不会创建）。\n\
         先确认库路径，再重跑。"
            .to_string()
    })?;
    let principal_id = bod_app::host_handshake::local_principal_id().ok_or_else(|| {
        "无法确定本机主体（USERNAME / USER / LOGNAME 都为空）：不授权。\n\
         不退化成占位主体——那会让审计归属变成一句假话。"
            .to_string()
    })?;
    let now = now_ms();
    let correlation_id = format!("bootstrap-{now}");
    let decided_at = bod_app::conformance_report::utc_stamp(now);
    let outcome = bod_app::bootstrap::apply(
        store,
        BootstrapCommand {
            company_id: company,
            principal_id: &principal_id,
            principal_kind: PrincipalKind::User,
            correlation_id: &correlation_id,
            decided_at: &decided_at,
            now_ms: now,
        },
    )
    .map_err(|err| {
        let code = err.as_code().unwrap_or("BOD_BOOTSTRAP_FAILED");
        let next = match err.as_code() {
            Some("BOD_BOOTSTRAP_ALREADY_INITIALIZED") => {
                "\n下一步：去掉 --bootstrap-admin 再启动。要改管理权，用已有管理者运行 \
                 `bod member add` / `bod operator add`；这条开关只负责冷启动那一次。"
            }
            _ => "",
        };
        format!("{code}：{err}{next}")
    })?;
    match outcome {
        BootstrapOutcome::Granted { revision } => Ok(format!(
            "冷启动授权：已把公司范围 ManageScope 授给本机主体 {principal_id}（公司 {company}，\
             授权修订 {revision}，审计关联 {correlation_id}）\n\
             下一步：`bod member add --project <项目> --principal <主体>` 登记项目成员；\
             `bod operator add --principal <主体>` 登记发布操作人。",
        )),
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
    let mut config_path: Option<String> = None;
    let mut json = false;
    let mut readonly = false;
    let mut bootstrap_admin = false;
    let mut node_public_url = "https://127.0.0.1".to_string();
    let mut node_listen: Option<String> = None;
    // 浏览器来源白名单：默认只放行 Tauri 的两种来源，本地开发/实机留证要显式追加。
    let mut allow_origins: Vec<String> = Vec::new();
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
            "--config" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--config 需要一个 TOML 文件路径".to_string())?;
                config_path = Some(value.clone());
                index += 2;
            }
            "--node-listen" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--node-listen 需要一个地址".to_string())?;
                node_listen = Some(value.clone());
                index += 2;
            }
            "--node-public-url" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--node-public-url 需要一个 https 地址".to_string())?;
                if !value.starts_with("https://") {
                    return Err(
                        "--node-public-url 必须是 https:// 地址：节点拒绝非 https 的上传地址"
                            .to_string(),
                    );
                }
                node_public_url = value.trim_end_matches('/').to_string();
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
            "--allow-origin" => {
                let value = flags
                    .get(index + 1)
                    .ok_or_else(|| "--allow-origin 需要一个来源".to_string())?;
                allow_origins.push(value.clone());
                index += 2;
            }
            "--bootstrap-admin" => {
                // 刻意不吃值：授权对象只能是本机账户。允许写主体就等于把
                // 「谁是管理者」交给启动者（ADR-0007 第 6 条）。
                if let Some(next) = flags.get(index + 1)
                    && !next.starts_with("--")
                {
                    return Err(format!(
                        "--bootstrap-admin 不接受主体参数（收到 {next:?}）：\
                         授权对象只能是宿主所在机器的账户，命令行上不得自报主体。\
                         去掉这个值再试；要给别人管理权，先用它自己的账户运行宿主。\n\n{USAGE}"
                    ));
                }
                bootstrap_admin = true;
                index += 1;
            }
            other => return Err(format!("serve 不支持参数 {other}\n\n{USAGE}")),
        }
    }

    // 只读副本不改授权：这条开关在只读上只有「看起来生效」一种结果，必须当场拒。
    if bootstrap_admin && readonly {
        return Err(
            "--bootstrap-admin 不能与 --readonly 同用：只读副本不写库，也就不改授权。\n\
             先去掉 --readonly 启动写宿主完成一次引导，之后可以再用只读副本挂载。"
                .to_string(),
        );
    }

    // 配置只从 `--config` 显式给出；未给时用内置默认（与 `bod config explain` 同源）。
    // 给了却读不通就拒绝启动：配置写错却被静默当作「照默认跑」，会让
    // privacy 这类「声明关闭」的段看起来生效、实际从未被读过。
    let config = load_serve_config(config_path.as_deref())?;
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
    let mut opened_store = mount.store;
    let _write_lock = mount.lock;
    // 冷启动授权排在写出描述文件之前：它失败时宿主还没对外声称「已就绪」，
    // 也就没有人会连上来发现「管理权没授出去」。
    let bootstrap_note = if bootstrap_admin {
        Some(bootstrap_company_admin(&mut opened_store, &company)?)
    } else {
        None
    };
    // 事件源就是 `GET /_bod/events` 的 SSE 基线订阅来源；宿主自己发布的事件也走同一条序列。
    let feed = std::sync::Arc::new(bod_app::event_stream::MemoryFeed::with_capacity(1024));
    let mut server = HostServer::bind_with_feed(&listen, &descriptor_path, now_ms(), feed.clone())
        .map_err(|err| format!("宿主启动失败：{err}"))?;
    if node_listen.is_some() && node_public_url == "https://127.0.0.1" {
        return Err(
            "--node-listen 需要同时给 --node-public-url：节点只接受 https 上传地址，\
             该地址应是前置 TLS 代理对外暴露的前缀（ADR-0016），不能由节点推导。"
                .to_string(),
        );
    }
    if let Some(node_listen) = node_listen.as_deref() {
        server = server
            .bind_node_listener(node_listen)
            .map_err(|err| format!("节点监听启动失败：{err}"))?;
    }
    if let Some(path) = database.as_ref() {
        let cas_root = path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("cas");
        server = server.with_cas_root(cas_root);
    }
    // 来源白名单必须在 `run` 之前定：它决定浏览器能不能读到跨源响应。
    for origin in &allow_origins {
        server.allow_origin(origin);
    }
    server = server.with_privacy(&config.privacy);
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
            let wiring = delivery_wiring(
                store,
                &company,
                database.as_ref().map(|path| {
                    path.parent()
                        .unwrap_or_else(|| std::path::Path::new("."))
                        .join("cas")
                }),
            )?;
            let note = format!(
                "产品接口：GET /api/v1/delivery-tracking/{{id}}（主体 {} / 公司 {company} / 库 {} 只读副本，不取写锁）",
                wiring.principal_id,
                path.display()
            );
            server = server.with_readonly_delivery(wiring.read, wiring.actor);
            note
        }
        (Some(path), Some(store), false) => {
            let wiring = delivery_wiring(
                store,
                &company,
                database.as_ref().map(|path| {
                    path.parent()
                        .unwrap_or_else(|| std::path::Path::new("."))
                        .join("cas")
                }),
            )?;
            let epoch = epoch.expect("取锁成功则必有 epoch");
            let note = format!(
                "产品接口：GET/POST /api/v1/delivery-*（主体 {} / 公司 {company} / 库 {} 可写 epoch={epoch}）",
                wiring.principal_id,
                path.display()
            );
            server = server
                .with_writable_delivery(wiring.read, wiring.write, wiring.actor)
                .with_node_gateway(wiring.node, node_public_url.clone());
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
    // 冷启动授权的结果必须在就绪行之前说清楚：这是唯一一次「谁成了管理者」的播报。
    if let Some(note) = bootstrap_note.as_deref() {
        if json {
            eprintln!("{note}");
        } else {
            println!("{note}");
        }
    }
    if json {
        let line = serde_json::json!({
            "ready": true,
            "address": server.descriptor().address,
            "pid": server.descriptor().pid,
            "instance_id": server.descriptor().instance_id,
            "descriptor": descriptor_path.display().to_string(),
            "events_sequence": ready_sequence,
            "readonly": replica,
            "node_address": server.node_address(),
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

/// `bod tier decide`：经宿主读当前档位、判定并写库。
///
/// 三个「事实开关」的分工：`--trigger` 表示该事实成立，`--missing` 表示查过但没有这条记录，
/// `--unknown` 表示记录在但不足以判定。**都没写的事实按「没观察到」处理**（`Known(false)`），
/// 这是安全的默认方向——它只会让结论更保守，不会凭空触发一次升档。
///
/// 判定与写库都在宿主（ADR-0011）。本地先跑同一份校验，拼错事实名/恢复条件不成对时
/// 不必连宿主就能报错；宿主再用同一份校验兜底。
fn tier_decide(flags: &[String]) -> Result<String, String> {
    use bod_app::tier_command::{TierCommand, TierDecisionReport, TierErrorResponse};

    let mut descriptor: Option<std::path::PathBuf> = None;
    let mut project: Option<String> = None;
    let mut issue: Option<String> = None;
    let mut correlation: Option<String> = None;
    let mut required: Option<String> = None;
    let mut current: Option<String> = None;
    let mut ceiling: Option<String> = None;
    let mut autonomy: Option<String> = None;
    let mut risk: Option<String> = None;
    let mut window: Option<String> = None;
    let mut policy = "policy-r1".to_string();
    let mut resume_condition: Option<String> = None;
    let mut resume_owner: Option<String> = None;
    let mut decided_at: Option<String> = None;
    let mut fired: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut dry_run = false;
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
            "--db" | "--company" => {
                return Err(tracking_writes::refuse_write_flag(
                    "tier decide",
                    flags[index].as_str(),
                ));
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
                required = Some(flag_arg(flags, index, "--required")?);
                index += 2;
            }
            "--current" => {
                current = Some(flag_arg(flags, index, "--current")?);
                index += 2;
            }
            "--ceiling" => {
                ceiling = Some(flag_arg(flags, index, "--ceiling")?);
                index += 2;
            }
            "--autonomy" => {
                autonomy = Some(flag_arg(flags, index, "--autonomy")?);
                index += 2;
            }
            "--risk" => {
                risk = Some(flag_arg(flags, index, "--risk")?);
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
                unknown.push(flag_arg(flags, index, "--unknown")?);
                index += 2;
            }
            "--missing" => {
                missing.push(flag_arg(flags, index, "--missing")?);
                index += 2;
            }
            "--dry-run" => {
                dry_run = true;
                index += 1;
            }
            other => return Err(format!("tier decide 不认识参数 {other}\n\n{USAGE}")),
        }
    }

    let issue = issue.ok_or_else(|| format!("tier decide 需要 --issue <工作包>\n\n{USAGE}"))?;
    let window =
        window.ok_or_else(|| format!("tier decide 需要 --window <观察窗口>\n\n{USAGE}"))?;
    let command = TierCommand {
        issue_uid: issue,
        project_id: project,
        observation_window: window,
        policy_revision: policy,
        required,
        current,
        ceiling,
        autonomy,
        risk,
        resume_condition,
        resume_owner,
        fired,
        missing,
        unknown,
        dry_run,
        correlation_id: correlation,
        decided_at,
    };
    bod_app::tier_command::validate_command(&command)
        .map_err(|err| format!("{}（{}）\n\n{USAGE}", err.message, err.code))?;
    let payload = serde_json::to_value(&command).map_err(|err| format!("序列化失败：{err}"))?;
    let (_, status, text) =
        tracking_writes::post_to_host(descriptor, "/api/v1/tier-decisions", &payload)?;
    if status != 200 {
        let error: TierErrorResponse =
            serde_json::from_str(&text).map_err(|err| format!("宿主拒绝体不是 JSON：{err}"))?;
        return Err(format!("{}（{}）", error.message, error.error));
    }
    let report: TierDecisionReport =
        serde_json::from_str(&text).map_err(|err| format!("宿主回包不是判定结果：{err}"))?;
    Ok(render_tier_report(&report))
}

fn render_tier_report(report: &bod_app::tier_command::TierDecisionReport) -> String {
    let mut lines = vec![
        format!("判定：{}（{}）", report.conversion, report.disposition),
        match (report.current.as_deref(), report.tier.as_deref()) {
            (Some(before), Some(after)) => format!("档位：{before} → {after}"),
            (None, Some(after)) => format!("档位：首次写定 {after}"),
            _ => "档位：（待决，不写库）".to_string(),
        },
        format!(
            "上限截断：{}",
            if report.capped_by_ceiling {
                "是"
            } else {
                "否"
            }
        ),
        format!("依据：{}", report.basis),
        format!(
            "退出边界：保留 [{}]；更新 [{}]",
            report.keeps.join(", "),
            report.updates.join(", ")
        ),
    ];
    if let Some(key) = report.dedupe_key.as_deref() {
        lines.push(format!("去重键：{key}"));
    }
    if let Some(text) = report.resume_condition.as_deref() {
        lines.push(format!("恢复条件：{text}"));
    }
    match report.skipped.as_deref() {
        Some("dry-run") => lines.push("写入：跳过（--dry-run）".to_string()),
        Some("pending") => lines.push("写入：跳过（结论是待决，不写库）".to_string()),
        _ => {}
    }
    if let Some(written) = &report.written {
        lines.push(format!(
            "写入：issue={} 代次={} 档位={}",
            written.issue_uid,
            written.generation,
            written.compute_tier.as_deref().unwrap_or("（未写）")
        ));
    }
    lines.join("\n")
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
/// `bod coordination regroup`：经宿主跑一次协调运行。
///
/// 装配、研判、规划、提交全在宿主（ADR-0011）；本地用同一份命令校验先挡拼写错误，
/// 不必连宿主就能报「--gap 缺段」「--expected-generation 不接受 0」。退出码 0 表示
/// 运行跑完并留下记录，**不表示改组成功**：看 `提交：` 与 `commit_outcome`。
fn coordination_regroup(flags: &[String]) -> Result<String, String> {
    use bod_app::coordination_command::{RegroupCommand, RegroupErrorResponse, RegroupReport};

    let mut descriptor: Option<std::path::PathBuf> = None;
    let mut package: Option<String> = None;
    let mut revision: Option<String> = None;
    let mut next_revision: Option<String> = None;
    let mut evidence_revision: Option<i64> = None;
    let mut budget: Option<String> = None;
    let mut trigger: Option<String> = None;
    let mut run_trigger: Option<String> = None;
    let mut gap: Option<String> = None;
    let mut reinforcement: Option<String> = None;
    let mut temporary_grants: Vec<String> = Vec::new();
    let mut allow_release = false;
    let mut in_flight_runs: Option<usize> = None;
    let mut declared_generation: Option<u64> = None;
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
            "--db" | "--company" => {
                return Err(tracking_writes::refuse_write_flag(
                    "coordination regroup",
                    flags[index].as_str(),
                ));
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
                budget = Some(flag_arg(flags, index, "--budget")?);
                index += 2;
            }
            "--trigger" => {
                trigger = Some(flag_arg(flags, index, "--trigger")?);
                index += 2;
            }
            "--run-trigger" => {
                run_trigger = Some(flag_arg(flags, index, "--run-trigger")?);
                index += 2;
            }
            "--gap" => {
                gap = Some(flag_arg(flags, index, "--gap")?);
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
                declared_generation = Some(raw.parse::<u64>().map_err(|_| {
                    format!(
                        "--expected-generation 需要正整数，收到 {raw}：代次是序号，不是任意整数"
                    )
                })?);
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
    let budget = budget.ok_or_else(|| {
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
    let gap = gap.ok_or_else(|| {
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

    let command = RegroupCommand {
        package,
        revision,
        next_revision,
        evidence_revision,
        budget,
        trigger,
        run_trigger,
        gap,
        reinforcement_package: reinforcement,
        revoke_grants: temporary_grants,
        allow_release,
        in_flight_runs: Some(in_flight_runs),
        expected_generation: declared_generation,
    };
    bod_app::coordination_command::validate_command(&command)
        .map_err(|err| format!("{}（{}）\n\n{USAGE}", err.message, err.code))?;
    let payload = serde_json::to_value(&command).map_err(|err| format!("序列化失败：{err}"))?;
    let (_, status, text) =
        tracking_writes::post_to_host(descriptor, "/api/v1/coordination/regroup", &payload)?;
    if status != 200 {
        let error: RegroupErrorResponse =
            serde_json::from_str(&text).map_err(|err| format!("宿主拒绝体不是 JSON：{err}"))?;
        return Err(format!("{}（{}）", error.message, error.error));
    }
    let report: RegroupReport =
        serde_json::from_str(&text).map_err(|err| format!("宿主回执不是合法 JSON：{err}"))?;
    if json {
        let rendered =
            serde_json::to_string(&report).map_err(|err| format!("序列化失败：{err}"))?;
        return Ok(format!("{rendered}\n"));
    }

    let mut out = String::new();
    let _ = writeln!(
        out,
        "协调运行 {}：{} / {} / {}@{} → {}",
        report.run_id,
        report.company_id,
        report.project_id,
        report.package,
        report.revision,
        report.next_revision
    );
    let _ = writeln!(
        out,
        "  研判：分支 {}（接线 {}）；触发 {}（运行来源 {}）",
        report.branch, report.wiring, report.trigger, report.run_trigger
    );
    if let Some(unmet) = &report.unmet {
        let _ = writeln!(out, "  缺口类别：{unmet}");
    }
    if let Some(scope) = &report.revalidation_scope {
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
    // 依据逐项写出：待决（`pending`）既没有不合格项也没有类别，唯一能说明卡在哪的就是这份依据。
    if !report.basis.is_empty() {
        let rendered: Vec<String> = report
            .basis
            .iter()
            .map(|item| format!("{}={}", item.field, item.observed))
            .collect();
        let _ = writeln!(out, "  研判依据：{}", rendered.join("；"));
    }
    let _ = writeln!(out, "  规划：{}", report.decision);
    if report.candidates.is_empty() {
        let _ = writeln!(out, "  候选：0 人（本项目没有活跃成员）");
    } else {
        let _ = writeln!(out, "  候选：{} 人", report.candidates.len());
        for candidate in &report.candidates {
            let _ = writeln!(
                out,
                "    {} 能力 {} / 授权 {} / 容量 {} / 独立性 {}",
                candidate.principal_id,
                candidate.capability,
                candidate.granted_scopes,
                candidate.capacity,
                candidate.independence
            );
        }
    }
    let _ = writeln!(
        out,
        "  组织代次：{} → {}",
        report.generation_before, report.generation_after
    );
    // 声明值单独一行：不加这一行，「提交被拒」与「代次没动」看起来是同一件事。
    if let Some(declared) = report.generation_declared {
        let _ = writeln!(
            out,
            "  代次声明：第 {declared} 代（调用方给的 CAS 值；库层提交前读到的是第 {} 代）",
            report.generation_before
        );
    }
    if report.commit_note.is_empty() {
        let _ = writeln!(out, "  提交：{}", report.commit_outcome);
    } else {
        let _ = writeln!(
            out,
            "  提交：{}（{}）",
            report.commit_outcome, report.commit_note
        );
    }
    if report.commit_outcome != "committed" {
        let _ = writeln!(
            out,
            "  权威状态没有被写入；这次运行本身已记进 coordination_runs（run_id 见上）。"
        );
    }
    Ok(out)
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
    fn serve_config_file_actually_reaches_the_loaded_config() {
        // 这条测的是 `serve` 用的同一个函数：只写一句 `load_from_str` 而没人测，
        // 「privacy 段已接到启动」就还是声明。
        let path = temp_config(
            "[privacy]\nproduct_analytics_enabled = true\nanalytics_endpoint = \"https://example.invalid/collect\"\n",
        );
        let loaded = load_serve_config(Some(&path.to_string_lossy())).expect("合法配置应加载");
        assert!(loaded.privacy.product_analytics_enabled);
        assert_eq!(
            loaded.privacy.analytics_endpoint,
            "https://example.invalid/collect"
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn serve_config_file_with_unknown_field_refuses_to_start() {
        let path = temp_config("[privacy]\nproduct_analytics_enabld = true\n");
        let err = load_serve_config(Some(&path.to_string_lossy()))
            .expect_err("未知字段必须拒绝启动，不能静默忽略后照默认跑");
        assert!(err.contains("不生效，拒绝启动"), "实际错误: {err}");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn serve_without_config_keeps_the_builtin_defaults() {
        let config = load_serve_config(None).expect("未给文件时用内置默认");
        assert_eq!(config, BodConfig::default());
        assert!(!config.privacy.product_analytics_enabled);
        assert!(config.privacy.analytics_endpoint.is_empty());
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
