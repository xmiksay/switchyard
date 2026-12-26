#!/usr/bin/env bash
# The k8s Job runner against a real cluster (roadmap Fáze 9, Rozhodnutí 9: manual, not in CI):
# a `kind` cluster `sy-test`, the static runner image loaded into it, the example manifests
# (namespaces with Pod Security `restricted`, RBAC, NetworkPolicy) applied, and the ignored
# `k8s_kind` tests run against it with the server's ServiceAccount token. The test server listens
# on the docker network's gateway; pods reach it as `http://switchyard.switchyard.svc:18080`
# (a Service without a selector pointing at the gateway — the in-cluster http opt-in).
#
# Needs kind, kubectl, docker and TEST_DATABASE_URL. `KEEP=1` keeps the cluster afterwards.
set -euo pipefail

CLUSTER=sy-test
PORT=18080
NS_JOBS=switchyard-jobs
cd "$(dirname "$0")/../.."

for tool in kind kubectl docker; do
  command -v "$tool" >/dev/null || { echo "make test-kind needs $tool" >&2; exit 1; }
done
test -n "${TEST_DATABASE_URL:-}" || { echo "TEST_DATABASE_URL is required" >&2; exit 1; }

if ! kind get clusters | grep -qx "$CLUSTER"; then
  kind create cluster --name "$CLUSTER" --wait 120s
fi
WORK=""
cleanup() {
  [ -n "$WORK" ] && rm -rf "$WORK"
  [ "${KEEP:-}" = 1 ] || kind delete cluster --name "$CLUSTER"
}
trap cleanup EXIT
CTX="kind-$CLUSTER"

make image-runner
kind load docker-image switchyard-runner:dev --name "$CLUSTER"
docker pull busybox:1.36 >/dev/null
kind load docker-image busybox:1.36 --name "$CLUSTER"

kubectl --context "$CTX" apply -f examples/k8s/namespace.yaml -f examples/k8s/rbac.yaml \
  -f examples/k8s/networkpolicy.yaml

GATEWAY=$(docker network inspect kind -f '{{range .IPAM.Config}}{{if .Gateway}}{{.Gateway}} {{end}}{{end}}' \
  | tr ' ' '\n' | grep -E '^[0-9.]+$' | head -n1)
kubectl --context "$CTX" apply -f - <<YAML
apiVersion: v1
kind: Service
metadata: {name: switchyard, namespace: switchyard}
spec:
  ports: [{port: $PORT, targetPort: $PORT}]
---
apiVersion: v1
kind: Endpoints
metadata: {name: switchyard, namespace: switchyard}
subsets:
  - addresses: [{ip: "$GATEWAY"}]
    ports: [{port: $PORT}]
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: {name: switchyard-test-server, namespace: $NS_JOBS}
spec:
  podSelector: {matchLabels: {app.kubernetes.io/managed-by: switchyard}}
  policyTypes: ["Egress"]
  egress:
    - to: [{ipBlock: {cidr: "$GATEWAY/32"}}]
      ports: [{protocol: TCP, port: $PORT}]
YAML

WORK=$(mktemp -d "${CARGO_TARGET_DIR:-target}/kind.XXXXXX")
kubectl --context "$CTX" -n switchyard create token switchyard --duration=2h > "$WORK/token"
kubectl --context "$CTX" config view --raw --minify \
  -o jsonpath='{.clusters[0].cluster.certificate-authority-data}' | base64 -d > "$WORK/ca.crt"

export SY_K8S_API_URL
SY_K8S_API_URL=$(kubectl --context "$CTX" config view --minify -o jsonpath='{.clusters[0].cluster.server}')
export SY_K8S_TOKEN_FILE="$WORK/token" SY_K8S_CA_FILE="$WORK/ca.crt"
export SY_K8S_NAMESPACE=$NS_JOBS SY_K8S_RUNNER_IMAGE=switchyard-runner:dev
export SY_KIND_BIND="$GATEWAY:$PORT" SY_K8S_SERVER_URL="http://switchyard.switchyard.svc:$PORT"
SKIP_UI_BUILD=1 cargo test --test it -- k8s_kind:: --ignored --test-threads=1

# Nothing may be left behind within 60 s: no Job, no Secret (the garbage collector deletes a
# Secret after its owning Job).
for _ in $(seq 30); do
  left=$(kubectl --context "$CTX" -n "$NS_JOBS" get jobs,secrets \
    -l app.kubernetes.io/managed-by=switchyard -o name)
  [ -z "$left" ] && break
  sleep 2
done
if [ -n "$left" ]; then
  echo "left behind:" >&2; echo "$left" >&2; exit 1
fi
echo "kind test passed"
