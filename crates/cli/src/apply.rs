//! `vdb apply -f`: đưa các instance về đúng trạng thái khai báo trong file. Không bao giờ xoá gì.
use crate::{Api, s, t};
use anyhow::{Context, Result, bail};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec { instances: Vec<Instance> }

/// Trường bỏ trống giữ nguyên giá trị hiện có.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Instance {
    name: String,
    engine: String,
    plan: String,
    region: String,
    version: Option<String>,
    nodes: Option<i32>,
    cycle: Option<i32>,
    allow: Option<Vec<String>>,
    params: Option<BTreeMap<String, Value>>,
    tags: Option<Vec<String>>,
    backup: Option<Backup>,
    pitr: Option<bool>,
    protect: Option<bool>,
    databases: Option<Vec<String>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup { enabled: Option<bool>, hour: Option<i32>, keep_days: Option<i32> }

/// Một lời gọi API cần làm, kèm lời mô tả cho người đọc.
struct Step { text: String, method: Method, path: String, body: Value }

/// Dạng máy chủ lưu lại, để so sánh không báo khác nhau vì cách viết.
fn cidrs(v: &[String]) -> BTreeSet<String> {
    v.iter().map(|c| c.trim()).map(|c| if c.contains('/') { c.into() } else { format!("{c}/{}", if c.contains(':') { 128 } else { 32 }) }).collect()
}
fn tags(v: &[String]) -> BTreeSet<String> {
    v.iter().map(|x| x.trim().to_lowercase()).filter(|x| !x.is_empty()).collect()
}
fn set(v: &Value) -> BTreeSet<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(Into::into).collect()
}
fn join(v: &BTreeSet<String>) -> String {
    if v.is_empty() { "trống".into() } else { v.iter().cloned().collect::<Vec<_>>().join(", ") }
}
fn params(p: &BTreeMap<String, Value>) -> Value {
    p.iter().map(|(k, v)| (k.clone(), json!(match v { Value::Bool(b) => (if *b { "on" } else { "off" }).into(), v => t(v) }))).collect::<serde_json::Map<_, _>>().into()
}

/// Những bước đưa instance `d` (kết quả của GET /instances/{id}) về đúng khai báo.
fn diff(w: &Instance, d: &Value) -> Result<Vec<Step>> {
    let i = &d["instance"];
    let base = format!("/instances/{}", s(i, "id"));
    for (k, have, want) in [("engine", s(i, "engine"), &w.engine), ("vùng", s(i, "region_id"), &w.region)] {
        if have != want { bail!("{}: không đổi được {k} từ {have} sang {want}", w.name); }
    }
    let mut out = vec![];
    let mut put = |text: String, path: &str, body: Value| out.push(Step { text, method: Method::PUT, path: format!("{base}/{path}"), body });
    if s(i, "plan_id") != w.plan { put(format!("gói {} → {}", s(i, "plan_id"), w.plan), "plan", json!({"plan_id": w.plan})); }
    if let Some(n) = w.nodes.filter(|n| i["node_count"] != *n) { put(format!("số node {} → {n}", i["node_count"]), "nodes", json!({"node_count": n})); }
    if let Some(v) = w.version.as_ref().filter(|v| s(i, "version") != **v) { put(format!("phiên bản {} → {v}", s(i, "version")), "version", json!({"version": v})); }
    if let Some(p) = w.params.as_ref().map(params).filter(|p| *p != i["params"]) { put(format!("tham số {} → {p}", i["params"]), "params", p); }
    if let Some(p) = w.pitr.filter(|p| i["pitr_enabled"] != *p) { put(format!("khôi phục về thời điểm: {}", if p { "bật" } else { "tắt" }), "pitr", json!({"enabled": p})); }

    let (mut patch, mut text) = (serde_json::Map::new(), vec![]);
    let mut field = |k: &str, label: &str, want: Option<Value>| if let Some(v) = want.filter(|v| i[k] != *v) {
        text.push(format!("{label} {} → {v}", i[k]));
        patch.insert(k.into(), v);
    };
    let b = w.backup.as_ref();
    field("backup_enabled", "sao lưu", b.and_then(|b| b.enabled).map(Into::into));
    field("backup_hour", "giờ sao lưu (UTC)", b.and_then(|b| b.hour).map(Into::into));
    field("backup_retention_days", "số ngày giữ sao lưu", b.and_then(|b| b.keep_days).map(Into::into));
    field("cycle_months", "chu kỳ thanh toán", w.cycle.map(Into::into));
    field("deletion_protection", "chống xoá", w.protect.map(Into::into));
    for (k, label, want) in [("allowed_cidrs", "IP được phép", w.allow.as_deref().map(cidrs)), ("tags", "nhãn", w.tags.as_deref().map(tags))] {
        let have = set(&i[k]);
        if let Some(v) = want.filter(|v| *v != have) {
            text.push(format!("{label} {} → {}", join(&have), join(&v)));
            patch.insert(k.into(), json!(v));
        }
    }
    if !patch.is_empty() { out.push(Step { text: text.join("; "), method: Method::PATCH, path: base.clone(), body: patch.into() }); }
    let have = set(&d["databases"]);
    for n in w.databases.iter().flatten().filter(|n| !have.contains(*n)) {
        out.push(Step { text: format!("tạo database {n}"), method: Method::POST, path: format!("{base}/databases"), body: json!({"name": n}) });
    }
    Ok(out)
}

