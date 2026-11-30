-- 与队列入队同事务登记共享资源；不声明仓库别名已归一。
CREATE TABLE IF NOT EXISTS merge_queue_claims (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('migration','api-schema','public-type','event-schema','root-dependency','openspec')),
    value TEXT NOT NULL CHECK(length(trim(value)) > 0),
    attempt TEXT NOT NULL CHECK(length(trim(attempt)) > 0),
    note TEXT NOT NULL,
    PRIMARY KEY(company_id, request_id, kind, value),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id)
);
CREATE INDEX IF NOT EXISTS merge_queue_claim_lookup ON merge_queue_claims(company_id, kind, value);
