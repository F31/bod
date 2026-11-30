-- 已形成的 PlanRevision 事实与计划入队来源。不重跑图准入，不证明生产消费。
CREATE TABLE IF NOT EXISTS plan_revisions (
    company_id TEXT NOT NULL,
    revision_id TEXT NOT NULL CHECK(length(trim(revision_id)) > 0),
    project_id TEXT NOT NULL CHECK(length(trim(project_id)) > 0),
    inputs_digest TEXT NOT NULL CHECK(length(trim(inputs_digest)) > 0),
    accepted_by TEXT NOT NULL CHECK(length(trim(accepted_by)) > 0),
    accepted_at_ms INTEGER NOT NULL,
    PRIMARY KEY(company_id, revision_id)
);
CREATE TRIGGER IF NOT EXISTS plan_revisions_no_update BEFORE UPDATE ON plan_revisions
BEGIN SELECT RAISE(ABORT, 'immutable plan revision'); END;
CREATE TRIGGER IF NOT EXISTS plan_revisions_no_delete BEFORE DELETE ON plan_revisions
BEGIN SELECT RAISE(ABORT, 'immutable plan revision'); END;
CREATE TRIGGER IF NOT EXISTS plan_revisions_no_replace BEFORE INSERT ON plan_revisions
WHEN EXISTS (
    SELECT 1 FROM plan_revisions p
    WHERE p.company_id=NEW.company_id AND p.revision_id=NEW.revision_id
)
BEGIN SELECT RAISE(ABORT, 'cannot replace plan revision'); END;

CREATE TABLE IF NOT EXISTS plan_revision_items (
    company_id TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    package_id TEXT NOT NULL CHECK(length(trim(package_id)) > 0),
    assignee TEXT NOT NULL CHECK(length(trim(assignee)) > 0),
    PRIMARY KEY(company_id, revision_id, package_id),
    FOREIGN KEY(company_id, revision_id) REFERENCES plan_revisions(company_id, revision_id)
);
CREATE TRIGGER IF NOT EXISTS plan_revision_items_no_update BEFORE UPDATE ON plan_revision_items
BEGIN SELECT RAISE(ABORT, 'immutable plan revision item'); END;
CREATE TRIGGER IF NOT EXISTS plan_revision_items_no_delete BEFORE DELETE ON plan_revision_items
BEGIN SELECT RAISE(ABORT, 'immutable plan revision item'); END;
CREATE TRIGGER IF NOT EXISTS plan_revision_items_no_replace BEFORE INSERT ON plan_revision_items
WHEN EXISTS (
    SELECT 1 FROM plan_revision_items i
    WHERE i.company_id=NEW.company_id AND i.revision_id=NEW.revision_id AND i.package_id=NEW.package_id
)
BEGIN SELECT RAISE(ABORT, 'cannot replace plan revision item'); END;

CREATE TABLE IF NOT EXISTS plan_revision_claims (
    company_id TEXT NOT NULL,
    revision_id TEXT NOT NULL,
    package_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('migration','api-schema','public-type','event-schema','root-dependency','openspec')),
    value TEXT NOT NULL CHECK(length(trim(value)) > 0),
    attempt TEXT NOT NULL CHECK(length(trim(attempt)) > 0),
    note TEXT NOT NULL,
    PRIMARY KEY(company_id, revision_id, package_id, kind, value),
    FOREIGN KEY(company_id, revision_id, package_id) REFERENCES plan_revision_items(company_id, revision_id, package_id)
);
CREATE TRIGGER IF NOT EXISTS plan_revision_claims_no_update BEFORE UPDATE ON plan_revision_claims
BEGIN SELECT RAISE(ABORT, 'immutable plan revision claim'); END;
CREATE TRIGGER IF NOT EXISTS plan_revision_claims_no_delete BEFORE DELETE ON plan_revision_claims
BEGIN SELECT RAISE(ABORT, 'immutable plan revision claim'); END;
CREATE TRIGGER IF NOT EXISTS plan_revision_claims_no_replace BEFORE INSERT ON plan_revision_claims
WHEN EXISTS (
    SELECT 1 FROM plan_revision_claims c
    WHERE c.company_id=NEW.company_id AND c.revision_id=NEW.revision_id
      AND c.package_id=NEW.package_id AND c.kind=NEW.kind AND c.value=NEW.value
)
BEGIN SELECT RAISE(ABORT, 'cannot replace plan revision claim'); END;

