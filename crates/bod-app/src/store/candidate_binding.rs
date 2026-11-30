//! 新交付候选的不可变绑定；历史缺失值不自动推断。
use super::{StoreError, UnitOfWork};
use crate::domain::DomainId;
use crate::domain::artifact::AcceptanceBinding;
use rusqlite::{OptionalExtension, params};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateBindingRow {
    pub company_id: String,
    pub project_id: String,
    pub artifact_id: DomainId,
    pub binding: AcceptanceBinding,
}

impl UnitOfWork<'_> {
    pub fn insert_candidate_binding(&self, row: &CandidateBindingRow) -> Result<(), StoreError> {
        self.conn.execute("INSERT INTO delivery_candidate_bindings(revision_id,company_id,project_id,artifact_id,work_package_revision,input_baseline,verification_rules,target_environment,merge_combination) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)", params![row.binding.artifact_revision.as_str(),row.company_id,row.project_id,row.artifact_id.as_str(),row.binding.work_package_revision.as_str(),row.binding.input_baseline.as_str(),row.binding.verification_rules.as_str(),row.binding.target_environment.as_str(),row.binding.merge_combination.as_ref().map(DomainId::as_str)])?;
        Ok(())
    }

    pub fn candidate_binding(
        &self,
        revision: &str,
    ) -> Result<Option<CandidateBindingRow>, StoreError> {
        self.conn.query_row("SELECT company_id,project_id,artifact_id,work_package_revision,input_baseline,verification_rules,target_environment,merge_combination FROM delivery_candidate_bindings WHERE revision_id=?1", params![revision], |r| Ok(CandidateBindingRow { company_id:r.get(0)?, project_id:r.get(1)?, artifact_id:DomainId::new(r.get::<_, String>(2)?), binding:AcceptanceBinding { artifact_revision:DomainId::new(revision), work_package_revision:DomainId::new(r.get::<_, String>(3)?), input_baseline:DomainId::new(r.get::<_, String>(4)?), verification_rules:DomainId::new(r.get::<_, String>(5)?), target_environment:DomainId::new(r.get::<_, String>(6)?), merge_combination:r.get::<_, Option<String>>(7)?.map(DomainId::new) } })).optional().map_err(StoreError::from)
    }
}

#[cfg(test)]
mod tests {
    use crate::{config::BodConfig, store::SqliteStore};
    #[test]
    fn bindings_cannot_be_modified_or_deleted() {
        let store = SqliteStore::in_memory(&BodConfig::default()).unwrap();
        store.conn.execute_batch("INSERT INTO artifacts(uid,company_id,project_id,kind,title,owner_id,created_at_ms) VALUES('a','c','p','source_code','t','actor',0); INSERT INTO artifact_revisions(revision_id,company_id,artifact_id,storage_kind,storage_ref,digest,size_bytes,mime,produced_by,created_at_ms) VALUES('r','c','a','external','git:x#y','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1,'x','actor',0); INSERT INTO delivery_candidate_bindings(revision_id,company_id,project_id,artifact_id,work_package_revision,input_baseline,verification_rules,target_environment) VALUES('r','c','p','a','wp','input','rules','env');").unwrap();
        assert!(store.conn.execute("UPDATE delivery_candidate_bindings SET input_baseline='other' WHERE revision_id='r'", []).is_err());
        assert!(
            store
                .conn
                .execute(
                    "DELETE FROM delivery_candidate_bindings WHERE revision_id='r'",
                    []
                )
                .is_err()
        );
    }
}
