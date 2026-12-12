package daemon

import (
	"context"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

func TestACPPermissionApprovalAndCancellation(t *testing.T) {
	for _, tc := range []struct {
		name   string
		cancel bool
		reply  string
		want   bool
	}{
		{name: "approve once", reply: "1", want: true},
		{name: "deny", reply: "2"},
		{name: "free text cannot approve", reply: "Permitir una vez (otra)"},
		{name: "cancel", cancel: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			d := &Daemon{Questions: ask.New()}
			published := make(chan ask.Question, 2)
			d.Questions.OnChange = func(q ask.Question) { published <- q }
			ctx, cancel := context.WithTimeout(context.Background(), time.Second)
			defer cancel()
			approve := d.approveACP(workflow.Delegation{Session: "parent", Dir: t.TempDir()}, "tests")
			result := make(chan bool, 1)
			go func() { result <- approve(ctx, "go test ./...") }()
			var q ask.Question
			select {
			case q = <-published:
			case <-ctx.Done():
				t.Fatal("permission question was not published")
			}
			if !q.Pending() || q.Role != "tests" || q.Session != "parent" || q.Recommended != 1 {
				t.Fatalf("unexpected permission question: %+v", q)
			}
			if tc.cancel {
				cancel()
			} else if _, err := d.Questions.Answer(q.ID, tc.reply); err != nil {
				t.Fatal(err)
			}
			select {
			case got := <-result:
				if got != tc.want || len(d.Questions.Pending()) != 0 {
					t.Fatalf("approval %v, pending %v", got, d.Questions.Pending())
				}
			case <-time.After(time.Second):
				t.Fatal("permission handler did not finish")
			}
		})
	}
}
