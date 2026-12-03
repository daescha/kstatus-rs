// SPDX-License-Identifier: Apache-2.0
#![doc = include_str!("../README.md")]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

/// How long an unschedulable Pod counts as still being scheduled before it is reported as Failed.
pub const SCHEDULE_WINDOW: Duration = Duration::from_secs(15);

/// The reconcile status of a Kubernetes resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Status {
    InProgress,
    Failed,
    Current,
    Terminating,
    NotFound,
    Unknown,
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

/// A `Reconciling` or `Stalled` condition that explains a non-Current status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    #[serde(rename = "type")]
    pub type_: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// The computed status of a resource, with a message and the conditions behind it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub status: Status,
    pub message: String,
    pub conditions: Vec<Condition>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path} has an unexpected type")]
    FieldType { path: &'static str },
    #[error("status.conditions: {0}")]
    Conditions(#[from] serde_json::Error),
    #[error("kind is missing")]
    MissingKind,
    #[error("status is not an object")]
    StatusType,
    #[error("unknown phase {0}")]
    UnknownPhase(String),
}

#[derive(Deserialize)]
struct BasicCondition {
    #[serde(default, rename = "type", deserialize_with = "nullable")]
    type_: String,
    #[serde(default, deserialize_with = "nullable")]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    reason: String,
    #[serde(default, deserialize_with = "nullable")]
    message: String,
}

fn nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Option::<String>::deserialize(d).map(Option::unwrap_or_default)
}

/// Computes the status of a resource given as unstructured JSON, such as a serialized `kube::api::DynamicObject`.
///
/// The object must carry `kind`, and `apiVersion` for grouped kinds, because they select the built-in rules.
pub fn compute(obj: &Value) -> Result<Outcome, Error> {
    if kind(obj).is_empty() {
        return Err(Error::MissingKind);
    }
    if let Some(o) = check_generic(obj)? {
        return Ok(o);
    }
    let api_version = obj["apiVersion"].as_str().unwrap_or_default();
    let group = api_version.rsplit_once('/').map_or("", |(g, _)| g);
    let key = if group.is_empty() {
        kind(obj).to_string()
    } else {
        format!("{group}/{}", kind(obj))
    };
    let legacy: fn(&Value) -> Result<Outcome, Error> = match key.as_str() {
        "Service" => service,
        "Pod" => pod,
        "PersistentVolumeClaim" => pvc,
        "apps/StatefulSet" => statefulset,
        "apps/DaemonSet" | "extensions/DaemonSet" => daemonset,
        "apps/Deployment" | "extensions/Deployment" => deployment,
        "apps/ReplicaSet" | "extensions/ReplicaSet" => replicaset,
        "batch/Job" => job,
        "apiextensions.k8s.io/CustomResourceDefinition" => crd,
        "policy/PodDisruptionBudget" => {
            return Ok(current("AllowedDisruptions has been computed."));
        }
        "Secret" | "ConfigMap" | "batch/CronJob" => return Ok(current("Resource is always ready")),
        _ => return ready_condition(obj),
    };
    legacy(obj)
}

fn ready_condition(obj: &Value) -> Result<Outcome, Error> {
    for c in conditions(obj)? {
        if c.type_ == "Ready" {
            match c.status.as_str() {
                "True" => return Ok(current("Resource is Ready")),
                "False" | "Unknown" => return Ok(in_progress(&c.reason, &c.message)),
                _ => {}
            }
        }
    }
    Ok(current("Resource is current"))
}

fn check_generic(obj: &Value) -> Result<Option<Outcome>, Error> {
    match obj.pointer("/metadata/deletionTimestamp") {
        None => {}
        Some(Value::String(s)) if s.is_empty() => {}
        Some(Value::String(_)) => {
            return Ok(Some(outcome(
                Status::Terminating,
                "Resource scheduled for deletion",
                None,
            )));
        }
        Some(_) => {
            return Err(Error::FieldType {
                path: "metadata.deletionTimestamp",
            });
        }
    }
    if let Some(g) = int64(obj, "/metadata/generation", "metadata.generation")?
        && let Some(o) = int64(
            obj,
            "/status/observedGeneration",
            "status.observedGeneration",
        )?
        && g != o
    {
        let msg = format!(
            "{} generation is {g}, but latest observed generation is {o}",
            kind(obj)
        );
        return Ok(Some(in_progress("LatestGenerationNotObserved", &msg)));
    }
    for c in conditions(obj)? {
        if c.status == "True" && c.type_ == "Reconciling" {
            return Ok(Some(in_progress(&c.reason, &c.message)));
        }
        if c.status == "True" && c.type_ == "Stalled" {
            return Ok(Some(failed(&c.reason, &c.message)));
        }
    }
    Ok(None)
}

