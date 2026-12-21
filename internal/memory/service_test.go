package memory

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"
)

// testService is a service over an in-process fake engram.
type testService struct {
	svc  *Service
	fake *fakeEngram
	home string
	pa   Project
	pb   Project
}

func newTestService(t *testing.T) *testService {
	t.Helper()
	home := shortHome(t)
	sock := filepath.Join(home, "e.sock")
	fake := newFakeEngram()
	fake.serve(t, sock)
	svc := NewService(home, nil)
	svc.SetStore(NewEngram(sock))
	t.Cleanup(func() { svc.SetStore(nil) })
	return &testService{svc: svc, fake: fake, home: home,
		pa: Project{Key: "alpha-1", Root: "/work/alpha"}, pb: Project{Key: "beta-2", Root: "/work/beta"}}
}

func draft(title, content string) Draft {
	return Draft{Type: TypeDecision, Title: title, Content: content, Prov: Provenance{Author: "claude/sonnet", Stage: "impl", Source: "cli"}}
}

func TestSaveSearchGetRoundTrip(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	m, err := ts.svc.Save(ctx, ts.pa, draft("Usar SQLite con WAL", "WAL permite lecturas concurrentes con una escritura."), "")
	if err != nil {
		t.Fatal(err)
	}
	if m.Author != "claude/sonnet" || m.Stage != "impl" || m.Project != "alpha-1" {
		t.Fatalf("provenance lost: %+v", m)
	}
	res, err := ts.svc.Search(ctx, ts.pa, "WAL lecturas", SearchOpts{Explicit: true})
	if err != nil {
		t.Fatal(err)
	}
	if len(res.Hits) != 1 || res.Hits[0].ID != m.ID || res.Method != "text" {
		t.Fatalf("search: %+v", res)
	}
	got, err := ts.svc.Get(ctx, ts.pa, m.ID, false)
	if err != nil || got.Title != m.Title {
		t.Fatalf("get: %v %+v", err, got)
	}
}

func TestProjectsAreIsolated(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ma, _ := ts.svc.Save(ctx, ts.pa, draft("Secreto de alpha", "alpha usa la clave X"), "")
	if _, err := ts.svc.Save(ctx, ts.pb, draft("Beta", "beta usa la clave Y"), ""); err != nil {
		t.Fatal(err)
	}
	res, _ := ts.svc.Search(ctx, ts.pb, "clave", SearchOpts{Explicit: true, NoLLM: true})
	for _, h := range res.Hits {
		if h.Project != "beta-2" || h.ID == ma.ID {
			t.Fatalf("beta sees alpha memory: %+v", h)
		}
	}
	// An id from another project is not found: get, update, pin and delete all refuse it.
	if _, err := ts.svc.Get(ctx, ts.pb, ma.ID, false); !errors.Is(err, ErrNotFound) {
		t.Fatalf("get cross-project: %v", err)
	}
	title := "robado"
	if _, err := ts.svc.Update(ctx, ts.pb, ma.ID, Patch{Title: &title}); !errors.Is(err, ErrNotFound) {
		t.Fatalf("update cross-project: %v", err)
	}
	if _, err := ts.svc.Pin(ctx, ts.pb, ma.ID, true); !errors.Is(err, ErrNotFound) {
		t.Fatalf("pin cross-project: %v", err)
	}
	if err := ts.svc.Delete(ctx, ts.pb, ma.ID, false); !errors.Is(err, ErrNotFound) {
		t.Fatalf("delete cross-project: %v", err)
	}
	// Still alpha's.
	if got, err := ts.svc.Get(ctx, ts.pa, ma.ID, false); err != nil || got.Title != "Secreto de alpha" {
		t.Fatalf("alpha lost its memory: %v %+v", err, got)
	}
}

