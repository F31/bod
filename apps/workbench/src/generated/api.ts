// 本文件由 `cargo xtask workbench-dto` 从 verification/openapi.json 生成，不要手改。
// 契约：bod 控制面与产品接口 · bod-host/v1 · OpenAPI 3.1.0（`crates/bod-app` 的 ROUTES → schemars 投影，ADR-0004）。
// 漂移检查：`cargo xtask workbench-dto --check`（`xtask verify --stage P0` 的 [G-1c] 跑同一条）。
// 字段名保持契约的 snake_case：前端不做驼峰转换，少一层映射就少一处漂移点。
// 整数统一映射为 number：超过 2^53 的 uint64 会丢精度，不得在界面侧依赖精确相等。
// 组件数：105。

export type Applicability =
  | "current"
  | "superseded";

export interface ArtifactRef {
  artifact_revision?: string | null;
  digest?: string | null;
}

export type AssignmentFormKind =
  | "import-artifact"
  | "import-git"
  | "requirement"
  | "issue"
  | "design"
  | "test"
  | "scene-pack";

export interface AssignmentItem {
  id: string;
  kind: AssignmentKind;
  project_id: string;
  title: string;
  tracking_id: string;
}

export type AssignmentKind =
  | "tracking";

export interface AssignmentList {
  items: Array<AssignmentItem>;
  total: number;
}

export type ContextRefState =
  | "absent"
  | "present"
  | "unsupported";

export interface ContextRefView {
  decision_ref?: string | null;
  mandate_ref?: string | null;
  milestone?: string | null;
  schema_version?: number | null;
  session_ref?: string | null;
  source_event_id?: string | null;
  state: ContextRefState;
}

export type CorrectionCoverage =
  | "partial";

export interface CorrectionEntry {
  affected: Array<TargetRef>;
  applicability: Applicability;
  correction_id: string;
  decided_at: string;
  operation: CorrectionOperation;
  previous_evidence_revision: string;
  previous_send_intent_id: string;
  previous_text_revision: number;
  reason: string;
  replacement_draft_id?: string | null;
}

export type CorrectionOperation =
  | "withdraw"
  | "supersede"
  | "reject";

export type CorrectionOperationCode =
  | "withdraw"
  | "supersede"
  | "reject";

export type CorrectionStatus =
  | "open";

export type CoverageVerdictCode =
  | "covered"
  | "pending-verification"
  | "pending-install"
  | "stale"
  | "unknown";

export type DecisionDisposition = string;

export interface DecisionItem {
  available_actions: Array<string>;
  blocking_actor: string;
  context_refs: ContextRefView;
  customer_id?: string | null;
  disposition?: DecisionDisposition | null;
  environment?: string | null;
  expected_revision: string;
  id: string;
  kind: DecisionKind;
  project_id: string;
  required_decision: string;
  revision?: string | null;
  subject: string;
  summary: string;
  timeline: Array<TimelineNode>;
  timeline_headline: string;
  tracking_id?: string | null;
}

export type DecisionKind =
  | "coverage"
  | "send-blocked"
  | "send-unknown"
  | "question"
  | "case";

export interface DecisionList {
  items: Array<DecisionItem>;
  total: number;
}

export interface DecisionRevisionConflict {
  current_revision: string;
  decision_id: string;
  error: string;
  expected_revision: string;
}

export interface DelegationCreateRequest {
  allowed_actions?: Array<string>;
  budget: number;
  correlation_id?: string | null;
  decided_at?: string | null;
  expires_at: string;
  frequency_secs: number;
  idempotency_key: string;
  principal_id: string;
  stop_conditions?: Array<string>;
  target: TargetRef;
}

export interface DelegationCreateResponse {
  created_at: string;
  delegation_id: string;
  expires_at: string;
  principal_id: string;
  recorded: boolean;
  replayed: boolean;
  state: string;
  target_id: string;
  tracking_id: string;
}

export interface DelegationRevokeRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
  idempotency_key: string;
  reason: string;
}

