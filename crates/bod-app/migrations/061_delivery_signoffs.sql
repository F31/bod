-- V1.6.1 切片 1 / V16-T5：设备签署落库（任务 1.8 ①）。
-- 权威：协作规范 v1.6.1 §二之五（MD02 设备签名与修订绑定）、客户端设计切片 1 · v0.6。
--
-- 为什么另开一张表，而不写 `manifests.signature_ref`：
--
-- 1) `manifests`（005）冻的是**正式 Manifest 的一组修订**，它的 `signature_ref` 回答
--    「这份清单由谁签署」。而 T5 签署的是**某个交付目标此刻这一版制品**——两者主体
--    不同。把目标签收塞进 Manifest 表，读的人会把「签收过这份答复」读成「这份交付
--    清单已签署」，那是两种授权强度。
--
-- 2) 判据要求「签署绑定修订与历史」。历史意味着**追加**：旧回执不因制品被更正而
--    改写，重新签署只能在后面加一条。所以这张表不给 `UPDATE`：不是靠应用层约定
--    「别改」，而是由数据库直接拒绝（同 `artifact_revisions_no_update` 的做法）。
--
-- 3) `revision` 与 `artifact_digest` 必须同时落。只存修订号会漏掉一类真实情况：
--    制品被替换而跟踪项修订号没动（本仓的制品更正不推进跟踪项修订号）。只凭修订号
--    判「签的是不是这一版」，会把旧签名认成新制品的签名。
--
-- 4) `receipt_id` 唯一：同一次签署只会有一条回执。重复写入是调用方的错误（重放/双写），
--    在数据库层挡掉比事后去重更可靠。
--
-- CREATE TABLE/INDEX/TRIGGER 均 IF NOT EXISTS，脚本可重放；无破坏性 DDL。

CREATE TABLE IF NOT EXISTS delivery_signoffs (
    signoff_id TEXT PRIMARY KEY CHECK(length(trim(signoff_id)) > 0),
    company_id TEXT NOT NULL CHECK(length(trim(company_id)) > 0),
    tracking_id TEXT NOT NULL CHECK(length(trim(tracking_id)) > 0),
    target_id TEXT NOT NULL CHECK(length(trim(target_id)) > 0),
    -- 签署时看到的修订号。与摘要一起构成「签的是哪一版」，缺一不可。
    revision INTEGER NOT NULL CHECK(revision >= 0),
    artifact_digest TEXT NOT NULL CHECK(length(trim(artifact_digest)) > 0),
    -- 谁签的：设备与密钥分开存。密钥轮换不改变设备身份，撤权按设备判。
    device_id TEXT NOT NULL CHECK(length(trim(device_id)) > 0),
    key_id TEXT NOT NULL CHECK(length(trim(key_id)) > 0),
    -- 发起这次签署的会话主体。`device_id` 是设备自报、`key_id` 是密钥自称，
    -- 两者都不是「谁签的」——宿主真正验过的只有这个主体（会话 + 成员身份）。
    -- 只记设备不记主体，等于把「哪台机器签的」当成「谁签的」。
    signed_by TEXT NOT NULL CHECK(length(trim(signed_by)) > 0),
    receipt_id TEXT NOT NULL UNIQUE CHECK(length(trim(receipt_id)) > 0),
    -- 签署时刻（设备侧）、落库时刻（宿主侧）分开：两者差多久是「离线签署」的唯一线索。
    signed_at_ms INTEGER NOT NULL CHECK(signed_at_ms >= 0),
    recorded_at_ms INTEGER NOT NULL CHECK(recorded_at_ms >= 0)
);

-- 读路径固定按（公司, 跟踪项）取全部历史，再按目标分组；索引与之对齐。
CREATE INDEX IF NOT EXISTS idx_delivery_signoffs_tracking
    ON delivery_signoffs(company_id, tracking_id, target_id, signed_at_ms);

-- 签署是当时写下的记录：改写一条已经发出的签署，等于让「谁在什么时候签了哪一版」
-- 变成可编辑的，事后追责无从依据。
CREATE TRIGGER IF NOT EXISTS delivery_signoff_no_update
BEFORE UPDATE ON delivery_signoffs
BEGIN
    SELECT RAISE(ABORT, 'delivery signoff is append-only');
END;

CREATE TRIGGER IF NOT EXISTS delivery_signoff_no_delete
BEFORE DELETE ON delivery_signoffs
BEGIN
    SELECT RAISE(ABORT, 'delivery signoff is append-only');
END;