fn statefulset(obj: &Value) -> Result<Outcome, Error> {
    if str_field(obj, "/spec/updateStrategy/type", "") == "OnDelete" {
        return Ok(current("StatefulSet is using the ondelete update strategy"));
    }
    let spec = int(obj, "/spec/replicas", 1);
    let ready = int(obj, "/status/readyReplicas", 0);
    let current_n = int(obj, "/status/currentReplicas", 0);
    let updated = int(obj, "/status/updatedReplicas", 0);
    let replicas = int(obj, "/status/replicas", 0);
    let partition = int(obj, "/spec/updateStrategy/rollingUpdate/partition", -1);
    if spec > replicas {
        return Ok(in_progress(
            "LessReplicas",
            &format!("Replicas: {replicas}/{spec}"),
        ));
    }
    if spec > ready {
        return Ok(in_progress("LessReady", &format!("Ready: {ready}/{spec}")));
    }
    if replicas > spec {
        return Ok(in_progress(
            "ExtraPods",
            &format!("Pending termination: {}", replicas - spec),
        ));
    }
    if partition != -1 {
        if updated < spec - partition {
            return Ok(in_progress(
                "PartitionRollout",
                &format!("updated: {updated}/{}", spec - partition),
            ));
        }
        return Ok(current(&format!(
            "Partition rollout complete. updated: {updated}"
        )));
    }
    if spec > current_n {
        return Ok(in_progress(
            "LessCurrent",
            &format!("current: {current_n}/{spec}"),
        ));
    }
    if str_field(obj, "/status/currentRevision", "") != str_field(obj, "/status/updateRevision", "")
    {
        return Ok(in_progress(
            "RevisionMismatch",
            "Waiting for updated revision to match current",
        ));
    }
    Ok(current(&format!(
        "All replicas scheduled as expected. Replicas: {replicas}"
    )))
}

fn deployment(obj: &Value) -> Result<Outcome, Error> {
    let mut progressing =
        int(obj, "/spec/progressDeadlineSeconds", i32::MAX.into()) == i64::from(i32::MAX);
    let mut available = false;
    for c in conditions(obj)? {
        match c.type_.as_str() {
            "Progressing" if c.reason == "ProgressDeadlineExceeded" => {
                let mut o = failed(&c.reason, &c.message);
                o.message = "Progress deadline exceeded".into();
                return Ok(o);
            }
            "Progressing" if c.status == "True" && c.reason == "NewReplicaSetAvailable" => {
                progressing = true
            }
            "Available" if c.status == "True" => available = true,
            _ => {}
        }
    }
    let spec = int(obj, "/spec/replicas", 1);
    let replicas = int(obj, "/status/replicas", 0);
    let updated = int(obj, "/status/updatedReplicas", 0);
    let ready = int(obj, "/status/readyReplicas", 0);
    let avail = int(obj, "/status/availableReplicas", 0);
    if spec > replicas {
        return Ok(in_progress(
            "LessReplicas",
            &format!("Replicas: {replicas}/{spec}"),
        ));
    }
    if spec > updated {
        return Ok(in_progress(
            "LessUpdated",
            &format!("Updated: {updated}/{spec}"),
        ));
    }
    if replicas > spec {
        return Ok(in_progress(
            "ExtraPods",
            &format!("Pending termination: {}", replicas - spec),
        ));
    }
    if updated > avail {
        return Ok(in_progress(
            "LessAvailable",
            &format!("Available: {avail}/{updated}"),
        ));
    }
    if spec > ready {
        return Ok(in_progress("LessReady", &format!("Ready: {ready}/{spec}")));
    }
    if !progressing {
        return Ok(in_progress(
            "ReplicaSetNotAvailable",
            "ReplicaSet not Available",
        ));
    }
    if !available {
        return Ok(in_progress(
            "DeploymentNotAvailable",
            "Deployment not Available",
        ));
    }
    Ok(current(&format!(
        "Deployment is available. Replicas: {replicas}"
    )))
}