export interface DelegationRevokeResponse {
  delegation_id: string;
  replayed: boolean;
  revoked: boolean;
  revoked_at: string;
}

export interface DeliverableDetail {
  corrections: Array<CorrectionEntry>;
  owner?: string | null;
  pending_reconciliation: Array<string>;
  project_id: string;
  targets: Array<TargetDetail>;
  tracking_id: string;
  version: number;
}

export interface DeliverableItem {
  customer_id: string;
  deployment_unit?: string | null;
  environment: string;
  project_id: string;
  reason?: string | null;
  tracking_id: string;
  verdict: DeliverableVerdict;
}

export interface DeliverableList {
  items: Array<DeliverableItem>;
  total: number;
}

export type DeliverableVerdict =
  | "covered"
  | "pending-verification"
  | "pending-install"
  | "stale"
  | "unknown";

export interface DeliveryCorrectionRequest {
  affected: Array<TargetRef>;
  correlation_id?: string | null;
  decided_at?: string | null;
  downstreams_open?: boolean;
  idempotency_key: string;
  known_downstreams?: Array<string>;
  operation: CorrectionOperationCode;
  previous_send_intent_id: string;
  reason: string;
  replacement_draft_id?: string | null;
}

export interface DeliveryCorrectionResponse {
  affected_count: number;
  correction_id: string;
  coverage: CorrectionCoverage;
  created_at: string;
  downstream_count: number;
  operation: CorrectionOperationCode;
  previous_send_intent_id: string;
  recorded: boolean;
  replayed: boolean;
  status: CorrectionStatus;
  tracking_id: string;
}

export interface DeliveryImportRequest {
  acceptance: string;
  correlation_id?: string | null;
  decided_at?: string | null;
  idempotency_key: string;
  locator?: string | null;
  owner_id?: string | null;
  project_id: string;
  source: SourceRef;
  targets: Array<TargetRef>;
  title?: string | null;
}

export interface DeliveryImportResponse {
  candidate_id?: string | null;
  created: boolean;
  created_candidate: boolean;
  created_source: boolean;
  created_targets?: Array<string>;
  created_tracking: boolean;
  gaps?: Array<string>;
  replayed?: boolean;
  source_id?: string | null;
  source_revision_id?: string | null;
  targets?: Array<TargetCoverage>;
  tracking_id: string;
}

export interface DeliveryLinkRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
  expected_version: number;
  idempotency_key: string;
  source?: SourceRef | null;
  source_id?: string | null;
  targets: Array<TargetRef>;
  work_package_revision?: string | null;
}

export interface DeliveryLinkResponse {
  appended: boolean;
  created_targets?: Array<string>;
  link_id: string;
  replayed?: boolean;
  tracking_id: string;
  version: number;
}

export interface DeliveryObservationRequest {
  artifact?: ArtifactRef | null;
  correlation_id?: string | null;
  decided_at?: string | null;
  delegation_id?: string | null;
  idempotency_key: string;
  kind: ObservationKind;
  note: string;
  project_id?: string;
  revision?: string;
  source: SourceRef;
  source_kind?: string | null;
  source_ref?: string | null;
  source_revision?: string | null;
  source_sequence: number;
  targets: Array<TargetRef>;
  tracking_id?: string | null;
}

export interface DeliveryObservationResponse {
  affected_targets: Array<TargetCoverage>;
  applied: boolean;
  authorized: boolean;
  correction_id?: string | null;
  observation_id: string;
  recorded: boolean;
  replayed: boolean;
  target_id: string;
  version: number;
}

export interface DeliverySignoffRequest {
  artifact_digest: string;
  biometric_confirmed: boolean;
  device_id: string;
  key_id: string;
  key_revoked: boolean;
  receipt_id: string;
  revision: number;
  signed_at_ms?: number | null;
  target: TargetRef;
}

export interface DeliverySignoffResponse {
  artifact_digest: string;
  device_id: string;
  receipt_id: string;
  replayed: boolean;
  revision: number;
  signed_at: string;
  signed_by: string;
  signoff_id: string;
  target_id: string;
  tracking_id: string;
}