CREATE TABLE IF NOT EXISTS merge_queue_plan_sources (
    company_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    plan_revision_id TEXT NOT NULL CHECK(length(trim(plan_revision_id)) > 0),
    package_id TEXT NOT NULL CHECK(length(trim(package_id)) > 0),
    candidate_revision TEXT NOT NULL CHECK(length(trim(candidate_revision)) > 0),
    candidate_commit TEXT NOT NULL CHECK(
        (length(candidate_commit) = 40 OR length(candidate_commit) = 64)
        AND candidate_commit NOT GLOB '*[^0-9a-f]*'
    ),
    PRIMARY KEY(company_id, request_id),
    FOREIGN KEY(company_id, request_id) REFERENCES merge_queue_items(company_id, request_id),
    FOREIGN KEY(company_id, plan_revision_id, package_id)
        REFERENCES plan_revision_items(company_id, revision_id, package_id),
    FOREIGN KEY(candidate_revision) REFERENCES delivery_candidate_bindings(revision_id)
);
CREATE TRIGGER IF NOT EXISTS merge_queue_plan_source_guard BEFORE INSERT ON merge_queue_plan_sources
WHEN NOT EXISTS (
    SELECT 1
    FROM merge_queue_items q
    JOIN merge_repository_bindings b
      ON b.company_id=q.company_id AND b.request_id=q.request_id
    JOIN plan_revisions p
      ON p.company_id=NEW.company_id AND p.revision_id=NEW.plan_revision_id AND p.project_id=b.project_id
    JOIN plan_revision_items i
      ON i.company_id=p.company_id AND i.revision_id=p.revision_id AND i.package_id=NEW.package_id
    JOIN delivery_candidate_bindings d
      ON d.revision_id=NEW.candidate_revision
     AND d.company_id=NEW.company_id
     AND d.project_id=b.project_id
     AND d.work_package_revision=NEW.package_id
    JOIN artifact_revisions r
      ON r.revision_id=d.revision_id
     AND r.storage_kind='external'
     AND r.storage_ref LIKE 'git:%'
     AND r.storage_ref LIKE '%#' || NEW.candidate_commit
    WHERE q.company_id=NEW.company_id
      AND q.request_id=NEW.request_id
      AND q.state='queued'
      AND q.version=1
      AND q.candidate_head=NEW.candidate_commit
      AND (
        SELECT COUNT(*) FROM merge_queue_claims c
        WHERE c.company_id=NEW.company_id AND c.request_id=NEW.request_id
      ) = (
        SELECT COUNT(*) FROM plan_revision_claims pc
        WHERE pc.company_id=NEW.company_id
          AND pc.revision_id=NEW.plan_revision_id
          AND pc.package_id=NEW.package_id
      )
      AND NOT EXISTS (
        SELECT 1 FROM merge_queue_claims c
        WHERE c.company_id=NEW.company_id AND c.request_id=NEW.request_id
          AND NOT EXISTS (
            SELECT 1 FROM plan_revision_claims pc
            WHERE pc.company_id=c.company_id
              AND pc.revision_id=NEW.plan_revision_id
              AND pc.package_id=NEW.package_id
              AND pc.kind=c.kind AND pc.value=c.value
              AND pc.attempt=c.attempt AND pc.note=c.note
          )
      )
)
BEGIN SELECT RAISE(ABORT, 'invalid plan source'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_plan_sources_no_update BEFORE UPDATE ON merge_queue_plan_sources
BEGIN SELECT RAISE(ABORT, 'immutable plan source'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_plan_sources_no_delete BEFORE DELETE ON merge_queue_plan_sources
BEGIN SELECT RAISE(ABORT, 'immutable plan source'); END;
CREATE TRIGGER IF NOT EXISTS merge_queue_plan_sources_no_replace BEFORE INSERT ON merge_queue_plan_sources
WHEN EXISTS (
    SELECT 1 FROM merge_queue_plan_sources s
    WHERE s.company_id=NEW.company_id AND s.request_id=NEW.request_id
)
BEGIN SELECT RAISE(ABORT, 'cannot replace plan source'); END;