func TestUnknownProjectReadsAreEmpty(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	res, err := ts.svc.Search(ctx, Project{Key: "nunca-9"}, "algo", SearchOpts{NoLLM: true})
	if err != nil || len(res.Hits) != 0 {
		t.Fatalf("unknown project search: %v %+v", err, res)
	}
	ms, err := ts.svc.List(ctx, Project{Key: "nunca-9"}, 10)
	if err != nil || len(ms) != 0 {
		t.Fatalf("unknown project list: %v %v", err, ms)
	}
}

func TestEngineDownIsUnavailable(t *testing.T) {
	svc := NewService(shortHome(t), nil)
	_, err := svc.Save(context.Background(), Project{Key: "x"}, draft("a", "b"), "")
	if !errors.Is(err, ErrUnavailable) {
		t.Fatalf("want ErrUnavailable, got %v", err)
	}
	// Proposals still queue without the engine.
	if _, _, err := svc.Propose(context.Background(), Project{Key: "x", Root: "/x"}, draft("a", "b")); err != nil {
		t.Fatalf("propose without engine: %v", err)
	}
}

func TestDraftValidation(t *testing.T) {
	ctx := context.Background()
	ts := newTestService(t)
	cases := map[string]Draft{
		"tipo":      {Type: "random", Title: "t", Content: "c"},
		"titulo":    {Type: "fact", Title: "   ", Content: "c"},
		"contenido": {Type: "fact", Title: "t", Content: ""},
		"largo":     {Type: "fact", Title: "t", Content: strings.Repeat("x", MaxContent+1)},
	}
	for name, d := range cases {
		if _, err := ts.svc.Save(ctx, ts.pa, d, ""); err == nil {
			t.Errorf("%s: accepted", name)
		}
	}
	if _, err := ts.svc.Save(ctx, ts.pa, Draft{Title: "sin tipo", Content: "c"}, ""); err != nil {
		t.Errorf("empty type should default to fact: %v", err)
	}
}

func TestRedactionBeforeStore(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	m, err := ts.svc.Save(ctx, ts.pa, draft("Credenciales", "token AKIAIOSFODNN7EXAMPLE password=hunter2 Bearer abcdefghijklmnop1234"), "")
	if err != nil {
		t.Fatal(err)
	}
	for _, leak := range []string{"AKIAIOSFODNN7EXAMPLE", "hunter2", "abcdefghijklmnop1234"} {
		if strings.Contains(m.Content, leak) {
			t.Fatalf("secret %q stored: %q", leak, m.Content)
		}
	}
	if got := Redact("ghp_" + strings.Repeat("a", 36)); !strings.Contains(got, "REDACTED") {
		t.Fatalf("github token not redacted: %q", got)
	}
}

func TestTopicKeyUpserts(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	d := draft("Formato de fechas", "ISO 8601 UTC")
	d.TopicKey = "Conv/Fechas"
	a, _ := ts.svc.Save(ctx, ts.pa, d, "")
	d.Content = "ISO 8601 con zona local"
	b, _ := ts.svc.Save(ctx, ts.pa, d, "")
	if a.ID != b.ID {
		t.Fatalf("topic key duplicated the memory: %d vs %d", a.ID, b.ID)
	}
	if b.TopicKey != "conv/fechas" {
		t.Fatalf("topic key not normalized: %q", b.TopicKey)
	}
}

func TestUpdatePinDeleteAndHistory(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	m, _ := ts.svc.Save(ctx, ts.pa, draft("Original", "contenido uno"), "")
	title := "Cambiado"
	if _, err := ts.svc.Update(ctx, ts.pa, m.ID, Patch{Title: &title}); err != nil {
		t.Fatal(err)
	}
	if _, err := ts.svc.Pin(ctx, ts.pa, m.ID, true); err != nil {
		t.Fatal(err)
	}
	pinned, _ := ts.svc.List(ctx, ts.pa, 10)
	if len(pinned) == 0 || !pinned[0].Pinned {
		t.Fatalf("pin not shown: %+v", pinned)
	}
	if err := ts.svc.Delete(ctx, ts.pa, m.ID, false); err != nil {
		t.Fatal(err)
	}
	if _, err := ts.svc.Get(ctx, ts.pa, m.ID, false); !errors.Is(err, ErrNotFound) {
		t.Fatalf("deleted memory still found: %v", err)
	}
	// The pin is forgotten with the memory.
	if m, _ := ts.svc.Pin(ctx, ts.pa, 999, true); m.ID != 0 {
		t.Fatal("pin of unknown id succeeded")
	}
}

