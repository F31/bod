//! 工作台 DTO 生成与漂移检查（6.2 / ADR-0012「生成 DTO 的入口写进构建脚本」）。
//!
//! 契约只有一份（ADR-0004）：`verification/openapi.json` 由 `crates/bod-app` 的 `ROUTES`
//! 投影而来。这里把它转成 TypeScript 类型，页面只 `import` 生成物，不再手抄字段。
//!
//! 四条规则：
//!
//! 1. **生成器不猜**：遇到没实现的 JSON Schema 构造直接报错，不回落 `any`。
//!    回落 `any` 的后果很具体——字段名写错了也能编译，那正是 6.2 要消灭的东西。
//! 2. **输出确定**：组件按名字排序、字段按名字排序、LF 换行、末尾一个换行。
//!    否则两次运行的顺序差异会让漂移检查变成噪音，最后被当成「又红了，跳过」。
//! 3. **漂移必须能失败**：`--check` 与 `[G-1c]` 逐字比较，改契约字段名不重新生成即 FAIL。
//! 4. **手抄要能被指出来**：`[G-1d]` 只查「契约类型名被手写在生成物之外」。字段级复制
//!    在 TypeScript 里不可靠地区分（`{ pid, address }` 既可能是桥接形状也可能是契约子集），
//!    所以字段级的防线是反向验证——改契约字段名后漂移检查失败，页面拿到的新类型里没有旧名字。

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// 契约位置（相对仓库根）。
pub const CONTRACT_PATH: &str = "verification/openapi.json";
/// 生成物位置（相对仓库根）。
pub const OUTPUT_PATH: &str = "apps/workbench/src/generated/api.ts";

/// `xtask workbench-dto [--check]`。
pub fn run(root: &Path, args: &[String]) -> bool {
    match args {
        [] => {
            let contract = root.join(CONTRACT_PATH);
            let (text, count) = match load_and_generate(&contract) {
                Ok(generated) => generated,
                Err(err) => {
                    println!("[workbench-dto] FAIL {err}");
                    return false;
                }
            };
            let out = root.join(OUTPUT_PATH);
            if let Some(parent) = out.parent()
                && let Err(err) = fs::create_dir_all(parent)
            {
                println!("[workbench-dto] FAIL 创建目录 {}：{err}", parent.display());
                return false;
            }
            match fs::write(&out, text) {
                Ok(()) => {
                    println!(
                        "[workbench-dto] 已生成 {OUTPUT_PATH}（来源 {CONTRACT_PATH}，{count} 个组件）"
                    );
                    true
                }
                Err(err) => {
                    println!("[workbench-dto] FAIL 写入 {OUTPUT_PATH}：{err}");
                    false
                }
            }
        }
        [flag] if flag == "--check" => check(root),
        _ => {
            println!("用法：cargo xtask workbench-dto [--check]");
            false
        }
    }
}

fn load_and_generate(contract: &Path) -> Result<(String, usize), String> {
    let raw = fs::read_to_string(contract)
        .map_err(|err| format!("读不到 {}：{err}", contract.display()))?;
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|err| format!("{} 不是合法 JSON：{err}", contract.display()))?;
    let count = parsed
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .map(|map| map.len())
        .ok_or_else(|| format!("{} 缺少 components.schemas", contract.display()))?;
    let text = generate(&parsed)?;
    Ok((text, count))
}

/// 漂移检查：磁盘上的生成物必须逐字等于「现在按契约重新生成」的结果。
///
/// 供 `xtask verify --stage P0` 的 `[G-1c]` 调用；`workbench-dto --check` 也是这一条。
pub fn check(root: &Path) -> bool {
    match drift(root) {
        Ok(count) => {
            println!("[G-1c] PASS 工作台 DTO 与契约一致（{count} 个组件）");
            true
        }
        Err(message) => {
            println!("[G-1c] FAIL {message}");
            false
        }
    }
}