export type DeliveryStatus =
  | "unknown";

export interface DeliveryTargetFactsRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
  idempotency_key: string;
  note?: string | null;
  population_known: boolean;
  switch_state: string;
  target: TargetRef;
}

export interface DeliveryTargetFactsResponse {
  changed: boolean;
  population_known: boolean;
  replayed?: boolean;
  switch_state: string;
  target_id: string;
  updated_at_ms: number;
}

export interface DeliveryTrackingView {
  allowed_actions: Array<string>;
  evidence: Array<EvidenceStamp>;
  gaps: Array<string>;
  owner?: string | null;
  project_id: string;
  targets: Array<TargetCoverage>;
  tracking_id: string;
  version: number;
}

export interface DeployCorrectionRequest {
  approval_id?: string | null;
  approved_revision: string;
  correlation_id?: string | null;
  decided_at?: string | null;
  grant_id: string;
  idempotency_key: string;
}

export interface DeployCorrectionResponse {
  approval_id?: string | null;
  approved_revision: string;
  company_id: string;
  correction_id: string;
  dest_environment: string;
  dest_identity: string;
  grant_id: string;
  original_dispatch_id: string;
  outbound: string;
  project_id: string;
  replayed: boolean;
  target_id: string;
  tracking_id: string;
}

export type DeploymentCode =
  | "observed"
  | "rolled-back"
  | "not-observed";

export interface DiagnosticPreview {
  analytics_enabled: boolean;
  black_box_boundary: string;
  business_audit: string;
  destination: string;
  fields: Array<string>;
  outbound_state: string;
  possible_user_materials: string;
}

export interface DispatchAcceptRequest {
  artifact_revision: string;
  channel: string;
  correlation_id?: string | null;
  decided_at?: string | null;
  dest_environment: string;
  dest_identity: string;
  project_id: string;
  target_id: string;
  verdict: string;
  verdict_evidence_revision: string;
}

export interface DispatchAcceptResponse {
  artifact_revision: string;
  channel: string;
  delivery_status: DeliveryStatus;
  dest_environment: string;
  dest_identity: string;
  dispatch_id: string;
  project_id: string;
  replayed: boolean;
  target_id: string;
  tracking_id: string;
  verdict: string;
  verdict_evidence_revision: string;
}

export interface DispatchCheckRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
}

export interface DispatchCheckResponse {
  dispatch_id: string;
  note: string;
  ready: boolean;
  status: string;
}

export type DispatchDeliveryStatus =
  | "confirmed";

export interface DispatchSendRequest {
  channel_id: string;
  correlation_id?: string | null;
  decided_at?: string | null;
  project_id: string;
}

export interface DispatchSendResponse {
  byte_count: number;
  channel_id: string;
  content_sha256: string;
  delivery_status: DispatchDeliveryStatus;
  dest_file: string;
  outbound_calls: number;
  replayed: boolean;
  send_intent_id: string;
}

export type DistributionReview =
  | "prepared"
  | "pending-review";

export interface DraftCitation {
  evidence_revision: string;
  observed_at: string;
  reference: string;
}

export interface DraftCreateRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
  evidence_revision?: string;
  gaps?: Array<string>;
  idempotency_key?: string | null;
  purpose: string;
  recipients?: Array<string> | null;
  references?: Array<string>;
  target: TargetRef;
  text?: string;
}

export interface DraftResponse {
  authored_by: string;
  citations?: Array<DraftCitation>;
  created_at: string;
  draft_id: string;
  evidence_revision: string;
  recorded?: boolean;
  replayed?: boolean;
  revision: number;
  status: DraftStatus;
  summary?: string;
  target_id: string;
  tracking_id: string;
  version: number;
}

export interface DraftSendRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
  evidence_revision: string;
  idempotency_key: string;
  target_channel: string;
  text_revision: number;
}