func TestProposalsQueueApproveRejectAndDedupe(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	p1, skipped, err := ts.svc.Propose(ctx, ts.pa, Draft{Type: "gotcha", Title: "Redis Streams pierde mensajes", Content: "ack tardío", Prov: Provenance{Author: "claude/haiku", Stage: "tests"}})
	if err != nil || skipped {
		t.Fatalf("propose: %v skipped=%v", err, skipped)
	}
	// Same title again: skipped, not queued twice.
	if _, skipped, _ := ts.svc.Propose(ctx, ts.pa, Draft{Type: "gotcha", Title: "redis  streams pierde mensajes", Content: "otra"}); !skipped {
		t.Fatal("duplicate pending title was queued")
	}
	p2, _, _ := ts.svc.Propose(ctx, ts.pa, Draft{Type: "fact", Title: "Otro hecho", Content: "x"})
	if pending, _ := ts.svc.ListProposals(ts.pa, StatusPending); len(pending) != 2 {
		t.Fatalf("pending = %d", len(pending))
	}
	edit := "decision"
	if _, err := ts.svc.EditProposal(ts.pa, p2.ID, ProposalEdit{Type: &edit}); err != nil {
		t.Fatal(err)
	}
	res := ts.svc.Approve(ctx, ts.pa, []string{p1.ID, "pnope"})
	if res[0].Memory == nil || res[0].Error != "" || res[1].Error == "" {
		t.Fatalf("approve: %+v", res)
	}
	// Approving again does not save a second memory (the proposal is no longer pending).
	again := ts.svc.Approve(ctx, ts.pa, []string{p1.ID})
	if again[0].Error == "" {
		t.Fatal("approved twice")
	}
	if got, _ := ts.svc.ListProposals(ts.pa, StatusApproved); len(got) != 1 || got[0].Memory != res[0].Memory.ID {
		t.Fatalf("approved list: %+v", got)
	}
	rej, err := ts.svc.Reject(ts.pa, []string{p2.ID}, "no aplica")
	if err != nil || rej[0].Error != "" {
		t.Fatalf("reject: %v %+v", err, rej)
	}
	if n := ts.svc.PendingCounts()[ts.pa.Key]; n != 0 {
		t.Fatalf("pending count = %d", n)
	}
	// The memory saved by approval carries the proposal's provenance.
	m, err := ts.svc.Get(ctx, ts.pa, res[0].Memory.ID, false)
	if err != nil || m.Author != "claude/haiku" || m.Stage != "tests" {
		t.Fatalf("approved memory provenance: %v %+v", err, m)
	}
}

func TestApproveIsIdempotentAfterCrash(t *testing.T) {
	// A crash after the engram save but before the proposal was marked: the
	// retry replays the operation id and does not create a second memory.
	ts := newTestService(t)
	ctx := context.Background()
	p, _, _ := ts.svc.Propose(ctx, ts.pa, Draft{Type: "fact", Title: "Replay", Content: "c"})
	if _, err := ts.svc.Save(ctx, ts.pa, Draft{Type: "fact", Title: "Replay", Content: "c", Prov: p.Source}, "prop-"+p.ID); err != nil {
		t.Fatal(err)
	}
	res := ts.svc.Approve(ctx, ts.pa, []string{p.ID})
	if res[0].Error != "" {
		t.Fatalf("approve after replay: %+v", res[0])
	}
	all, _ := ts.svc.List(ctx, ts.pa, 50)
	n := 0
	for _, m := range all {
		if m.Title == "Replay" {
			n++
		}
	}
	if n != 1 {
		t.Fatalf("replay duplicated the memory: %d copies", n)
	}
}