/// 返回组件数；失败时返回人能照着做的说明。
pub fn drift(root: &Path) -> Result<usize, String> {
    let (expected, count) = load_and_generate(&root.join(CONTRACT_PATH))?;
    let on_disk = fs::read_to_string(root.join(OUTPUT_PATH)).unwrap_or_default();
    if on_disk == expected {
        return Ok(count);
    }
    if on_disk.is_empty() {
        return Err(format!(
            "{OUTPUT_PATH} 不存在或为空；运行 `cargo xtask workbench-dto` 生成"
        ));
    }
    Err(format!(
        "{OUTPUT_PATH} 与 {CONTRACT_PATH} 不一致（{first_diff}）；运行 `cargo xtask workbench-dto` 重新生成并一并提交",
        first_diff = first_difference(&on_disk, &expected)
    ))
}

fn first_difference(on_disk: &str, expected: &str) -> String {
    let mut a = on_disk.lines().enumerate();
    let mut b = expected.lines().enumerate();
    loop {
        match (a.next(), b.next()) {
            (None, None) => return "内容相同但换行/末尾不同".to_string(),
            (Some((_, left)), Some((_, right))) if left == right => continue,
            (Some((index, left)), Some((_, right))) => {
                return format!(
                    "第 {} 行，磁盘上 `{}`，契约生成 `{}`",
                    index + 1,
                    truncate(left),
                    truncate(right)
                );
            }
            (Some((index, left)), None) => {
                return format!("第 {} 行多出 `{}`（契约里没有）", index + 1, truncate(left));
            }
            (None, Some((index, right))) => {
                return format!("第 {} 行缺失 `{}`（契约里有）", index + 1, truncate(right));
            }
        }
    }
}

fn truncate(line: &str) -> String {
    const MAX: usize = 120;
    if line.chars().count() <= MAX {
        return line.to_string();
    }
    let head: String = line.chars().take(MAX).collect();
    format!("{head}…")
}

fn schema_names_of(contract: &Path) -> Option<Vec<String>> {
    let raw = fs::read_to_string(contract).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    parsed
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .map(|map| map.keys().cloned().collect())
}

/// 把契约投影成 TypeScript 类型文本。
pub fn generate(contract: &Value) -> Result<String, String> {
    let schemas = contract
        .pointer("/components/schemas")
        .and_then(Value::as_object)
        .ok_or_else(|| "契约缺少 components.schemas".to_string())?;

    let mut names: Vec<&String> = schemas.keys().collect();
    names.sort();

    let title = contract
        .pointer("/info/title")
        .and_then(Value::as_str)
        .unwrap_or("(未命名契约)");
    let version = contract
        .pointer("/info/version")
        .and_then(Value::as_str)
        .unwrap_or("(无版本)");
    let openapi = contract
        .get("openapi")
        .and_then(Value::as_str)
        .unwrap_or("(无 OpenAPI 版本)");

    let mut out = String::new();
    writeln!(
        out,
        "// 本文件由 `cargo xtask workbench-dto` 从 {CONTRACT_PATH} 生成，不要手改。"
    )
    .expect("写字符串不会失败");
    writeln!(
        out,
        "// 契约：{title} · {version} · OpenAPI {openapi}（`crates/bod-app` 的 ROUTES → schemars 投影，ADR-0004）。"
    )
    .expect("写字符串不会失败");
    writeln!(
        out,
        "// 漂移检查：`cargo xtask workbench-dto --check`（`xtask verify --stage P0` 的 [G-1c] 跑同一条）。"
    )
    .expect("写字符串不会失败");
    writeln!(
        out,
        "// 字段名保持契约的 snake_case：前端不做驼峰转换，少一层映射就少一处漂移点。"
    )
    .expect("写字符串不会失败");
    writeln!(
        out,
        "// 整数统一映射为 number：超过 2^53 的 uint64 会丢精度，不得在界面侧依赖精确相等。"
    )
    .expect("写字符串不会失败");
    writeln!(out, "// 组件数：{}。", names.len()).expect("写字符串不会失败");

    for name in &names {
        let schema = &schemas[*name];
        out.push('\n');
        write_component(&mut out, name, schema, &names)?;
    }

    Ok(out)
}

/// TypeScript 对象键：合法标识符原样，否则用 JSON 字符串字面量。
/// 契约里 `gen_ai.usage.input_tokens` 这类带点的键必须加引号，否则生成物无法编译。
fn ts_key(key: &str) -> String {
    let mut chars = key.chars();
    let valid = chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_' || ch == '$')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$');
    if valid {
        key.to_string()
    } else {
        serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\""))
    }
}