export interface DraftSendResponse {
  delivery_status: DeliveryStatus;
  draft_id: string;
  evidence_revision: string;
  registered: boolean;
  replayed?: boolean;
  send_intent_id: string;
  status?: string;
  target_channel: string;
  text_revision: number;
}

export type DraftStatus =
  | "draft"
  | "pending-review";

export interface ErrorResponse {
  error: string;
  reason?: string | null;
}

export interface EvidenceStamp {
  observed_at: string;
  restricted?: boolean;
  revision: string;
  source: string;
}

export interface GitCommitImportView {
  content_sha256: string;
  created_source: boolean;
  created_tracking: boolean;
  object_format: string;
  object_id: string;
  outbound: number;
  replayed: boolean;
  source_id?: string | null;
  source_revision_id: string;
}

export interface HandshakeRequest {
  handshake_token: string;
}

export interface HandshakeResponse {
  instance_id: string;
  pid: number;
  protocol: string;
  session_key: string;
}

export interface HealthResponse {
  instance_id: string;
  ok: boolean;
  pid: number;
  protocol: string;
}

export interface ImpactItemView {
  area: string;
  clearance: string;
  clearance_label: string;
  detail: string;
  due_at_ms?: number | null;
  label: string;
  redacted: boolean;
}

export interface InstallationReceiptView {
  at: string;
  authorized: boolean;
  by: string;
}

export interface MaterialDisposalPreviewView {
  action: string;
  action_label: string;
  blockers: Array<string>;
  cleared: number;
  items: Array<ImpactItemView>;
  last_recovery?: RecoveryRunView | null;
  material_id: string;
  pending: number;
  reads_open: boolean;
  uncontrolled: number;
  unknown: number;
}

export interface MaterialDisposalRequest {
  action: string;
  disposal_id: string;
  principal_id: string;
  reason: string;
  target_id: string;
}

export interface MaterialDisposalResponse {
  action: string;
  applied: boolean;
  disposal_id: string;
  note: string;
  receipt: ReceiptView;
  record_id?: string | null;
  replayed: boolean;
}

export interface MaterialReceiptView {
  action: string;
  cleared: number;
  irreversible: number;
  items: Array<ReceiptItemView>;
  observed_at_ms: number;
  outcome: string;
  outcome_label: string;
  pending: number;
  scheduled: number;
  unconfirmed: number;
}

export interface MaterialRecoveryRequest {
  backup_through_ms?: number | null;
  run_id: string;
}

export interface MaterialRecoveryResponse {
  note: string;
  reads_open: boolean;
  replayed_count: number;
  replayed_through_ms: number;
  run_id: string;
  watermark_known: boolean;
}

export type ObservationKind =
  | "deployment"
  | "rollback"
  | "manual-evidence";

export interface PrincipalChangeResponse {
  changed: boolean;
  correlation_id: string;
  outcome: string;
  principal_id: string;
  revision?: number | null;
}

export interface ProjectMemberRequest {
  principal_id: string;
  principal_kind?: string | null;
}

export interface ReceiptItemView {
  area: string;
  detail: string;
  due_at_ms?: number | null;
  label: string;
  redacted: boolean;
  state: string;
  state_label: string;
}

export interface ReceiptView {
  action: string;
  cleared: number;
  irreversible: number;
  items: Array<ReceiptItemView>;
  observed_at_ms: number;
  outcome: string;
  outcome_label: string;
  pending: number;
  scheduled: number;
  unconfirmed: number;
}

export interface RecoveryRunView {
  actor_id: string;
  backup_through_ms: number;
  opened_at_ms: number;
  reads_state: string;
  replayed_count: number;
  replayed_through_ms: number;
  run_id: string;
  watermark_known: boolean;
}

export interface ReleaseOperatorRequest {
  principal_id: string;
}

export interface ResumeGap {
  rule_revision: string;
  state: string;
  subject_id: string;
  trigger_source: string;
  window_key: string;
}

