# kstatus

Computes the reconcile status of any Kubernetes resource: `Current`, `InProgress`, `Failed` or `Terminating`.
It is a Rust port of [kstatus](https://github.com/fluxcd/cli-utils/tree/main/pkg/kstatus/status) from `fluxcd/cli-utils`.

- Built-in rules cover Deployment, StatefulSet, DaemonSet, ReplicaSet, Pod, PVC, Service, Job, CronJob, PDB and CRD.
- Every other resource follows the kstatus conventions: `observedGeneration`, then the `Reconciling`, `Stalled` and `Ready` conditions.
- Status, message and conditions match the Go library on its test fixtures and extra edge cases, checked by `tests/golden.rs`.
- Malformed input returns an error where Go does. An object without `kind` also returns an error, because Go would report it Current.

```rust
let deployment = serde_json::json!({
    "apiVersion": "apps/v1", "kind": "Deployment",
    "metadata": {"name": "web", "generation": 1},
    "spec": {"replicas": 1},
    "status": {"observedGeneration": 1, "replicas": 1, "updatedReplicas": 1, "readyReplicas": 1, "availableReplicas": 1,
        "conditions": [{"type": "Available", "status": "True"},
                       {"type": "Progressing", "status": "True", "reason": "NewReplicaSetAvailable"}]}
});
let outcome = kstatus::compute(&deployment)?;
assert_eq!(outcome.status, kstatus::Status::Current);
# Ok::<(), kstatus::Error>(())
```

With [kube](https://crates.io/crates/kube), pass `serde_json::to_value(&object)?` for a typed or `DynamicObject` resource.

## Golden data

`testdata/gen` runs the Go library on each `testdata/cases/*.yaml` and writes the expected result next to it:

```sh
cd testdata/gen && GOWORK=off go run . ../cases
```

## License

Apache-2.0, like the Go code it ports. See `LICENSE` and `NOTICE`.