fn replicaset(obj: &Value) -> Result<Outcome, Error> {
    if conditions(obj)?
        .iter()
        .any(|c| c.type_ == "ReplicaFailure" && c.status == "True")
    {
        return Ok(in_progress(
            "ReplicaFailure",
            "Replica Failure condition. Check Pods",
        ));
    }
    let spec = int(obj, "/spec/replicas", 1);
    let replicas = int(obj, "/status/replicas", 0);
    let ready = int(obj, "/status/readyReplicas", 0);
    let avail = int(obj, "/status/availableReplicas", 0);
    let labelled = int(obj, "/status/fullyLabeledReplicas", 0);
    if spec > labelled {
        return Ok(in_progress(
            "LessLabelled",
            &format!("Labelled: {labelled}/{spec}"),
        ));
    }
    if spec > avail {
        return Ok(in_progress(
            "LessAvailable",
            &format!("Available: {avail}/{spec}"),
        ));
    }
    if spec > ready {
        return Ok(in_progress("LessReady", &format!("Ready: {ready}/{spec}")));
    }
    if replicas > spec {
        return Ok(in_progress(
            "ExtraPods",
            &format!("Pending termination: {}", replicas - spec),
        ));
    }
    Ok(current(&format!(
        "ReplicaSet is available. Replicas: {replicas}"
    )))
}

fn daemonset(obj: &Value) -> Result<Outcome, Error> {
    for (ptr, path, reason) in [
        (
            "/metadata/generation",
            "metadata.generation",
            "NoGeneration",
        ),
        (
            "/status/observedGeneration",
            "status.observedGeneration",
            "NoObservedGeneration",
        ),
    ] {
        if int64(obj, ptr, path)?.is_none() {
            return Ok(in_progress(
                reason,
                &format!("{} {path} not found", kind(obj)),
            ));
        }
    }
    let desired = int(obj, "/status/desiredNumberScheduled", -1);
    let current_n = int(obj, "/status/currentNumberScheduled", 0);
    let updated = int(obj, "/status/updatedNumberScheduled", 0);
    let avail = int(obj, "/status/numberAvailable", 0);
    let ready = int(obj, "/status/numberReady", 0);
    if desired == -1 {
        return Ok(in_progress(
            "NoDesiredNumber",
            "Missing .status.desiredNumberScheduled",
        ));
    }
    if desired > current_n {
        return Ok(in_progress(
            "LessCurrent",
            &format!("Current: {current_n}/{desired}"),
        ));
    }
    if desired > updated {
        return Ok(in_progress(
            "LessUpdated",
            &format!("Updated: {updated}/{desired}"),
        ));
    }
    if desired > avail {
        return Ok(in_progress(
            "LessAvailable",
            &format!("Available: {avail}/{desired}"),
        ));
    }
    if desired > ready {
        return Ok(in_progress(
            "LessReady",
            &format!("Ready: {ready}/{desired}"),
        ));
    }
    Ok(current(&format!(
        "All replicas scheduled as expected. Replicas: {desired}"
    )))
}

fn pvc(obj: &Value) -> Result<Outcome, Error> {
    let phase = str_field(obj, "/status/phase", "unknown");
    if phase != "Bound" {
        return Ok(in_progress(
            "NotBound",
            &format!("PVC is not Bound. phase: {phase}"),
        ));
    }
    Ok(current("PVC is Bound"))
}

fn pod(obj: &Value) -> Result<Outcome, Error> {
    let conds = conditions(obj)?;
    match str_field(obj, "/status/phase", "") {
        "Succeeded" => Ok(current("Pod has completed successfully")),
        "Failed" => Ok(current("Pod has completed, but not successfully")),
        "Running" => {
            if conds
                .iter()
                .any(|c| c.type_ == "Ready" && c.status == "True")
            {
                return Ok(current("Pod is Ready"));
            }
            let looping: Vec<&str> = obj
                .pointer("/status/containerStatuses")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|cs| {
                    cs.pointer("/state/waiting/reason").and_then(Value::as_str)
                        == Some("CrashLoopBackOff")
                })
                .filter_map(|cs| cs["name"].as_str())
                .collect();
            if !looping.is_empty() {
                let msg = format!("Containers in CrashLoop state: {}", looping.join(","));
                return Ok(failed("ContainerCrashLooping", &msg));
            }
            Ok(in_progress(
                "PodRunningNotReady",
                "Pod is running but is not Ready",
            ))
        }
        "Pending" => {
            if !conds.iter().any(|c| {
                c.type_ == "PodScheduled" && c.status == "False" && c.reason == "Unschedulable"
            }) {
                return Ok(in_progress("PodPending", "Pod is in the Pending phase"));
            }
            let created = obj
                .pointer("/metadata/creationTimestamp")
                .and_then(Value::as_str);
            let age = created
                .and_then(|s| s.parse::<jiff::Timestamp>().ok())
                .map(|t| jiff::Timestamp::now().duration_since(t));
            if age.is_some_and(|a| a.as_secs_f64() < SCHEDULE_WINDOW.as_secs_f64()) {
                return Ok(in_progress("PodNotScheduled", "Pod has not been scheduled"));
            }
            Ok(failed("PodUnschedulable", "Pod could not be scheduled"))
        }
        "" => Ok(in_progress("PodNotObserved", "Pod phase not available")),
        phase => Err(Error::UnknownPhase(phase.into())),
    }
}