fn run(a: &Api, id: &str, name: &str, steps: Vec<Step>) -> Result<()> {
    for x in steps {
        eprintln!("{name}: {}", x.text);
        a.call(x.method, &x.path, Some(x.body)).with_context(|| format!("{name}: {}", x.text))?;
        let d = a.wait(id)?;
        if s(&d["operation"], "status") == "failed" { bail!("{name}: {}", s(&d["operation"], "error")); }
    }
    Ok(())
}

pub fn apply(a: &Api, text: &str, dry: bool) -> Result<()> {
    let spec: Spec = serde_yaml_ng::from_str(text).context("file khai báo không hợp lệ")?;
    let mut names = BTreeSet::new();
    if let Some(i) = spec.instances.iter().find(|i| !names.insert(&i.name)) { bail!("tên {} xuất hiện hai lần", i.name); }
    let list = a.get(&format!("/projects/{}/instances", a.project))?;
    // Tính hết trước khi sửa, để lỗi khai báo ở cuối file không để lại thay đổi dở dang.
    let mut plan = vec![];
    for w in &spec.instances {
        let found: Vec<&Value> = list.as_array().into_iter().flatten().filter(|i| s(i, "name") == w.name).collect();
        plan.push((w, match found[..] {
            [] => None,
            [i] => {
                let d = a.get(&format!("/instances/{}", s(i, "id")))?;
                let steps = diff(w, &d)?;
                Some((s(i, "id").to_string(), steps))
            }
            _ => bail!("có nhiều instance tên {}, hãy đổi tên cho khác nhau", w.name),
        }));
    }
    let mut changed = false;
    for (w, p) in plan {
        match p {
            None => {
                changed = true;
                println!("+ {}: tạo {} gói {}, {} node, vùng {}", w.name, w.engine, w.plan, w.nodes.unwrap_or(1), w.region);
                if dry { continue; }
                let r = a.post(&format!("/projects/{}/instances", a.project), json!({"name": w.name, "engine": w.engine, "plan_id": w.plan, "region_id": w.region, "version": w.version, "node_count": w.nodes.unwrap_or(1),
                    "cycle_months": w.cycle.unwrap_or(1), "allowed_cidrs": w.allow.clone().unwrap_or_default(), "params": w.params.as_ref().map(params).unwrap_or(json!({})), "tags": w.tags.clone().unwrap_or_default(),
                    "backup_enabled": w.backup.as_ref().and_then(|b| b.enabled).unwrap_or(true)}))?;
                let id = s(&r, "id").to_string();
                let d = a.wait(&id)?;
                if s(&d["instance"], "state") == "awaiting_payment" {
                    eprintln!("{}: chạy lại lệnh này sau khi thanh toán để áp dụng phần còn lại.", w.name);
                    continue;
                }
                run(a, &id, &w.name, diff(w, &d)?)?;
            }
            Some((_, steps)) if steps.is_empty() => {}
            Some((id, steps)) => {
                changed = true;
                for x in &steps { println!("~ {}: {}", w.name, x.text); }
                if !dry { run(a, &id, &w.name, steps)?; }
            }
        }
    }
    if !changed { println!("Không có gì thay đổi."); } else if dry { println!("Mới xem trước, chưa thay đổi gì."); } else { println!("Đã áp dụng."); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn have() -> Value {
        json!({"instance": {"id": "i", "engine": "postgresql", "region_id": "HCM-01", "plan_id": "p1", "version": "17", "node_count": 1, "params": {"autovacuum": "on"}, "allowed_cidrs": ["10.0.0.1/32"],
            "tags": ["env:prod"], "pitr_enabled": false, "backup_enabled": true, "backup_hour": 19, "backup_retention_days": 7, "cycle_months": 1, "deletion_protection": false}, "databases": ["defaultdb"]})
    }
    fn want(extra: &str) -> Instance {
        serde_yaml_ng::from_str(&format!("name: a\nengine: postgresql\nregion: HCM-01\n{extra}")).unwrap()
    }
    #[test]
    fn unchanged_when_only_spelling_differs() {
        let w = want("plan: p1\nversion: '17'\nnodes: 1\nallow: [10.0.0.1]\ntags: [Env:Prod]\nparams: {autovacuum: true}\npitr: false\nbackup: {enabled: true}\ndatabases: [defaultdb]");
        assert!(diff(&w, &have()).unwrap().is_empty());
        assert!(diff(&want("plan: p1"), &have()).unwrap().is_empty());
    }
    #[test]
    fn changes() {
        let w = want("plan: p2\npitr: true\ntags: []\nbackup: {keep_days: 30}\ndatabases: [shop]");
        let d = diff(&w, &have()).unwrap();
        assert_eq!(d.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), ["/instances/i/plan", "/instances/i/pitr", "/instances/i", "/instances/i/databases"]);
        assert_eq!(d[2].body, json!({"backup_retention_days": 30, "tags": []}));
        let mut h = have();
        h["instance"]["region_id"] = json!("HN-01");
        assert!(diff(&w, &h).is_err());
    }
}