fn write_component(
    out: &mut String,
    name: &str,
    schema: &Value,
    names: &[&String],
) -> Result<(), String> {
    let object = schema
        .as_object()
        .ok_or_else(|| format!("组件 {name} 不是 schema 对象"))?;

    if let Some(values) = object.get("enum") {
        let values = values
            .as_array()
            .ok_or_else(|| format!("组件 {name} 的 enum 不是数组"))?;
        let mut literals = Vec::new();
        for value in values {
            literals
                .push(serde_json::to_string(value).map_err(|err| format!("组件 {name}：{err}"))?);
        }
        if literals.is_empty() {
            // 空枚举会生成 `export type X =` 这种不合法的 TS；宁可报错。
            return Err(format!("组件 {name} 的 enum 没有取值"));
        }
        writeln!(out, "export type {name} =").expect("写字符串不会失败");
        for (index, literal) in literals.iter().enumerate() {
            let tail = if index + 1 == literals.len() { ";" } else { "" };
            writeln!(out, "  | {literal}{tail}").expect("写字符串不会失败");
        }
        return Ok(());
    }

    let properties = object.get("properties").and_then(Value::as_object);
    let is_plain_object =
        object.get("type").is_none_or(|kind| kind == "object") && properties.is_some();
    if !is_plain_object {
        let ts = ts_type(schema, names, name)?;
        writeln!(out, "export type {name} = {ts};").expect("写字符串不会失败");
        return Ok(());
    }

    let properties = properties.expect("上面已确认存在");
    reject_unimplemented_map(object, name)?;
    let required: Vec<&str> = object
        .get("required")
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let mut keys: Vec<&String> = properties.keys().collect();
    keys.sort();

    writeln!(out, "export interface {name} {{").expect("写字符串不会失败");
    for key in keys {
        let field = ts_type(&properties[key], names, &format!("{name}.{key}"))?;
        let optional = if required.contains(&key.as_str()) {
            ""
        } else {
            "?"
        };
        writeln!(out, "  {}{optional}: {field};", ts_key(key)).expect("写字符串不会失败");
    }
    writeln!(out, "}}").expect("写字符串不会失败");
    Ok(())
}

/// `additionalProperties` 只支持 `false`（schemars 给不可扩张对象都这么写）。
///
/// 映射表形态（`additionalProperties: {type: ...}`）还没实现：宁可报错，也不要发一个
/// `Record<string, any>` 出去——那会让「字段写错也能编译」重新出现。
fn reject_unimplemented_map(
    object: &serde_json::Map<String, Value>,
    location: &str,
) -> Result<(), String> {
    if let Some(extra) = object.get("additionalProperties")
        && extra != &Value::Bool(false)
    {
        return Err(format!(
            "{location} 的 additionalProperties 尚未支持：{extra}"
        ));
    }
    Ok(())
}

