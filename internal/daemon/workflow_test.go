package daemon

import (
	"io"
	"log/slog"
	"testing"

	"github.com/tomasweigenast/better-code/internal/ipc"
)

func TestWorkflowOpErrors(t *testing.T) {
	d := New(slog.New(slog.NewTextHandler(io.Discard, nil)))
	if r := d.workflowOp(ipc.Request{Action: "start", ID: "nope"}); r.OK || r.Error == "" {
		t.Fatalf("start on unknown session: %+v", r)
	}
	if r := d.workflowOp(ipc.Request{Action: "approve", ID: "nope"}); r.OK {
		t.Fatalf("approve without armed workflow: %+v", r)
	}
	if r := d.workflowOp(ipc.Request{Action: "status", ID: "nope"}); !r.OK || r.Message == "" {
		t.Fatalf("status: %+v", r)
	}
	if r := d.workflowOp(ipc.Request{Action: "bogus"}); r.OK {
		t.Fatal("unknown action must fail")
	}
}