export interface ResumePackage {
  generation: number;
  issue_uid: string;
  owner_id?: string | null;
  phase: string;
  revision_id?: string | null;
}

export interface ResumeSnapshot {
  company_id: string;
  generation: number;
  open_gaps: Array<ResumeGap>;
  packages: Array<ResumePackage>;
  project_id: string;
  unknown_actions: Array<ResumeUnknownAction>;
}

export interface ResumeUnknownAction {
  attempts: number;
  context_refs: ContextRefView;
  destination_id: string;
  event_or_command_id: string;
  project_id?: string | null;
  target_id?: string | null;
}

export interface SendCheckRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
}

export interface SendCheckResponse {
  draft_id: string;
  evidence_revision: string;
  note: string;
  ready: boolean;
  send_intent_id: string;
  status: string;
  text_revision: number;
}

export interface SendReconcileRequest {
  correlation_id?: string | null;
  decided_at?: string | null;
  result: string;
}

export interface SendReconcileResponse {
  delivery_status: DeliveryStatus;
  intent_status: string;
  note: string;
  result: string;
  send_intent_id: string;
}

export interface ShutdownResponse {
  stopping: boolean;
}

export interface SignoffEntry {
  applicability: Applicability;
  artifact_digest: string;
  device_id: string;
  receipt_id: string;
  revision: number;
  signed_at: string;
  signed_by: string;
}

export interface SourceRef {
  connection_id: string;
  digest?: string | null;
  object_id?: string | null;
  object_type: string;
  observed_at: string;
  url?: string | null;
}

export interface TargetArtifact {
  digest: string;
  revision?: string | null;
}

export interface TargetCoverage {
  evidence_revision?: string | null;
  observed_at?: string | null;
  reason?: string | null;
  target: TargetRef;
  verdict: CoverageVerdictCode;
}

export interface TargetDetail {
  artifact?: TargetArtifact | null;
  distribution?: TargetDistribution | null;
  field: TargetField;
  reason?: string | null;
  signoffs?: Array<SignoffEntry>;
  target: TargetRef;
  verdict: CoverageVerdictCode;
  verification: TargetVerification;
}

export interface TargetDistribution {
  accepted_at: string;
  accepted_by: string;
  artifact_revision: string;
  block_reason?: string | null;
  channel: string;
  dispatch_id: string;
  review: DistributionReview;
}

export interface TargetField {
  deployment: DeploymentCode;
  installation?: InstallationReceiptView | null;
  observed_at?: string | null;
  revision?: string | null;
}

export interface TargetRef {
  customer_id: string;
  deployment_unit?: string | null;
  environment: string;
}

export interface TargetVerification {
  conclusion: VerificationCode;
  evidence_revision?: string | null;
}

export interface TimelineNode {
  at: string;
  detail: string;
  id: string;
  scope: string;
  source: string;
  state: TimelineNodeState;
  title: string;
}

export type TimelineNodeState = string;

export type VerificationCode =
  | "passed"
  | "failed"
  | "unknown";

export interface WorkbenchAssignmentRequest {
  acceptance?: string;
  connection_id?: string | null;
  correlation_id?: string | null;
  decided_at?: string | null;
  git_ref?: string | null;
  idempotency_key: string;
  kind: AssignmentFormKind;
  owner_id?: string | null;
  path?: string | null;
  project_id: string;
  requirement?: string | null;
  source?: SourceRef | null;
  targets?: Array<TargetRef>;
  title?: string | null;
}

export interface WorkbenchAssignmentResponse {
  created: boolean;
  git?: GitCommitImportView | null;
  kind: AssignmentFormKind;
  tracking_id: string;
  version: number;
}

export interface WorkbenchDecisionRequest {
  action: string;
  artifact_revision?: string | null;
  digest?: string | null;
  expected_revision: string;
  idempotency_key: string;
  note?: string;
  observed_at?: string | null;
  revision?: string;
}

export interface WorkbenchDecisionResponse {
  action: string;
  decision_id: string;
  dispatched: boolean;
  replayed: boolean;
}
