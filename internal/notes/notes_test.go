package notes

import (
	"strings"
	"testing"
)

func TestStore(t *testing.T) {
	dir := t.TempDir()
	s := &Store{Dir: dir}
	sc := ScopeFor("m1", "")
	if _, err := s.Add(Note{Scope: sc, Kind: "bogus", Title: "x"}); err == nil {
		t.Fatal("bad kind accepted")
	}
	a, err := s.Add(Note{Scope: sc, Stage: "S1", Role: "review", Kind: KindRisk, Title: "nil deref a.go:3", Body: "long"})
	if err != nil || a.ID != "n1" {
		t.Fatalf("add: %v %v", a, err)
	}
	if _, err := s.Add(Note{Scope: sc, Stage: "S1", Kind: KindHandoff, To: "S2", Title: "API in api.go"}); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Add(Note{Scope: sc, Stage: "S1", Role: "review", Kind: KindResult, Verdict: VerdictFail, Title: "1 risk"}); err != nil {
		t.Fatal(err)
	}
	// reload from disk
	s2 := &Store{Dir: dir}
	if got := s2.List(sc, Filter{For: "S3", Kind: KindHandoff}); len(got) != 0 {
		t.Fatalf("handoff to S2 listed for S3: %v", got)
	}
	if got := s2.List(sc, Filter{For: "S2"}); len(got) != 3 {
		t.Fatalf("for S2: %d notes", len(got))
	}
	f := Findings(s2.List(sc, Filter{Role: "review"}))
	if !strings.Contains(f, "RISK nil deref a.go:3 (detalle: bc note get n1)") || !strings.HasSuffix(f, "RESULTADO: FALLA\n") {
		t.Fatalf("findings:\n%s", f)
	}
	if n, ok := s2.Get(sc, "n2"); !ok || n.To != "S2" {
		t.Fatalf("get: %v %v", n, ok)
	}
}

func TestLine(t *testing.T) {
	for _, c := range []struct {
		n    Note
		want string
	}{
		{Note{ID: "n12", Stage: "H1", Role: "tests", Agent: "claude/sonnet", Kind: KindRisk, Title: "x"}, "n12 [risk] H1 · tests (claude/sonnet): x"},
		{Note{ID: "n6", Stage: "H1", Agent: "claude/opus", Kind: KindHandoff, To: "H1b", Title: "y"}, "n6 [handoff → H1b] H1 · implementador (claude/opus): y"},
		{Note{ID: "n1", Scope: "plan-h10", Kind: KindInfo, Title: "z"}, "n1 [info] plan: z"},
		{Note{ID: "n2", Scope: "dir-abc", Kind: KindInfo, To: "*", Title: "w"}, "n2 [info] sesión: w"},
		{Note{ID: "n3", Stage: "S1", Role: "review", Kind: KindResult, Verdict: VerdictOK, Title: "ok"}, "n3 [result ok] S1 · review: ok"},
	} {
		if got := c.n.Line(); got != c.want {
			t.Errorf("got  %q\nwant %q", got, c.want)
		}
	}
	n := Note{ID: "n1", Stage: "S", Kind: KindInfo, Title: "t", Body: "b"}
	if n.Full() != n.Line()+"\n\nb" || Lines([]Note{n, n}) != n.Line()+"\n"+n.Line() {
		t.Fatal("Full/Lines")
	}
}
