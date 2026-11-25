-- 预算准入的 outbox 归属：只记录与预留、不可变 Reserve 分录及工作包一致的事实。
-- 旧行不按逻辑键回填；无法证明写入时身份的动作继续未归属。
CREATE TABLE IF NOT EXISTS budget_outbox_scopes (
    event_or_command_id TEXT NOT NULL,
    destination_id TEXT NOT NULL,
    company_id TEXT NOT NULL,
    project_id TEXT NOT NULL CHECK (length(trim(project_id)) > 0),
    work_package_id TEXT NOT NULL CHECK (length(trim(work_package_id)) > 0),
    reservation_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY (event_or_command_id, destination_id),
    FOREIGN KEY (event_or_command_id, destination_id)
        REFERENCES outbox_deliveries(event_or_command_id, destination_id),
    FOREIGN KEY (reservation_id) REFERENCES reservations(reservation_id)
);

CREATE TRIGGER IF NOT EXISTS budget_outbox_scopes_validate
BEFORE INSERT ON budget_outbox_scopes
WHEN NOT EXISTS (
    SELECT 1 FROM outbox_deliveries o
    JOIN reservations r ON r.reservation_id = NEW.reservation_id
      AND r.company_id = NEW.company_id AND r.project_id = NEW.project_id
      AND r.work_package_id = NEW.work_package_id AND r.logical_key = o.event_or_command_id
    JOIN issues i ON i.uid = NEW.work_package_id AND i.company_id = NEW.company_id
      AND i.project_id = NEW.project_id
    JOIN ledger_entries l ON l.entry_id = 'ledger-reserve-' || r.reservation_id
      AND l.reservation_id = r.reservation_id AND l.company_id = NEW.company_id
      AND l.project_id = NEW.project_id AND l.work_package_id = NEW.work_package_id
      AND l.entry_kind = 'reserve'
    WHERE o.event_or_command_id = NEW.event_or_command_id
      AND o.destination_id = NEW.destination_id AND o.company_id = NEW.company_id
      AND o.queue_key = NEW.work_package_id
)
BEGIN
    SELECT RAISE(ABORT, 'budget outbox scope inconsistent');
END;
CREATE TRIGGER IF NOT EXISTS budget_outbox_scopes_no_update
BEFORE UPDATE ON budget_outbox_scopes BEGIN
    SELECT RAISE(ABORT, 'budget outbox scope is immutable');
END;
CREATE TRIGGER IF NOT EXISTS budget_outbox_scopes_no_delete
BEFORE DELETE ON budget_outbox_scopes BEGIN
    SELECT RAISE(ABORT, 'budget outbox scope is immutable');
END;