fn ts_type(schema: &Value, names: &[&String], location: &str) -> Result<String, String> {
    let object = schema
        .as_object()
        .ok_or_else(|| format!("{location} 不是 schema 对象：{schema}"))?;

    if let Some(reference) = object.get("$ref") {
        let reference = reference
            .as_str()
            .ok_or_else(|| format!("{location} 的 $ref 不是字符串"))?;
        let target = reference.rsplit('/').next().unwrap_or_default();
        if !names.iter().any(|name| name.as_str() == target) {
            return Err(format!("{location} 引用了不存在的组件：{reference}"));
        }
        return Ok(target.to_string());
    }

    if let Some(branches) = object.get("anyOf").or_else(|| object.get("oneOf")) {
        let branches = branches
            .as_array()
            .ok_or_else(|| format!("{location} 的联合分支不是数组"))?;
        let mut parts = Vec::new();
        for branch in branches {
            let part = ts_type(branch, names, location)?;
            if !parts.contains(&part) {
                parts.push(part);
            }
        }
        return Ok(parts.join(" | "));
    }

    if let Some(values) = object.get("enum") {
        let values = values
            .as_array()
            .ok_or_else(|| format!("{location} 的 enum 不是数组"))?;
        let mut literals = Vec::new();
        for value in values {
            let literal = serde_json::to_string(value)
                .map_err(|err| format!("{location} 的 enum 值无法序列化：{err}"))?;
            if !literals.contains(&literal) {
                literals.push(literal);
            }
        }
        return Ok(literals.join(" | "));
    }

    reject_unimplemented_map(object, location)?;

    let declared: Vec<&str> = match object.get("type") {
        Some(Value::String(kind)) => vec![kind.as_str()],
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        None if object.contains_key("properties") => vec!["object"],
        _ => return Err(format!("{location} 缺少可用 type：{schema}")),
    };

    let nullable = declared.contains(&"null");
    let mut base: Vec<&str> = declared
        .iter()
        .copied()
        .filter(|kind| *kind != "null")
        .collect();
    base.dedup();
    if base.is_empty() {
        // `{"type": "null"}`：schemars 在 `anyOf` 里用这种写法表达「可以没有」。
        if nullable {
            return Ok("null".to_string());
        }
        return Err(format!("{location} 没有可用的 type：{schema}"));
    }
    if base.len() > 1 {
        return Err(format!("{location} 的多类型联合尚未支持：{declared:?}"));
    }

    let inner = match base.first().copied() {
        Some("string") => "string".to_string(),
        Some("integer") | Some("number") => "number".to_string(),
        Some("boolean") => "boolean".to_string(),
        Some("array") => {
            let items = object
                .get("items")
                .ok_or_else(|| format!("{location} 是数组但缺 items"))?;
            let inner = ts_type(items, names, &format!("{location}[]"))?;
            format!("Array<{inner}>")
        }
        Some("object") => {
            let properties = object
                .get("properties")
                .and_then(Value::as_object)
                .ok_or_else(|| format!("{location} 是空对象：暂不支持内联空对象"))?;
            let required: Vec<&str> = object
                .get("required")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let mut keys: Vec<&String> = properties.keys().collect();
            keys.sort();
            let mut fields = Vec::new();
            for key in keys {
                let field = ts_type(&properties[key], names, &format!("{location}.{key}"))?;
                let optional = if required.contains(&key.as_str()) {
                    ""
                } else {
                    "?"
                };
                fields.push(format!("{}{optional}: {field}", ts_key(key)));
            }
            format!("{{ {} }}", fields.join("; "))
        }
        other => return Err(format!("{location} 不支持的 type：{other:?}")),
    };

    Ok(if nullable {
        format!("{inner} | null")
    } else {
        inner
    })
}

/// 手抄守卫：生成物之外不得再声明与契约组件同名的类型。
///
/// 返回 `文件:行 声明了 X` 形式的违规描述；空表示通过。
pub fn hand_written(root: &Path) -> Vec<String> {
    let names = match schema_names_of(&root.join(CONTRACT_PATH)) {
        Some(names) => names,
        None => {
            return vec![format!("读不到 {CONTRACT_PATH}，无法确定契约组件名")];
        }
    };
    let mut sources = Vec::new();
    collect_sources(&root.join("apps/workbench/src"), &mut sources);
    let mut hits = Vec::new();
    for path in sources {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();
        for line_no in declaration_hits(&text, &names) {
            hits.push(format!(
                "{relative}:{line_no} 手写了契约类型 {}",
                declared_name_at(&text, line_no).unwrap_or_default()
            ));
        }
    }
    hits
}

/// `[G-1d]` 的打印与判定。
pub fn check_hand_written(root: &Path) -> bool {
    let hits = hand_written(root);
    if hits.is_empty() {
        println!("[G-1d] PASS 工作台未手抄契约类型名（页面只从 generated/api.ts 取类型）");
        true
    } else {
        println!("[G-1d] FAIL 工作台手抄了契约类型：");
        for hit in &hits {
            println!("  - {hit}");
        }
        println!("  改法：删掉手写声明，改成 `import type {{ X }} from \"./generated/api\"`");
        false
    }
}

fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if path.is_dir() {
            // `generated` 是生成物本身；其余是构建产物，不该被当成源码。
            if matches!(
                name.as_str(),
                "generated" | "node_modules" | "dist" | ".test-build"
            ) {
                continue;
            }
            collect_sources(&path, out);
            continue;
        }
        if name.ends_with(".ts") || name.ends_with(".vue") {
            out.push(path);
        }
    }
}