fn job(obj: &Value) -> Result<Outcome, Error> {
    let parallelism = int(obj, "/spec/parallelism", 1);
    let completions = int(obj, "/spec/completions", parallelism);
    let succeeded = int(obj, "/status/succeeded", 0);
    let active = int(obj, "/status/active", 0);
    let failed_n = int(obj, "/status/failed", 0);
    for c in conditions(obj)? {
        match (c.type_.as_str(), c.status.as_str()) {
            ("Complete", "True") => {
                return Ok(current(&format!(
                    "Job Completed. succeeded: {succeeded}/{completions}"
                )));
            }
            ("Failed", "True") => {
                return Ok(failed(
                    "JobFailed",
                    &format!("Job Failed. failed: {failed_n}/{completions}"),
                ));
            }
            _ => {}
        }
    }
    if str_field(obj, "/status/startTime", "").is_empty() {
        return Ok(in_progress("JobNotStarted", "Job not started"));
    }
    Ok(current(&format!(
        "Job in progress. success:{succeeded}, active: {active}, failed: {failed_n}"
    )))
}

fn service(obj: &Value) -> Result<Outcome, Error> {
    if str_field(obj, "/spec/type", "ClusterIP") == "LoadBalancer"
        && str_field(obj, "/spec/clusterIP", "").is_empty()
    {
        return Ok(in_progress(
            "NoIPAssigned",
            "ClusterIP not set. Service type: LoadBalancer",
        ));
    }
    Ok(current("Service is ready"))
}

fn crd(obj: &Value) -> Result<Outcome, Error> {
    for c in conditions(obj)? {
        match (c.type_.as_str(), c.status.as_str()) {
            ("NamesAccepted", "False") => return Ok(failed(&c.reason, &c.message)),
            ("Established", "False") if c.reason != "Installing" => {
                return Ok(failed(&c.reason, &c.message));
            }
            ("Established", "True") => return Ok(current("CRD is established")),
            _ => {}
        }
    }
    Ok(in_progress("Installing", "Install in progress"))
}

fn conditions(obj: &Value) -> Result<Vec<BasicCondition>, Error> {
    if !matches!(
        obj.get("status"),
        None | Some(Value::Null | Value::Object(_))
    ) {
        return Err(Error::StatusType);
    }
    match obj.pointer("/status/conditions") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(v) => Ok(Vec::deserialize(v)?),
    }
}

fn int64(obj: &Value, ptr: &str, path: &'static str) -> Result<Option<i64>, Error> {
    match obj.pointer(ptr) {
        None => Ok(None),
        Some(v) => v.as_i64().map(Some).ok_or(Error::FieldType { path }),
    }
}

fn int(obj: &Value, ptr: &str, default: i64) -> i64 {
    let v = obj
        .pointer(ptr)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok());
    v.map_or(default, i64::from)
}

fn str_field<'a>(obj: &'a Value, ptr: &str, default: &'a str) -> &'a str {
    obj.pointer(ptr).and_then(Value::as_str).unwrap_or(default)
}

fn kind(obj: &Value) -> &str {
    obj["kind"].as_str().unwrap_or_default()
}

fn outcome(status: Status, message: &str, condition: Option<(&str, &str)>) -> Outcome {
    let conditions = condition
        .map(|(type_, reason)| Condition {
            type_: type_.into(),
            status: "True".into(),
            reason: reason.into(),
            message: message.into(),
        })
        .into_iter()
        .collect();
    Outcome {
        status,
        message: message.into(),
        conditions,
    }
}

fn current(message: &str) -> Outcome {
    outcome(Status::Current, message, None)
}

fn in_progress(reason: &str, message: &str) -> Outcome {
    outcome(Status::InProgress, message, Some(("Reconciling", reason)))
}

fn failed(reason: &str, message: &str) -> Outcome {
    outcome(Status::Failed, message, Some(("Stalled", reason)))
}