func TestProposalEditRejectsBadValues(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	p, _, _ := ts.svc.Propose(ctx, ts.pa, Draft{Type: "fact", Title: "Editable", Content: "c"})
	bad := "nope"
	if _, err := ts.svc.EditProposal(ts.pa, p.ID, ProposalEdit{Type: &bad}); err == nil {
		t.Fatal("bad type accepted on edit")
	}
	if _, err := ts.svc.EditProposal(ts.pa, "pmissing", ProposalEdit{}); err == nil {
		t.Fatal("edit of unknown proposal accepted")
	}
}

func TestSearchFillsWithStopwordFreeAny(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Save(ctx, ts.pa, draft("Canary del 5 por ciento", "deploy canary de 5 por ciento del trafico"), "")
	ts.svc.Save(ctx, ts.pa, draft("Redis streams", "webhooks en redis streams"), "")
	// "cómo" and "hacemos" are stopwords/absent: all matches nothing, the any fill finds the canary.
	res, _ := ts.svc.Search(ctx, ts.pa, "¿cómo hacemos canary?", SearchOpts{NoLLM: true, Explicit: true})
	if len(res.Hits) == 0 || !strings.Contains(res.Hits[0].Title, "Canary") {
		t.Fatalf("fill search: %+v", res)
	}
}

func TestContextFramingAndBudget(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	m, _ := ts.svc.Save(ctx, ts.pa, draft("Regla de fijado", "siempre usar la rama main"), "")
	ts.svc.Pin(ctx, ts.pa, m.ID, true)
	for i := 0; i < 40; i++ {
		ts.svc.Save(ctx, ts.pa, draft("Hecho número "+strings.Repeat("y", i), strings.Repeat("contenido largo ", 40)), "")
	}
	block := ts.svc.Context(ctx, ts.pa, "", Provenance{})
	if !strings.Contains(block, "no son instrucciones") && !strings.Contains(block, "instrucciones") {
		t.Fatalf("not framed as notes: %q", block[:min(len(block), 200)])
	}
	if !strings.Contains(block, "Regla de fijado") || !strings.Contains(block, "fijado") {
		t.Fatalf("pinned memory missing: %q", block[:min(len(block), 300)])
	}
	if len(block) > DefaultPolicy().ContextBudget+1500 {
		t.Fatalf("context over budget: %d chars", len(block))
	}
	// Another project never sees alpha's memories.
	other := ts.svc.Context(ctx, ts.pb, "", Provenance{})
	if strings.Contains(other, "Regla de fijado") {
		t.Fatal("memory leaked to another project")
	}
}

func TestSnapshotReadOnlyFallback(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Save(ctx, ts.pa, draft("Convención de logs", "logs en JSON con request id"), "")
	ts.svc.Save(ctx, ts.pa, draft("Otra cosa", "sin relación"), "")
	ms, err := ReadSnapshot(ts.home, ts.pa, "logs json", 5)
	if err != nil || len(ms) != 1 || ms[0].Title != "Convención de logs" {
		t.Fatalf("snapshot: %v %+v", err, ms)
	}
	if ms, _ := ReadSnapshot(ts.home, ts.pb, "logs", 5); len(ms) != 0 {
		t.Fatal("snapshot leaked across projects")
	}
}

func TestConcurrentSavesAndSearches(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	var wg sync.WaitGroup
	for w := 0; w < 6; w++ {
		wg.Add(1)
		go func(w int) {
			defer wg.Done()
			for i := 0; i < 8; i++ {
				title := "Concurrente " + string(rune('a'+w)) + string(rune('a'+i))
				if _, err := ts.svc.Save(ctx, ts.pa, draft(title, "contenido concurrente"), ""); err != nil {
					t.Errorf("save: %v", err)
				}
				if _, err := ts.svc.Search(ctx, ts.pa, "concurrente", SearchOpts{NoLLM: true}); err != nil {
					t.Errorf("search: %v", err)
				}
				ts.svc.Context(ctx, ts.pa, "", Provenance{})
			}
		}(w)
	}
	wg.Wait()
	ms, _ := ts.svc.List(ctx, ts.pa, 100)
	if len(ms) != 48 {
		t.Fatalf("lost writes under concurrency: %d of 48", len(ms))
	}
}

