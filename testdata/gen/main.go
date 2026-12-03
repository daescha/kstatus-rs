// SPDX-License-Identifier: Apache-2.0

// Command gen records fluxcd/cli-utils kstatus results for each case as golden JSON.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/fluxcd/cli-utils/pkg/kstatus/status"
	"k8s.io/apimachinery/pkg/apis/meta/v1/unstructured"
	"sigs.k8s.io/yaml"
)

func main() {
	files, _ := filepath.Glob(filepath.Join(os.Args[1], "*.yaml"))
	for _, f := range files {
		raw, _ := os.ReadFile(f)
		j, err := yaml.YAMLToJSON(raw)
		if err != nil {
			panic(fmt.Errorf("%s: %w", f, err))
		}
		u, _, err := unstructured.UnstructuredJSONScheme.Decode(j, nil, nil)
		if err != nil {
			panic(fmt.Errorf("%s: %w", f, err))
		}
		out := map[string]any{"input": json.RawMessage(j)}
		if res, err := status.Compute(u.(*unstructured.Unstructured)); err != nil {
			out["error"] = err.Error()
		} else {
			out["expected"] = res
		}
		b, _ := json.MarshalIndent(out, "", "  ")
		os.WriteFile(strings.TrimSuffix(f, ".yaml")+".json", append(b, '\n'), 0o644)
		fmt.Println(f)
	}
}
