use serde_json::{Value, json};
use std::fs;

#[test]
fn matches_go_kstatus() {
    let mut failures = Vec::new();
    let mut paths: Vec<_> = fs::read_dir("testdata/cases")
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.retain(|p| p.extension().is_some_and(|e| e == "json"));
    paths.sort();
    assert!(!paths.is_empty());
    for path in &paths {
        let case: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let got = match kstatus::compute(&case["input"]) {
            Ok(o) => json!({"Status": o.status, "Message": o.message, "Conditions": o.conditions}),
            Err(_) => json!("error"),
        };
        let want = case
            .get("expected")
            .cloned()
            .unwrap_or_else(|| json!("error"));
        if got != want {
            failures.push(format!("{}:\n  want {want}\n  got  {got}", path.display()));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        paths.len(),
        failures.join("\n")
    );
}

#[test]
fn pod_unschedulable_within_window_is_in_progress() {
    let now = jiff::Timestamp::now().to_string();
    let pod = json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "p", "creationTimestamp": now},
        "status": {"phase": "Pending", "conditions": [{"type": "PodScheduled", "status": "False", "reason": "Unschedulable"}]}});
    let o = kstatus::compute(&pod).unwrap();
    assert_eq!(o.status, kstatus::Status::InProgress);
    assert_eq!(o.conditions[0].reason, "PodNotScheduled");
}

#[test]
fn malformed_generation_is_an_error() {
    let obj = json!({"apiVersion": "v1", "kind": "ConfigMap", "metadata": {"generation": "1"}});
    assert!(kstatus::compute(&obj).is_err());
}

#[test]
fn missing_kind_is_an_error() {
    let obj = json!({"metadata": {"name": "web"}, "spec": {"replicas": 3}, "status": {"readyReplicas": 0}});
    assert!(matches!(
        kstatus::compute(&obj),
        Err(kstatus::Error::MissingKind)
    ));
}

#[test]
fn extreme_counts_do_not_overflow() {
    let sts = json!({"apiVersion": "apps/v1", "kind": "StatefulSet", "metadata": {"name": "s"},
        "spec": {"replicas": 1, "updateStrategy": {"rollingUpdate": {"partition": i64::MIN}}},
        "status": {"replicas": i64::MAX, "readyReplicas": 1}});
    kstatus::compute(&sts).unwrap();
}