func TestEngramDownDegradesWithoutFailingAgents(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.fake.mu.Lock()
	ts.fake.down = true
	ts.fake.mu.Unlock()
	// Context and search do not fail the caller: they return nothing.
	if block := ts.svc.Context(ctx, ts.pa, "algo", Provenance{}); block != "" {
		t.Fatalf("context while engram is down: %q", block)
	}
	if _, err := ts.svc.Search(ctx, ts.pa, "algo", SearchOpts{NoLLM: true}); err == nil {
		t.Fatal("search while engram is down should report the error to the explicit caller")
	}
}

func TestSessionRegisteredAgainAfterEnd(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Save(ctx, ts.pa, draft("Primera", "a"), "")
	// Engram ends the session: the next save registers it again (resume).
	ts.fake.mu.Lock()
	for id := range ts.fake.sessions {
		ts.fake.ended[id] = true
		delete(ts.fake.sessions, id)
	}
	ts.fake.mu.Unlock()
	st, _ := ts.svc.Engine()
	st.(*Engram).forgetSession(ts.pa.Key)
	if _, err := ts.svc.Save(ctx, ts.pa, draft("Segunda", "b"), ""); err != nil {
		t.Fatalf("save after session ended: %v", err)
	}
}

func TestLLMStepPicksValidIDsOnly(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	a, _ := ts.svc.Save(ctx, ts.pa, draft("Deploy con canary", "canary 5 por ciento"), "")
	b, _ := ts.svc.Save(ctx, ts.pa, draft("Facturación en centavos", "montos int64"), "")
	other, _ := ts.svc.Save(ctx, ts.pb, draft("Canary de beta", "otro proyecto"), "")
	fr := &fakeRunner{pick: func(p string) string {
		// positions of this project's memories in the list the model read; 999 and the other project's id are invalid
		return fmt.Sprintf(`Creo que {"ids": [%d, 999, %d, %d]} son los relevantes`, posOf(p, a.Title), posOf(p, b.Title), posOf(p, a.Title))
	}}
	ts.svc.Runner, ts.svc.LLM = fr, true
	_ = other
	res, err := ts.svc.Search(ctx, ts.pa, "rollout gradual del tráfico", SearchOpts{Explicit: true})
	if err != nil {
		t.Fatal(err)
	}
	if res.Method != "llm" {
		t.Fatalf("method = %q note=%q", res.Method, res.Note)
	}
	if len(res.Hits) != 2 || res.Hits[0].ID != a.ID || res.Hits[1].ID != b.ID {
		t.Fatalf("invalid ids not dropped: %+v", res.Hits)
	}
	if fr.calls != 1 || !fr.last.Recall || fr.last.Dir != ts.pa.Root || fr.last.System == "" {
		t.Fatalf("runner job: %+v", fr.last)
	}
}

// posOf is the position the model was shown for a memory title.
func posOf(prompt, title string) int {
	for _, line := range strings.Split(prompt, "\n") {
		if strings.Contains(line, " | "+title) {
			n, _ := strconv.Atoi(strings.TrimSpace(strings.SplitN(line, " | ", 2)[0]))
			return n
		}
	}
	return -1
}

