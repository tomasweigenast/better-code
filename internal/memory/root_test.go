package memory

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// The dashboard lists projects that have memory but no session through the
// root files, so a first save must write one.
func TestRootFileWrittenOnFirstSaveAndProposal(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	if _, err := ts.svc.Save(ctx, ts.pa, draft("Primera", "x"), ""); err != nil {
		t.Fatal(err)
	}
	b, err := os.ReadFile(filepath.Join(ts.pa.Dir(ts.home), "root"))
	if err != nil || strings.TrimSpace(string(b)) != ts.pa.Root {
		t.Fatalf("root file after save: %v %q", err, b)
	}
	if _, _, err := ts.svc.Propose(ctx, ts.pb, draft("Propuesta", "y")); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(ts.pb.Dir(ts.home), "root")); err != nil {
		t.Fatalf("root file after proposal: %v", err)
	}
	roots := ProjectRoots(ts.home)
	if roots[ts.pa.Root] != ts.pa.Key || roots[ts.pb.Root] != ts.pb.Key {
		t.Fatalf("ProjectRoots = %v", roots)
	}
	if got := ts.svc.PendingByRoot(); got[ts.pb.Root] != 1 {
		t.Fatalf("PendingByRoot = %v", got)
	}
}
