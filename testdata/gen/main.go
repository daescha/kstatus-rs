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
	if len(os.Args) != 2 {
		fmt.Fprintln(os.Stderr, "usage: gen <cases-dir>")
		os.Exit(2)
	}
	files, err := filepath.Glob(filepath.Join(os.Args[1], "*.yaml"))
	if err == nil && len(files) == 0 {
		err = fmt.Errorf("no cases in %s", os.Args[1])
	}
	check("glob", err)
	for _, f := range files {
		raw, err := os.ReadFile(f)
		check(f, err)
		j, err := yaml.YAMLToJSON(raw)
		check(f, err)
		u, _, err := unstructured.UnstructuredJSONScheme.Decode(j, nil, nil)
		check(f, err)
		out := map[string]any{"input": json.RawMessage(j)}
		if res, err := status.Compute(u.(*unstructured.Unstructured)); err != nil {
			out["error"] = err.Error()
		} else {
			out["expected"] = res
		}
		b, err := json.MarshalIndent(out, "", "  ")
		check(f, err)
		check(f, os.WriteFile(strings.TrimSuffix(f, ".yaml")+".json", append(b, '\n'), 0o644))
		fmt.Println(f)
	}
}

func check(what string, err error) {
	if err != nil {
		fmt.Fprintf(os.Stderr, "%s: %v\n", what, err)
		os.Exit(1)
	}
}
