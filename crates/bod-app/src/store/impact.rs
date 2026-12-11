//! 影响预览的只读查询。只读工作包/依赖边/交付关联/目标，不写库、不派发。
use super::{SqliteStore, StoreError};
use crate::delivery_api::TargetRef;
use crate::impact_preview::{ImpactPreviewQuery, ImpactPreviewView, ImpactTargetView};
use crate::impact_revalidation::{
    ArtifactKind, AssessmentInput, ChangeKind, ChangeTrigger, DependencyEdge, EdgeKind, EdgeSource,
    ImpactAssessment, RevisionId, assess,
};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;

impl SqliteStore {
    pub fn preview_impact(
        &self,
        query: &ImpactPreviewQuery,
    ) -> Result<ImpactPreviewView, StoreError> {
        let issue: Option<String> = self
            .conn
            .query_row(
                "SELECT issue_uid FROM work_package_revisions
                 WHERE company_id = ?1 AND revision_id = ?2",
                params![query.company_id, query.work_package_revision],
                |row| row.get(0),
            )
            .optional()?;
        let revision_diff = self.revision_diff(query)?;
        let Some(issue_uid) = issue else {
            return Ok(ImpactPreviewView {
                project_id: query.project_id.clone(),
                work_package_revision: query.work_package_revision.clone(),
                issue_uid: None,
                affected_targets: Vec::new(),
                revalidation_targets: Vec::new(),
                cost_basis: "unknown".to_string(),
                unknowns: vec![format!(
                    "工作包修订 {} 不存在或不属于这家公司，无法判断影响面",
                    query.work_package_revision
                )],
                revision_diff,
            });
        };

        let edges = super::impact_edge::impact_edges_for_project(
            &self.conn,
            &query.company_id,
            &query.project_id,
        )?;
        if edges.is_empty() {
            return self.preview_from_work_package_links(query, issue_uid, revision_diff);
        }

        let triggers = RevisionId::new(ArtifactKind::Spec, &query.work_package_revision);
        let edges: Vec<DependencyEdge> = edges
            .iter()
            .map(|edge| DependencyEdge {
                from: RevisionId::new(ArtifactKind::Spec, &edge.from_revision),
                to: RevisionId::new(ArtifactKind::Spec, &edge.to_revision),
                kind: edge_kind(edge.kind),
                source: EdgeSource::Explicit {
                    by: edge.basis.clone(),
                },
                scope: edge.scope.clone(),
            })
            .collect();
        let known: Vec<RevisionId> = known_regions(&triggers, &edges);
        let assessment = assess(
            &ChangeTrigger {
                change_id: "impact-preview".to_string(),
                revision: triggers.clone(),
                kind: ChangeKind::Source,
                description: "按显式依赖边计算影响面".to_string(),
            },
            &AssessmentInput {
                old_baseline: "",
                new_baseline: &query.work_package_revision,
                rule_version: "impact-preview/v1",
                known_regions: &known,
                edges: &edges,
            },
            crate::delivery_delegation::now_ms(),
        );

        let mut affected = Vec::new();
        let mut unknowns = Vec::new();
        for (status, hits) in [
            ("changed", vec![(triggers.clone(), Vec::new())]),
            (
                "certain",
                assessment
                    .certain
                    .iter()
                    .map(|hit| (hit.region.clone(), hit.via.clone()))
                    .collect(),
            ),
            (
                "possible",
                assessment
                    .possible
                    .iter()
                    .map(|hit| (hit.region.clone(), hit.via.clone()))
                    .collect(),
            ),
        ] {
            for (region, via) in hits {
                let mut rows = self.targets_for_revision(query, &region.digest, status, &via)?;
                if rows.is_empty() {
                    unknowns.push(format!(
                        "受影响修订 {} 没有可见的交付目标关联",
                        region.short()
                    ));
                }
                affected.append(&mut rows);
            }
        }
        let mut seen = BTreeSet::new();
        affected.retain(|item| {
            seen.insert(format!(
                "{}|{}|{}|{}",
                item.tracking_id,
                item.target.customer_id,
                item.target.environment,
                item.target.deployment_unit.as_deref().unwrap_or("")
            ))
        });
        if affected.is_empty() {
            unknowns.push("该工作包没有可见的交付目标关联；不能据此说没有影响".to_string());
        }
        for hit in &assessment.unknown {
            unknowns.push(format!(
                "修订 {} 与变化点没有可解析的显式关系，影响未知",
                hit.region.short()
            ));
        }
        Ok(ImpactPreviewView {
            project_id: query.project_id.clone(),
            work_package_revision: query.work_package_revision.clone(),
            issue_uid: Some(issue_uid),
            revalidation_targets: affected.clone(),
            affected_targets: affected,
            cost_basis: "unknown：没有按改动的成本估算事实源".to_string(),
            unknowns,
            revision_diff,
        })
    }

