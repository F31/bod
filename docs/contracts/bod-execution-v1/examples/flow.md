# 示例：一次完整节点会话

引用 `fixtures/` 中的实例，演示消息顺序。这不是验收依据，验收依据是 schema、fixtures、负例与签名向量。通道与鉴权见 `../compatibility.md`。

```text
节点                                接入点/宿主
 │  pairing-request.json            │  校验配对码，登记待批的节点公钥
 │ ───────────────────────────────▶ │
 │  pairing-status (pending)        │  等待批准人在端内核对公钥指纹并确认
 │ ◀─────────────────────────────── │
 │  pairing-status.json (approved)  │  下发设备令牌
 │ ◀─────────────────────────────── │
 │                                  │
 │  register.json (Register)        │  校验协议版本与修订号、公钥与配对记录一致
 │ ───────────────────────────────▶ │  （设备令牌经 Authorization 请求头）
 │  registered.json (Registered)    │  返回修订号、宿主能力、心跳间隔
 │ ◀─────────────────────────────── │
 │                                  │
 │  claim.json (Claim)              │  原子认领：分配 run_id，绑定 attempt/generation，
 │ ───────────────────────────────▶ │  选定适配器，下发授权范围
 │  assignment.json (Assignment)    │  签发运行令牌 + 租约
 │ ◀─────────────────────────────── │
 │                                  │  节点：Assigned → WorkspaceReady → SessionUp
 │  event-batch.json (EventBatch)   │  → Observing → Collecting
 │ ───────────────────────────────▶ │  验签、去重、连续推进
 │  batch-ack.json (BatchAck)       │
 │ ◀─────────────────────────────── │  accepted_through 持久游标
 │                                  │
 │  lease-renew.json                │
 │ ───────────────────────────────▶ │  续租并返回新的到期时间
 │  lease-renewed.json              │
 │ ◀─────────────────────────────── │
 │                                  │
 │  intent.permission_request 事件  │  payload 带 action 与 summary，不带 intent_id；
 │ ───────────────────────────────▶ │  宿主分配 intent_id，在 decision_timeout_ms 内裁定
 │  intent-decision.json (allow)    │  （经 SSE 或长轮询下行）
 │ ◀─────────────────────────────── │
 │  intent.decision 回执事件        │
 │ ───────────────────────────────▶ │
 │                                  │
 │  artifact-ticket-request.json    │
 │ ───────────────────────────────▶ │  票据绑定文件名、大小、摘要与代次
 │  artifact-ticket.json            │
 │ ◀─────────────────────────────── │
 │  PUT upload_url                  │  凭据经 Authorization 请求头，URL 不含凭据
 │ ───────────────────────────────▶ │
 │                                  │
 │  result.json (Result=Completed)  │  仅候选结果；宿主验收前各端显示待核实
 │ ───────────────────────────────▶ │
```

异常分支：

- 暂无可派任务：领取返回 `claim-empty.json`，节点按 `retry_after_ms` 等待后再领取。
- 决策点超时：节点在 `decision_timeout_ms` 内未收到裁定即按拒绝处理，并发送 `intent.decision` 回执（`reason_code` 为 `denied_timeout`）。
- SSE 断连（进程未重启）：重连先按持久记录与事件水位对账，确认未执行且仍获授权方可重试（NET07）。
- 进程重启：校验本地日志与确认游标 → 重新注册 → 从 `Registered.assignments` 取回在途 Assignment 与新签发的运行令牌 → 从最后确认序号补传；旧代次结果只作历史证据。
- 撤权（`revoke.json`）：停止新领取与新增受限动作，在途无法确认的动作记 Unknown。
- 取消（`cancel.json`）：只记送达；节点依次进入 Cancelling、Cancelled 并提交 `Result=Cancelled`，停止确认需要独立证据，无法确认时提交 `Result=Unknown`。
- 旧代次批次：宿主记入历史，返回 `BOD_NODE_GENERATION_STALE` 并以 `historical_through` 确认，节点停止重发。
- 密钥轮换：节点发送 `key-rotate.json`（用旧私钥签名），宿主返回 `key-rotated.json`；旧 key 在在途批次结清后撤销。
