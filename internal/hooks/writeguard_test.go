package hooks

import (
	"encoding/json"
	"testing"
)

func TestWriteGuard(t *testing.T) {
	home := "/h/.better-code"
	cases := map[string]bool{
		"/h/.better-code/projects/x/plans/m1/src/plan.yml": true,
		"/repo/.plan/m10/plan.yml":                         true,
		"plan.yaml":                                        true,
		"/repo/.plan/m10/M10.2-report.md":                  false,
		".plan/QUESTIONS.md":                               false,
		"/repo/main.go":                                    false,
		"/h/.better-codex/a":                               false,
	}
	for f, deny := range cases {
		p, _ := json.Marshal(map[string]any{"tool_name": "Write", "cwd": "/repo", "tool_input": map[string]any{"file_path": f}})
		if got := WriteGuard(p, home) != ""; got != deny {
			t.Errorf("%s: deny=%v, want %v", f, got, deny)
		}
	}
}