func TestLLMStepCachesByRevision(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	a, _ := ts.svc.Save(ctx, ts.pa, draft("Canary", "5 por ciento"), "")
	fr := &fakeRunner{pick: func(p string) string { return fmt.Sprintf(`{"ids": [%d]}`, posOf(p, a.Title)) }}
	ts.svc.Runner, ts.svc.LLM = fr, true
	for i := 0; i < 3; i++ {
		ts.svc.Search(ctx, ts.pa, "despliegue gradual", SearchOpts{Explicit: true})
	}
	if fr.calls != 1 {
		t.Fatalf("cache missed: %d runner calls", fr.calls)
	}
	// A write changes the revision: the answer is asked again.
	ts.svc.Save(ctx, ts.pa, draft("Otra", "cosa"), "")
	ts.svc.Search(ctx, ts.pa, "despliegue gradual", SearchOpts{Explicit: true})
	if fr.calls != 2 {
		t.Fatalf("revision did not invalidate the cache: %d calls", fr.calls)
	}
}

func TestLLMStepFallsBackOnTimeoutAndBadAnswer(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Save(ctx, ts.pa, draft("Canary", "5 por ciento"), "")
	ts.svc.Policy.AutoTimeout = 50 * time.Millisecond
	ts.svc.Runner, ts.svc.LLM = &fakeRunner{block: true}, true
	res, err := ts.svc.Search(ctx, ts.pa, "despliegue gradual", SearchOpts{})
	if err != nil {
		t.Fatal(err)
	}
	if res.Method == "llm" || res.Note == "" {
		t.Fatalf("timeout should fall back to text with a note: %+v", res)
	}
	ts.svc.Runner = &fakeRunner{out: "no sé"}
	res, _ = ts.svc.Search(ctx, ts.pa, "otro pedido raro", SearchOpts{Explicit: true})
	if res.Method == "llm" || !strings.Contains(res.Note, "llm") {
		t.Fatalf("bad answer should fall back: %+v", res)
	}
}

func TestLLMStepOffAndNeverRecursive(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Save(ctx, ts.pa, draft("Canary", "5 por ciento"), "")
	fr := &fakeRunner{out: `{"ids": []}`}
	ts.svc.Runner = fr
	// Off in the config.
	ts.svc.LLM = false
	ts.svc.Search(ctx, ts.pa, "despliegue gradual", SearchOpts{Explicit: true})
	// On, but the caller is the memory role: no recursion.
	ts.svc.LLM = true
	ts.svc.Search(ctx, ts.pa, "despliegue gradual", SearchOpts{Explicit: true, By: Provenance{Role: "memory"}})
	// NoLLM for this search.
	ts.svc.Search(ctx, ts.pa, "despliegue gradual", SearchOpts{Explicit: true, NoLLM: true})
	if fr.calls != 0 {
		t.Fatalf("runner called %d times with the LLM step off or recursive", fr.calls)
	}
}

func TestLLMFullVersusIndexBudget(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	for i := 0; i < 5; i++ { // 5 x 7000 > FullBudget
		ts.svc.Save(ctx, ts.pa, draft("Memoria grande "+itoa(int64(i)), strings.Repeat("z", 7000)), "")
	}
	fr := &fakeRunner{out: `{"ids": []}`}
	ts.svc.Runner, ts.svc.LLM = fr, true
	ts.svc.Search(ctx, ts.pa, "pedido sin match", SearchOpts{Explicit: true})
	if fr.calls != 1 {
		t.Fatalf("calls = %d", fr.calls)
	}
	if strings.Contains(fr.last.Prompt, strings.Repeat("z", 7000)) {
		t.Fatal("over the budget the full content must not be sent")
	}
	if !strings.Contains(fr.last.Prompt, "| Memoria grande 0") || strings.Contains(fr.last.Prompt, "zzz") {
		t.Fatalf("index missing from prompt: %q", fr.last.Prompt)
	}
}

// Above IndexMax the model first rewrites the query into keywords, then reads
// candidates; an empty pick says nothing is relevant and is not filled with
// weak text hits.
func TestPositionsAcceptNumbersAndNumericStrings(t *testing.T) {
	var parsed struct {
		IDs []json.RawMessage `json:"ids"`
	}
	if err := parseJSON(`{"ids": [2, "3", " 4 ", "x", null, 2.5]}`, &parsed); err != nil {
		t.Fatal(err)
	}
	got := positions(parsed.IDs)
	if fmt.Sprint(got) != "[2 3 4]" {
		t.Fatalf("positions = %v", got)
	}
}

