//! Requirement-block merge of OpenSpec deltas into a complete living spec.
//!
//! Archive is not a whole-file overwrite. ADDED appends, MODIFIED replaces the
//! matching `### Requirement:` block, REMOVED deletes by title. RENAMED is
//! refused. Title keys collapse case and whitespace the same way
//! `openspec_integration::requirement_id` does.

use super::ArchiveError;

#[derive(Debug)]
pub(super) enum OverlayAction {
    CopyBytes,
    RefuseTargetExists,
    Write(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ReqBlock {
    title: String,
    key: String,
    raw: String,
}

#[derive(Default)]
struct Delta {
    purpose: Option<String>,
    added: Vec<ReqBlock>,
    modified: Vec<ReqBlock>,
    removed: Vec<ReqBlock>,
    saw_added: bool,
    saw_modified: bool,
    saw_removed: bool,
}

impl Delta {
    fn has_ops(&self) -> bool {
        self.saw_added || self.saw_modified || self.saw_removed
    }
}

enum Heading {
    Purpose,
    Other,
    Added,
    Modified,
    Removed,
    Unsupported(String),
}

enum Section {
    Preamble,
    Purpose,
    Added,
    Modified,
    Removed,
}

/// Decide how a Change `spec.md` lands on the staged baseline copy.
pub(super) fn overlay_spec_text(
    name: &str,
    rel: &str,
    baseline: Option<&str>,
    delta_text: &str,
) -> Result<OverlayAction, ArchiveError> {
    let delta = parse_delta(name, rel, delta_text)?;
    match (baseline, delta.has_ops()) {
        (Some(_), false) => Ok(OverlayAction::RefuseTargetExists),
        (None, false) => Ok(OverlayAction::CopyBytes),
        (None, true) => {
            if let Some(title) = delta
                .removed
                .first()
                .or(delta.modified.first())
                .map(|block| block.title.clone())
            {
                return Err(ArchiveError::RequirementMissing {
                    name: name.to_string(),
                    path: rel.to_string(),
                    title,
                });
            }
            let capability = capability_name(rel)?;
            Ok(OverlayAction::Write(materialize_new(capability, &delta)))
        }
        (Some(baseline), true) => Ok(OverlayAction::Write(merge_onto(
            name, rel, baseline, &delta,
        )?)),
    }
}

fn parse_delta(name: &str, rel: &str, text: &str) -> Result<Delta, ArchiveError> {
    let text = normalize_newlines(text);
    let mut delta = Delta::default();
    let mut section = Section::Preamble;
    let mut purpose = String::new();
    let mut current: Option<ReqBlock> = None;

    for line in text.lines() {
        if let Some(heading) = classify_heading(line) {
            flush_block(name, rel, &mut delta, &section, current.take())?;
            match heading {
                Heading::Unsupported(section_name) => {
                    return Err(ArchiveError::UnsupportedDelta {
                        name: name.to_string(),
                        path: rel.to_string(),
                        section: section_name,
                    });
                }
                Heading::Purpose => section = Section::Purpose,
                Heading::Other => section = Section::Preamble,
                Heading::Added => {
                    section = Section::Added;
                    delta.saw_added = true;
                }
                Heading::Modified => {
                    section = Section::Modified;
                    delta.saw_modified = true;
                }
                Heading::Removed => {
                    section = Section::Removed;
                    delta.saw_removed = true;
                }
            }
            continue;
        }
        if let Some(title) = requirement_title(line) {
            if title.is_empty() {
                return Err(ArchiveError::UnsupportedDelta {
                    name: name.to_string(),
                    path: rel.to_string(),
                    section: "### Requirement:".to_string(),
                });
            }
            match section {
                Section::Added | Section::Modified | Section::Removed => {
                    flush_block(name, rel, &mut delta, &section, current.take())?;
                    current = Some(ReqBlock {
                        key: title_key(&title),
                        title,
                        raw: format!("{line}\n"),
                    });
                }
                Section::Purpose => {
                    purpose.push_str(line);
                    purpose.push('\n');
                }
                Section::Preamble => {}
            }
            continue;
        }
        match section {
            Section::Purpose => {
                purpose.push_str(line);
                purpose.push('\n');
            }
            Section::Added | Section::Modified | Section::Removed => {
                if let Some(block) = current.as_mut() {
                    block.raw.push_str(line);
                    block.raw.push('\n');
                }
            }
            Section::Preamble => {}
        }
    }
    flush_block(name, rel, &mut delta, &section, current.take())?;
    let purpose = purpose.trim();
    if !purpose.is_empty() {
        delta.purpose = Some(purpose.to_string());
    }
    Ok(delta)
}

fn flush_block(
    name: &str,
    rel: &str,
    delta: &mut Delta,
    section: &Section,
    block: Option<ReqBlock>,
) -> Result<(), ArchiveError> {
    let Some(block) = block else {
        return Ok(());
    };
    let dest = match section {
        Section::Added => &mut delta.added,
        Section::Modified => &mut delta.modified,
        Section::Removed => &mut delta.removed,
        Section::Preamble | Section::Purpose => return Ok(()),
    };
    if dest.iter().any(|existing| existing.key == block.key) {
        return Err(ArchiveError::RequirementExists {
            name: name.to_string(),
            path: rel.to_string(),
            title: block.title,
        });
    }
    dest.push(block);
    Ok(())
}

fn classify_heading(line: &str) -> Option<Heading> {
    let trimmed = line.trim();
    if !trimmed.starts_with("## ") {
        return None;
    }
    if trimmed == "## Purpose" {
        return Some(Heading::Purpose);
    }
    if trimmed.ends_with(" Requirements") {
        return Some(match trimmed {
            "## ADDED Requirements" => Heading::Added,
            "## MODIFIED Requirements" => Heading::Modified,
            "## REMOVED Requirements" => Heading::Removed,
            other => Heading::Unsupported(other.to_string()),
        });
    }
    Some(Heading::Other)
}

fn requirement_title(line: &str) -> Option<String> {
    line.trim()
        .strip_prefix("### Requirement:")
        .map(|title| title.trim().to_string())
}

fn merge_onto(
    name: &str,
    rel: &str,
    baseline: &str,
    delta: &Delta,
) -> Result<String, ArchiveError> {
    let mut spec = parse_living(name, rel, baseline)?;
    for block in &delta.removed {
        let idx = spec
            .blocks
            .iter()
            .position(|existing| existing.key == block.key)
            .ok_or_else(|| ArchiveError::RequirementMissing {
                name: name.to_string(),
                path: rel.to_string(),
                title: block.title.clone(),
            })?;
        spec.blocks.remove(idx);
    }
    for block in &delta.modified {
        let idx = spec
            .blocks
            .iter()
            .position(|existing| existing.key == block.key)
            .ok_or_else(|| ArchiveError::RequirementMissing {
                name: name.to_string(),
                path: rel.to_string(),
                title: block.title.clone(),
            })?;
        spec.blocks[idx] = block.clone();
    }
    for block in &delta.added {
        if spec.blocks.iter().any(|existing| existing.key == block.key) {
            return Err(ArchiveError::RequirementExists {
                name: name.to_string(),
                path: rel.to_string(),
                title: block.title.clone(),
            });
        }
        spec.blocks.push(block.clone());
    }
    Ok(spec.render())
}

struct LivingSpec {
    preamble: String,
    blocks: Vec<ReqBlock>,
}

impl LivingSpec {
    fn render(&self) -> String {
        let mut out = self.preamble.trim_end().to_string();
        if !out.is_empty() {
            out.push('\n');
        }
        if !self.blocks.is_empty() {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&join_raw(&self.blocks));
        }
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out
    }
}

fn parse_living(name: &str, rel: &str, text: &str) -> Result<LivingSpec, ArchiveError> {
    let text = normalize_newlines(text);
    let mut preamble = String::new();
    let mut blocks = Vec::new();
    let mut current: Option<ReqBlock> = None;
    for line in text.lines() {
        if let Some(title) = requirement_title(line) {
            if title.is_empty() {
                return Err(ArchiveError::UnsupportedDelta {
                    name: name.to_string(),
                    path: rel.to_string(),
                    section: "### Requirement:".to_string(),
                });
            }
            if let Some(block) = current.take() {
                push_living_block(name, rel, &mut blocks, block)?;
            }
            current = Some(ReqBlock {
                key: title_key(&title),
                title,
                raw: format!("{line}\n"),
            });
        } else if let Some(block) = current.as_mut() {
            block.raw.push_str(line);
            block.raw.push('\n');
        } else {
            preamble.push_str(line);
            preamble.push('\n');
        }
    }
    if let Some(block) = current {
        push_living_block(name, rel, &mut blocks, block)?;
    }
    Ok(LivingSpec { preamble, blocks })
}

fn push_living_block(
    name: &str,
    rel: &str,
    blocks: &mut Vec<ReqBlock>,
    block: ReqBlock,
) -> Result<(), ArchiveError> {
    if blocks.iter().any(|existing| existing.key == block.key) {
        return Err(ArchiveError::RequirementExists {
            name: name.to_string(),
            path: rel.to_string(),
            title: block.title,
        });
    }
    blocks.push(block);
    Ok(())
}

fn materialize_new(capability: &str, delta: &Delta) -> String {
    let mut out = format!("# {capability} Specification\n");
    if let Some(purpose) = &delta.purpose {
        out.push_str("\n## Purpose\n\n");
        out.push_str(purpose);
        out.push('\n');
    }
    out.push_str("\n## Requirements\n");
    if !delta.added.is_empty() {
        out.push('\n');
        out.push_str(&join_raw(&delta.added));
    }
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn join_raw(blocks: &[ReqBlock]) -> String {
    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 && !out.ends_with("\n\n") {
            if out.ends_with('\n') {
                out.push('\n');
            } else {
                out.push_str("\n\n");
            }
        }
        out.push_str(block.raw.trim_end());
        out.push('\n');
    }
    out
}

fn capability_name(rel: &str) -> Result<&str, ArchiveError> {
    let mut parts = rel.split('/');
    let file = parts.next_back();
    let cap = parts.next_back();
    match (file, cap) {
        (Some("spec.md"), Some(name)) if !name.is_empty() => Ok(name),
        _ => Err(ArchiveError::PathEscape {
            name: rel.to_string(),
        }),
    }
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Same algorithm as `openspec_integration::requirement_id`.
fn title_key(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut last_space = false;
    for ch in title.chars() {
        if ch.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else {
            last_space = false;
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIVING: &str = "# existing Specification\n\n## Purpose\n保留。\n\n## Requirements\n\n### Requirement: 已归档\n\n旧正文。\n\n#### Scenario: 旧场景\n- **WHEN** 输入\n- **THEN** 旧输出\n\n### Requirement: 保持不动\n\n旁路。\n";

    fn write(baseline: Option<&str>, delta: &str) -> OverlayAction {
        overlay_spec_text("demo", "existing/spec.md", baseline, delta).unwrap()
    }

    fn code(baseline: Option<&str>, delta: &str) -> &'static str {
        overlay_spec_text("demo", "existing/spec.md", baseline, delta)
            .unwrap_err()
            .as_code()
    }

    fn text(action: OverlayAction) -> String {
        match action {
            OverlayAction::Write(text) => text,
            OverlayAction::CopyBytes => panic!("expected Write, got CopyBytes"),
            OverlayAction::RefuseTargetExists => panic!("expected Write, got RefuseTargetExists"),
        }
    }

    #[test]
    fn modified_replaces_matching_block_and_keeps_the_rest() {
        let staged = text(write(
            Some(LIVING),
            "## MODIFIED Requirements\n\n### Requirement:  已归档\n\n新正文。\n\n#### Scenario: 新场景\n- **WHEN** 输入\n- **THEN** 新输出\n",
        ));
        assert!(staged.contains("新正文"));
        assert!(staged.contains("保持不动"));
        assert!(staged.contains("保留。"));
        assert!(!staged.contains("旧正文"));
        assert!(!staged.contains("## MODIFIED Requirements"));
    }

    #[test]
    fn added_appends_when_title_is_new() {
        let staged = text(write(
            Some(LIVING),
            "## ADDED Requirements\n\n### Requirement: 追加\n\n新能力。\n",
        ));
        assert!(staged.contains("已归档"));
        assert!(staged.contains("追加"));
        assert!(staged.contains("新能力。"));
    }

    #[test]
    fn removed_deletes_matching_block() {
        let staged = text(write(
            Some(LIVING),
            "## REMOVED Requirements\n\n### Requirement: 已归档\n",
        ));
        assert!(!staged.contains("已归档"));
        assert!(staged.contains("保持不动"));
    }

    #[test]
    fn missing_modified_title_is_requirement_missing() {
        assert_eq!(
            code(
                Some(LIVING),
                "## MODIFIED Requirements\n\n### Requirement: 不存在\n\n正文。\n",
            ),
            "BOD_ARCHIVE_REQUIREMENT_MISSING"
        );
    }

    #[test]
    fn added_duplicate_title_is_requirement_exists() {
        assert_eq!(
            code(
                Some(LIVING),
                "## ADDED Requirements\n\n### Requirement: 已归档\n\n重复。\n",
            ),
            "BOD_ARCHIVE_REQUIREMENT_EXISTS"
        );
    }

    #[test]
    fn renamed_section_is_unsupported() {
        assert_eq!(
            code(
                Some(LIVING),
                "## RENAMED Requirements\n\n- FROM: `已归档`\n- TO: `新名`\n",
            ),
            "BOD_ARCHIVE_UNSUPPORTED_DELTA"
        );
    }

    #[test]
    fn dest_exists_without_ops_refuses_overwrite() {
        match write(Some(LIVING), "# Delta\n\n### Requirement: 覆盖\n") {
            OverlayAction::RefuseTargetExists => {}
            OverlayAction::CopyBytes | OverlayAction::Write(_) => {
                panic!("whole-file dump onto an existing spec must stay TARGET_EXISTS")
            }
        }
    }

    #[test]
    fn dest_missing_without_ops_copies_bytes() {
        match write(None, "# Spec\n\n### Requirement: 新增能力\n") {
            OverlayAction::CopyBytes => {}
            OverlayAction::RefuseTargetExists | OverlayAction::Write(_) => {
                panic!("new path without delta sections must copy")
            }
        }
    }

    #[test]
    fn dest_missing_added_materializes_living_spec() {
        let staged = text(write(
            None,
            "# Spec Delta: added\n\n## Purpose\n说明。\n\n## ADDED Requirements\n\n### Requirement: 新增\n\n系统 SHALL 保留事实。\n",
        ));
        assert!(staged.starts_with("# existing Specification\n"));
        assert!(staged.contains("## Purpose\n\n说明。\n"));
        assert!(staged.contains("## Requirements\n"));
        assert!(staged.contains("### Requirement: 新增"));
        assert!(!staged.contains("## ADDED Requirements"));
        assert!(!staged.contains("Spec Delta"));
    }

    #[test]
    fn dest_missing_modified_is_requirement_missing() {
        assert_eq!(
            code(
                None,
                "## MODIFIED Requirements\n\n### Requirement: 已归档\n\n新正文。\n",
            ),
            "BOD_ARCHIVE_REQUIREMENT_MISSING"
        );
    }
}