/// 在源码里找「声明了契约组件名」的行号（1 起）。纯函数，便于用夹具反证。
fn declaration_hits(text: &str, names: &[String]) -> Vec<usize> {
    let mut hits = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(name) = declared_name(trimmed)
            && names.iter().any(|candidate| candidate == name)
        {
            hits.push(index + 1);
        }
    }
    hits
}

/// 从一行开头提取 `interface X` / `type X =` 的 X；不是声明就返回 `None`。
fn declared_name(line: &str) -> Option<&str> {
    let mut rest = line;
    for prefix in ["export ", "declare ", "export declare ", "default "] {
        if let Some(stripped) = rest.strip_prefix(prefix) {
            rest = stripped.trim_start();
        }
    }
    let rest = rest
        .strip_prefix("interface ")
        .or_else(|| rest.strip_prefix("type "))?
        .trim_start();
    let end = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    Some(&rest[..end])
}

fn declared_name_at(text: &str, line_no: usize) -> Option<String> {
    let line = text.lines().nth(line_no.checked_sub(1)?)?;
    declared_name(line.trim_start()).map(|name| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository_contract() -> Value {
        let raw =
            fs::read_to_string(crate::workspace_root().join(CONTRACT_PATH)).expect("契约应存在");
        serde_json::from_str(&raw).expect("契约应是合法 JSON")
    }

    #[test]
    fn repository_contract_matches_the_committed_types() {
        // 这条与 `[G-1c]` 查同一件事，但让 `cargo test -p xtask` 也能拦住漂移。
        let drifted = drift(&crate::workspace_root());
        assert!(
            drifted.is_ok(),
            "生成物与契约不一致：{}",
            drifted.unwrap_err()
        );
        assert_eq!(
            drifted.unwrap(),
            152,
            "组件数变了就说明契约换了，读数要一起更新\
             （152 = 149 + 备份保留期的 BackupRetentionRequest / BackupRetentionView / DueBackupView；\
             149 = 146 + 到期复核的 RetentionReviewView / DueMaterialView / DueCopyView；\
             146 = 144 + 已导出副本的 ExportedCopyRequest / ExportedCopyView；\
             144 = 143 + 影响修订差异的 ImpactRevisionDiffView；\
             143 = 140 + 依赖边的 ImpactEdgeRequest / ImpactEdgeResponse / ImpactEdgeView；\
             140 = 138 + 影响预览的 ImpactPreviewView / ImpactTargetView；\
             138 = 135 + 附件的 DeliveryAttachmentRequest / DeliveryAttachmentResponse / AttachmentView；\
             135 = 132 + 客户签收的 DeliveryAcceptanceReceiptRequest / DeliveryAcceptanceReceiptResponse / AcceptanceReceiptView；\
             132 = 131 + 观察内容语义的 ContentKind；\
             131 = 124 + repository 命令的 RepositoryCommandRequest / ClaimRequest / PlanRequest / PlanItemRequest / CheckRequest / RepositoryCommandResponse / RepositoryCommandErrorResponse；\
             124 = 117 + 主体凭据的 IssueCommand / IssuedCredential / CredentialView / CredentialListResponse / RevokeCommand / SessionResponse / CredentialErrorResponse；\
             117 = 112 + 协调改组的 RegroupCommand / RegroupReport / RegroupErrorResponse / BasisObservation / CandidateView；\
             112 = 108 + 档位命令的 TierCommand / TierDecisionReport / TierWrittenRow\
             / TierErrorResponse；108 = 105 + 唯一写者收口 1a 的 FileChannelRequest / FileChannelResponse\
             / FileChannelOperation；105 = 86 + V16-T1 的 DecisionRevisionConflict + 2.2 的 DecisionDisposition\
             + 1.8 ① 的 SignoffEntry + 1.8 ① 写入口的 DeliverySignoffRequest / DeliverySignoffResponse\
             + 2.3 的 TimelineNode / TimelineNodeState\
             + 3.1 的 ContextRefView / ContextRefState\
             + 1.4/1.5 的 MaterialDisposalPreviewView / ImpactItemView / ReceiptItemView\
             / ReceiptView / MaterialReceiptView / RecoveryRunView / MaterialDisposalRequest\
             / MaterialDisposalResponse / MaterialRecoveryRequest / MaterialRecoveryResponse）"
        );
    }

    #[test]
    fn renaming_a_contract_field_renames_the_generated_field() {
        // 反向验证的单元版：契约改字段名，生成物必须跟着改。
        // 如果这里还能生成旧名字，说明生成器在抄一份写死的表，而不是读契约。
        let mut contract = repository_contract();
        let view = contract
            .pointer_mut("/components/schemas/DeliveryTrackingView/properties")
            .and_then(Value::as_object_mut)
            .expect("DeliveryTrackingView 应有 properties");
        let value = view.remove("tracking_id").expect("应有 tracking_id");
        view.insert("tracking_ref".to_string(), value);
        // 真实改名会连 `required` 一起改；不改的话新字段会变成可选，测试就测不到「必填」这一半。
        let required = contract
            .pointer_mut("/components/schemas/DeliveryTrackingView/required")
            .and_then(Value::as_array_mut)
            .expect("应有 required");
        for entry in required.iter_mut() {
            if entry.as_str() == Some("tracking_id") {
                *entry = Value::String("tracking_ref".to_string());
            }
        }

        let text = generate(&contract).expect("改名字后仍应能生成");
        let block = text
            .split("export interface DeliveryTrackingView {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("应生成 DeliveryTrackingView");
        assert!(
            block.contains("tracking_ref: string;"),
            "生成物缺新字段：{block}"
        );
        assert!(!block.contains("tracking_id"), "生成物仍有旧字段：{block}");
    }

    #[test]
    fn a_dangling_reference_is_an_error_not_an_unknown_type() {
        let mut contract = repository_contract();
        contract
            .pointer_mut("/components/schemas")
            .and_then(Value::as_object_mut)
            .expect("应有 schemas")
            .remove("SourceRef");
        let err = generate(&contract).expect_err("引用不存在的组件时必须报错");
        assert!(err.contains("不存在的组件"), "错误说明要指出原因：{err}");
    }

    #[test]
    fn an_unimplemented_construct_is_an_error_not_any() {
        // 回落 `any` 会让「字段名写错也能编译」重新出现，所以宁可失败。
        let mut contract = repository_contract();
        let schema = contract
            .pointer_mut("/components/schemas/ArtifactRef")
            .expect("应有 ArtifactRef");
        schema.as_object_mut().expect("应是对象").insert(
            "additionalProperties".to_string(),
            serde_json::json!({ "type": "string" }),
        );
        let err = generate(&contract).expect_err("映射表形态必须报错");
        assert!(
            err.contains("additionalProperties"),
            "错误说明要指出构造：{err}"
        );
    }

    #[test]
    fn an_empty_enum_is_an_error_not_invalid_typescript() {
        let mut contract = repository_contract();
        contract
            .pointer_mut("/components/schemas/DeliveryStatus/enum")
            .expect("应有 enum")
            .as_array_mut()
            .expect("enum 应是数组")
            .clear();
        let err = generate(&contract).expect_err("空枚举必须报错");
        assert!(err.contains("没有取值"), "错误说明要指出原因：{err}");
    }

    #[test]
    fn generated_text_is_deterministic_and_lf_only() {
        let text = generate(&repository_contract()).expect("应能生成");
        assert_eq!(text, generate(&repository_contract()).expect("应能生成"));
        assert!(!text.contains('\r'), "生成物必须是 LF，否则逐字比较会假红");
        assert!(text.ends_with("}\n"), "末尾应恰好一个换行");
    }

    #[test]
    fn hand_written_contract_types_are_flagged_but_lookalikes_are_not() {
        let names = vec!["DeliveryStatus".to_string(), "TargetRef".to_string()];
        let source = r#"
export interface DeliveryStatus {
  code: string;
}
type TargetRef = { id: string };
// 下面两个名字相近但不是契约组件，不该被误报——误报多了守卫会被关掉。
interface DeliveryStatusView { code: string }
export type CloseAction = "detach" | "stop_host";
"#;
        let hits = declaration_hits(source, &names);
        assert_eq!(hits, vec![2, 5], "应只命中两处真实声明：{hits:?}");
    }
}