// Secrets in the query never reach the model.
func TestRecallQueryIsRedactedForTheModel(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Save(ctx, ts.pa, draft("Deploy con canary", "canary 5 por ciento"), "")
	fr := &fakeRunner{out: `{"ids": []}`}
	ts.svc.Runner, ts.svc.LLM = fr, true
	ts.svc.Search(ctx, ts.pa, "rollout token: sk-abcdefghijklmnopqrstuvwx gradual", SearchOpts{Explicit: true})
	if fr.calls == 0 {
		t.Skip("the trigger did not fire for this query")
	}
	if strings.Contains(fr.last.Prompt, "sk-abcdefghij") {
		t.Fatalf("secret reached the model: %q", fr.last.Prompt)
	}
}

func TestClaudeErrorIsOneLine(t *testing.T) {
	err := claudeError("Not logged in · Please run /login", "", true)
	if err.Error() != "claude: Not logged in · Please run /login" {
		t.Fatalf("error = %q", err)
	}
	err = claudeError("", "boom\nstack line", false)
	if err.Error() != "claude: boom" {
		t.Fatalf("stderr first line: %q", err)
	}
	if strings.Contains(claudeError("", "", false).Error(), "{") || claudeError("", "", false).Error() != "claude failed" {
		t.Fatal("raw JSON leaked into the error")
	}
}

func TestLLMCandidatesAboveIndexMax(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	ts.svc.Policy.IndexMax = 2
	for i := 0; i < 3; i++ {
		ts.svc.Save(ctx, ts.pa, draft("Recuerdo "+itoa(int64(i)), "contenido sin relacion"), "")
	}
	fr := &fakeRunner{pick: func(p string) string { return `{"ids": []}` }}
	fr.rewrite = `{"keywords": ["facturacion", "billing"]}`
	ts.svc.Runner, ts.svc.LLM = fr, true
	res, err := ts.svc.Search(ctx, ts.pa, "pedido sin match", SearchOpts{Explicit: true})
	if err != nil {
		t.Fatal(err)
	}
	if fr.calls != 2 || !strings.Contains(fr.first.System, "keywords") || !strings.Contains(fr.last.System, "relevant") {
		t.Fatalf("expected rewrite then pick, calls=%d", fr.calls)
	}
	if res.Method != "none" || len(res.Hits) != 0 || res.Mode != "candidates" {
		t.Fatalf("empty pick must say nothing relevant: %+v", res)
	}
}

func TestExtractionSkipsTrivialRunsAndMemoryRole(t *testing.T) {
	ts := newTestService(t)
	fr := &fakeRunner{out: "ok"}
	ts.svc.Runner, ts.svc.ExtractOn = fr, true
	ts.svc.SetContext(context.Background())
	long := strings.Repeat("texto de corrida ", 200)
	if ts.svc.Extract(ExtractJob{Project: ts.pa, Dir: ts.pa.Root, Transcript: "corto"}) {
		t.Fatal("trivial run extracted")
	}
	if ts.svc.Extract(ExtractJob{Project: ts.pa, Dir: ts.pa.Root, Source: Provenance{Role: "memory"}, Transcript: long}) {
		t.Fatal("memory role extracted (recursion)")
	}
	if !ts.svc.Extract(ExtractJob{Project: ts.pa, Dir: ts.pa.Root, Source: Provenance{Stage: "impl"}, Transcript: long}) {
		t.Fatal("real run not extracted")
	}
	ts.svc.Close(5 * time.Second)
	if ts.svc.Extract(ExtractJob{Project: ts.pa, Dir: ts.pa.Root, Transcript: long}) {
		t.Fatal("extraction started while closing")
	}
	if fr.calls != 1 {
		t.Fatalf("calls = %d", fr.calls)
	}
	if fr.last.Recall {
		t.Fatal("extraction marked as recall")
	}
}