    fn preview_from_work_package_links(
        &self,
        query: &ImpactPreviewQuery,
        issue_uid: String,
        revision_diff: Option<crate::impact_preview::ImpactRevisionDiffView>,
    ) -> Result<ImpactPreviewView, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT w.tracking_id, t.customer_id, t.environment, t.deployment_unit,
                    w.work_package_revision
             FROM delivery_tracking_work_packages w
             JOIN delivery_tracking d
               ON d.company_id = w.company_id AND d.tracking_id = w.tracking_id
             JOIN delivery_targets t
               ON t.company_id = w.company_id AND t.tracking_id = w.tracking_id
             JOIN work_package_revisions r
               ON r.company_id = w.company_id AND r.revision_id = w.work_package_revision
             WHERE w.company_id = ?1 AND d.project_id = ?2 AND r.issue_uid = ?3
             ORDER BY w.tracking_id, t.customer_id, t.environment, t.deployment_unit",
        )?;
        let rows = stmt.query_map(
            params![query.company_id, query.project_id, issue_uid],
            |row| {
                let unit: String = row.get(3)?;
                Ok(ImpactTargetView {
                    tracking_id: row.get(0)?,
                    target: TargetRef {
                        customer_id: row.get(1)?,
                        environment: row.get(2)?,
                        deployment_unit: Some(unit).filter(|value| !value.trim().is_empty()),
                    },
                    basis: format!("工作包 {} 与跟踪项关联", row.get::<_, String>(4)?),
                    status: "candidate".to_string(),
                    via: Vec::new(),
                    revalidation: "工作包修订变化：需要按新修订重新核对证据与目标".to_string(),
                })
            },
        )?;
        let affected_targets: Vec<ImpactTargetView> = rows.collect::<Result<Vec<_>, _>>()?;
        let mut unknowns =
            vec!["没有登记依赖边：本预览按工作包关联列出候选目标，不能证明范围完整".to_string()];
        if affected_targets.is_empty() {
            unknowns.push("该工作包没有可见的交付目标关联；不能据此说没有影响".to_string());
        }
        Ok(ImpactPreviewView {
            project_id: query.project_id.clone(),
            work_package_revision: query.work_package_revision.clone(),
            issue_uid: Some(issue_uid),
            revalidation_targets: affected_targets.clone(),
            affected_targets,
            cost_basis: "unknown：没有按改动的成本估算事实源".to_string(),
            unknowns,
            revision_diff,
        })
    }

    fn revision_diff(
        &self,
        query: &ImpactPreviewQuery,
    ) -> Result<Option<crate::impact_preview::ImpactRevisionDiffView>, StoreError> {
        let Some(compare_to) = query.compare_to.as_deref() else {
            return Ok(None);
        };
        let current: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT spec_revision, acceptance_revision FROM work_package_revisions
                 WHERE company_id = ?1 AND revision_id = ?2",
                params![query.company_id, query.work_package_revision],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let old: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT spec_revision, acceptance_revision FROM work_package_revisions
                 WHERE company_id = ?1 AND revision_id = ?2",
                params![query.company_id, compare_to],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((current_spec, current_acc)) = current else {
            return Ok(Some(crate::impact_preview::ImpactRevisionDiffView {
                compare_to: compare_to.to_string(),
                spec_revision: None,
                acceptance_revision: None,
                spec_changed: false,
                acceptance_changed: false,
                note: "当前工作包修订不存在，无法比较".to_string(),
            }));
        };
        let Some((old_spec, old_acc)) = old else {
            return Ok(Some(crate::impact_preview::ImpactRevisionDiffView {
                compare_to: compare_to.to_string(),
                spec_revision: None,
                acceptance_revision: None,
                spec_changed: false,
                acceptance_changed: false,
                note: "对比修订不存在，无法比较".to_string(),
            }));
        };
        Ok(Some(crate::impact_preview::ImpactRevisionDiffView {
            compare_to: compare_to.to_string(),
            spec_revision: Some(format!("{old_spec} -> {current_spec}")),
            acceptance_revision: Some(format!("{old_acc} -> {current_acc}")),
            spec_changed: old_spec != current_spec,
            acceptance_changed: old_acc != current_acc,
            note: "只比较修订标识，不比较内容".to_string(),
        }))
    }

    fn targets_for_revision(
        &self,
        query: &ImpactPreviewQuery,
        revision: &str,
        status: &str,
        via: &[String],
    ) -> Result<Vec<ImpactTargetView>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT w.tracking_id, t.customer_id, t.environment, t.deployment_unit
             FROM delivery_tracking_work_packages w
             JOIN delivery_tracking d
               ON d.company_id = w.company_id AND d.tracking_id = w.tracking_id
             JOIN delivery_targets t
               ON t.company_id = w.company_id AND t.tracking_id = w.tracking_id
             WHERE w.company_id = ?1 AND d.project_id = ?2 AND w.work_package_revision = ?3
             ORDER BY w.tracking_id, t.customer_id, t.environment, t.deployment_unit",
        )?;
        let rows = stmt.query_map(
            params![query.company_id, query.project_id, revision],
            |row| {
                let unit: String = row.get(3)?;
                Ok(ImpactTargetView {
                    tracking_id: row.get(0)?,
                    target: TargetRef {
                        customer_id: row.get(1)?,
                        environment: row.get(2)?,
                        deployment_unit: Some(unit).filter(|value| !value.trim().is_empty()),
                    },
                    basis: format!("工作包 {revision} 与跟踪项关联"),
                    status: status.to_string(),
                    via: via.to_vec(),
                    revalidation: "工作包修订变化：需要按新修订重新核对证据与目标".to_string(),
                })
            },
        )?;
        rows.collect::<Result<Vec<_>, _>>().map_err(StoreError::Sql)
    }
}

fn edge_kind(kind: crate::impact_edges::ImpactEdgeKind) -> EdgeKind {
    match kind {
        crate::impact_edges::ImpactEdgeKind::Requires => EdgeKind::Requires,
        crate::impact_edges::ImpactEdgeKind::Implements => EdgeKind::Implements,
        crate::impact_edges::ImpactEdgeKind::Verifies => EdgeKind::Verifies,
        crate::impact_edges::ImpactEdgeKind::BuiltFrom => EdgeKind::BuiltFrom,
        crate::impact_edges::ImpactEdgeKind::DeployedTo => EdgeKind::DeployedTo,
    }
}

fn known_regions(trigger: &RevisionId, edges: &[DependencyEdge]) -> Vec<RevisionId> {
    let mut out = BTreeSet::new();
    out.insert(trigger.clone());
    for edge in edges {
        out.insert(edge.from.clone());
        out.insert(edge.to.clone());
    }
    out.into_iter().collect()
}

#[allow(dead_code)]
fn _assessment_status(assessment: &ImpactAssessment, region: &RevisionId) -> String {
    assessment.status(region).as_str().to_string()
}