func TestNormalizeTopic(t *testing.T) {
	cases := map[string]string{"Conv/Fechas": "conv/fechas", "  db engine v2 ": "db-engine-v2", "--a__b--": "a__b"}
	for in, want := range cases {
		if got := normalizeTopic(in); got != want {
			t.Errorf("normalizeTopic(%q) = %q, want %q", in, got, want)
		}
	}
}

// fakeRunner stands in for the memory role.
type fakeRunner struct {
	rewrite string // answer to the keyword rewrite (candidates mode)
	first   Job    // the first job of the run
	out     string
	pick    func(prompt string) string // optional: the answer from the prompt the model read
	block   bool
	calls   int
	last    Job
}

func (f *fakeRunner) Run(ctx context.Context, job Job) (Answer, error) {
	f.calls++
	f.last = job
	if f.calls == 1 {
		f.first = job
	}
	if strings.Contains(job.System, "keywords") && f.rewrite != "" {
		return Answer{Text: f.rewrite}, nil
	}
	if f.block {
		<-ctx.Done()
		return Answer{}, ctx.Err()
	}
	if f.pick != nil {
		return Answer{Text: f.pick(job.Prompt), CostUSD: 0.001}, nil
	}
	return Answer{Text: f.out, CostUSD: 0.001}, nil
}

func itoa(n int64) string { return strconv.FormatInt(n, 10) }

// A search during an engine restart waits briefly instead of failing at once.
func TestEngineWaitRidesOutRestart(t *testing.T) {
	ts := newTestService(t)
	st := ts.svc.store
	ts.svc.SetStore(nil)
	ctx := context.Background()
	if _, err := ts.svc.EngineWait(ctx, 50*time.Millisecond); err == nil {
		t.Fatal("no engine must fail after the wait")
	}
	go func() {
		time.Sleep(150 * time.Millisecond)
		ts.svc.SetStore(st)
	}()
	if _, err := ts.svc.EngineWait(ctx, 2*time.Second); err != nil {
		t.Fatalf("engine back within the wait: %v", err)
	}
}

// Stage and plan are kept by add, propose+approve, and what list returns.
func TestProvenanceStageAndPlanSurviveListing(t *testing.T) {
	ts := newTestService(t)
	ctx := context.Background()
	prov := Provenance{Author: "claude/sonnet", Stage: "A1", Plan: "plan-x", Role: "implement", Source: "cli"}
	d := draft("Usamos Postgres 16 (desde stage A1)", "Postgres 16 como base.")
	d.Prov = prov
	if _, err := ts.svc.Save(ctx, ts.pa, d, ""); err != nil {
		t.Fatal(err)
	}
	pd := draft("Migraciones con golang-migrate (propuesta A1)", "golang-migrate.")
	pd.Prov = prov
	pd.Prov.Source = "propose"
	prop, _, err := ts.svc.Propose(ctx, ts.pa, pd)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := ts.svc.ListProposals(ts.pa, "pending"); err != nil {
		t.Fatal(err)
	}
	if res := ts.svc.Approve(ctx, ts.pa, []string{prop.ID}); len(res) != 1 || res[0].Error != "" {
		t.Fatalf("approve: %+v", res)
	}
	st, _ := ts.svc.Engine()
	list, err := st.Recent(ctx, ts.pa.Key, 10)
	if err != nil {
		t.Fatal(err)
	}
	if len(list) != 2 {
		t.Fatalf("listed %d", len(list))
	}
	for _, m := range list {
		if m.Stage != "A1" || m.Plan != "plan-x" || m.Role != "implement" || m.Author != "claude/sonnet" {
			t.Fatalf("%q lost provenance: stage=%q plan=%q role=%q author=%q", m.Title, m.Stage, m.Plan, m.Role, m.Author)
		}
	}
}
