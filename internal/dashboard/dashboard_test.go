package dashboard

import (
	"bufio"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/delegation"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

type fake struct {
	mu        sync.Mutex
	sessions  []session.Info
	plans     []plan.State
	wf        map[string]workflow.State
	bus       *events.Bus
	out       chan []byte
	sent      []string
	raw       []byte
	killed    string
	actions   []string
	cfg       *fakeSettings
	delegs    []delegation.Info
	delegOut  chan []byte
	questions []ask.Question
}

func newFake() *fake {
	return &fake{bus: events.NewBus(), wf: map[string]workflow.State{}, out: make(chan []byte, 4)}
}

func (f *fake) Sessions() []session.Info                  { return f.sessions }
func (f *fake) PlanStates() []plan.State                  { return f.plans }
func (f *fake) WorkflowStates() map[string]workflow.State { return f.wf }
func (f *fake) Subscribe() (<-chan events.Event, func())  { return f.bus.Subscribe() }
func (f *fake) Attach(id string) ([]byte, <-chan []byte, func(), error) {
	for _, s := range f.sessions {
		if s.ID == id {
			return []byte("backlog"), f.out, func() {}, nil
		}
	}
	return nil, nil, nil, errors.New("no such session")
}
func (f *fake) DelegationList() []delegation.Info                 { return f.delegs }
func (f *fake) StopDelegation(string) error                       { return nil }
func (f *fake) SwitchDelegation(string, workflow.AgentSpec) error { return nil }
func (f *fake) PlanSwitchStage(string, string, plan.StageEdit) (string, error) {
	return "", nil
}
func (f *fake) QuestionList() []ask.Question { return f.questions }
func (f *fake) KillCommand(pid int, since time.Time, label string) (string, error) {
	return "command killed", nil
}

func (f *fake) OpenInEditor(dir string) (string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.actions = append(f.actions, "open:"+dir)
	return "ok", nil
}
func (f *fake) PlanEditStage(id, stage string, ed plan.StageEdit) (string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.actions = append(f.actions, "edit:"+id+":"+stage+":"+*ed.Effort)
	return "ok", nil
}
func (f *fake) Backends(planID, project string) ([]agent.BackendInfo, error) {
	if planID == "nope" {
		return nil, errors.New("no such plan")
	}
	f.mu.Lock()
	defer f.mu.Unlock()
	f.actions = append(f.actions, "backends:"+planID+":"+project)
	return []agent.BackendInfo{{Name: "claude", Models: []string{"opus"}, Efforts: []string{"low"}},
		{Name: "oc", Models: []string{}, DefaultModel: "m", Efforts: []string{}}}, nil
}
func (f *fake) ReplyQuestion(id string, r ask.Reply) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.actions = append(f.actions, fmt.Sprintf("answer:%s:%s:%v:%s", id, r.Text, r.Selected, r.Notes[1]))
	return nil
}
func (f *fake) AttachDelegation(id string) ([]byte, <-chan []byte, func(), error) {
	for _, d := range f.delegs {
		if d.ID == id {
			return []byte("dback"), f.delegOut, func() {}, nil
		}
	}
	return nil, nil, nil, errors.New("no such delegation")
}
func (f *fake) Rename(id, name string) error { return nil }

func (f *fake) NewSession(dir, name string, cmd []string, rows, cols uint16) (string, error) {
	return "new1", nil
}
func (f *fake) Send(id, text string, enter bool) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.sent = append(f.sent, id+":"+text)
	return nil
}
func (f *fake) Raw(id string, b []byte) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.raw = append(f.raw, b...)
	return nil
}
func (f *fake) Resize(id string, rows, cols uint16) error { return nil }
func (f *fake) Kill(id string) error                      { f.killed = id; return nil }
func (f *fake) WorkflowAction(id, action, text string) (string, error) {
	f.actions = append(f.actions, "wf:"+id+":"+action)
	return "ok", nil
}
func (f *fake) PlanAction(id, action, stage, text string) (string, error) {
	f.actions = append(f.actions, "plan:"+id+":"+action+":"+stage)
	return "ok", nil
}

func newServer(t *testing.T, f *fake) *httptest.Server {
	t.Helper()
	s := New(f, globalcfg.Default().Dashboard, slog.New(slog.NewTextHandler(io.Discard, nil)))
	s.roots = newRootFinder(func(dir string) string { return strings.TrimSuffix(dir, "/sub") })
	s.Heartbeat = time.Hour
	s.EventLog = ""
	ts := httptest.NewServer(s.Handler())
	t.Cleanup(ts.Close)
	return ts
}

func post(t *testing.T, url, body string) *http.Response {
	t.Helper()
	req, _ := http.NewRequest("POST", url, strings.NewReader(body))
	req.Header.Set("X-BC", "1")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	return resp
}

func testPlan() plan.State {
	empty := []string{}
	p := &plan.Plan{Name: "p", Stages: []plan.Stage{
		{ID: "a", Opts: plan.Opts{Executor: plan.ExecSession, Checks: &empty}},
		{ID: "b", DependsOn: []string{"a"}, Opts: plan.Opts{Executor: plan.ExecHeadless, Backend: "claude", Checks: &empty}},
	}}
	s := plan.NewState("p", "/repo", "abc", p)
	s.Started = true
	s.Stages["a"].Status, s.Stages["a"].Session = plan.Running, "s2"
	s.Stages["b"].Status, s.Stages["b"].Session = plan.Running, "hdead"
	return *s
}

func TestSnapshotGroupsByProject(t *testing.T) {
	f := newFake()
	now := time.Now()
	f.sessions = []session.Info{
		{ID: "s1", Dir: "/repo/sub", Started: now, Running: true},
		{ID: "s2", Dir: "/home/.bc/wt/p/a", Started: now.Add(time.Second), Running: true},
		{ID: "s3", Dir: "/other", Started: now, Running: false},
	}
	f.wf["s1"] = workflow.Checking
	f.plans = []plan.State{testPlan()}
	ts := newServer(t, f)
	resp, err := http.Get(ts.URL + "/api/snapshot")
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var snap Snapshot
	if err := json.NewDecoder(resp.Body).Decode(&snap); err != nil {
		t.Fatal(err)
	}
	if len(snap.Projects) != 2 {
		t.Fatalf("projects: %+v", snap.Projects)
	}
	repo, other := snap.Projects[0], snap.Projects[1]
	if repo.Root != "/repo" || !repo.Active || other.Root != "/other" || other.Active {
		t.Fatalf("%+v / %+v", repo, other)
	}
	if len(repo.Agents) != 3 || len(repo.Plans) != 1 || len(repo.Plans[0].Stages) != 2 {
		t.Fatalf("repo: %+v", repo)
	}
	kinds := map[string]Agent{}
	for _, a := range repo.Agents {
		kinds[a.ID] = a
	}
	if kinds["s1"].Kind != KindSession || kinds["s1"].Workflow != "checking" {
		t.Fatalf("s1 %+v", kinds["s1"])
	}
	if kinds["s2"].Kind != KindStage || kinds["s2"].Stage != "a" || kinds["s2"].Plan != "p" {
		t.Fatalf("s2 %+v", kinds["s2"])
	}
	if kinds["hdead"].Kind != KindHeadless || !kinds["hdead"].Running || kinds["hdead"].Backend != "claude" {
		t.Fatalf("headless %+v", kinds["hdead"])
	}
	if deps := repo.Plans[0].Stages[1].DependsOn; len(deps) != 1 || deps[0] != "a" {
		t.Fatalf("deps %v", deps)
	}
}

func TestSnapshotPreparingStage(t *testing.T) {
	s := testPlan()
	s.Stages["b"].Session, s.Stages["b"].Phase = "", "merge_question"
	snap := build(nil, []plan.State{s}, nil, func(d string) string { return d }, func(string, string) uint64 { return 0 }, nil, nil, nil)
	var got *Agent
	for i, a := range snap.Projects[0].Agents {
		if a.ID == PrepID("p", "b") {
			got = &snap.Projects[0].Agents[i]
		}
	}
	if got == nil || got.Phase != "merge_question" || !got.Running {
		t.Fatalf("preparing stage not shown: %+v", snap.Projects[0].Agents)
	}
}

func TestQuestions(t *testing.T) {
	s := testPlan()
	qs := []ask.Question{
		{ID: "q1", Session: "s1", Text: "¿A o B?"},
		{ID: "q2", Plan: "p", Stage: "b", Project: "/repo", Text: "¿borro el pyc?"},
	}
	sessions := []session.Info{{ID: "s1", Dir: "/repo", Running: true}}
	snap := build(sessions, []plan.State{s}, nil, func(d string) string { return d }, func(string, string) uint64 { return 0 }, nil, qs, nil)
	p := snap.Projects[0]
	if len(p.Questions) != 2 {
		t.Fatalf("project questions %+v", p.Questions)
	}
	if p.Plans[0].Stages[1].Ask == nil || p.Plans[0].Stages[1].Ask.ID != "q2" {
		t.Fatalf("stage ask %+v", p.Plans[0].Stages[1])
	}
	byID := map[string]Agent{}
	for _, a := range p.Agents {
		byID[a.ID] = a
	}
	if byID["s1"].Ask == nil || byID["s1"].Ask.ID != "q1" || byID["hdead"].Ask == nil || byID["hdead"].Ask.ID != "q2" {
		t.Fatalf("agents %+v", p.Agents)
	}
	f := newFake()
	ts := newServer(t, f)
	if r := post(t, ts.URL+"/api/questions/q1/answer", `{"text":"A","selected":[1],"notes":{"1":"ojo"}}`); r.StatusCode != 200 {
		t.Fatal(r.StatusCode)
	}
	if f.actions[len(f.actions)-1] != "answer:q1:A:[1]:ojo" {
		t.Fatal(f.actions)
	}
}

func TestGuard(t *testing.T) {
	ts := newServer(t, newFake())
	req, _ := http.NewRequest("GET", ts.URL+"/api/snapshot", nil)
	req.Host = "evil.example:7777"
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusForbidden {
		t.Fatalf("rebinding: %d", resp.StatusCode)
	}
	resp, err = http.Post(ts.URL+"/api/sessions/s1/kill", "application/json", nil)
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != http.StatusForbidden {
		t.Fatalf("csrf: %d", resp.StatusCode)
	}
}

func TestCommands(t *testing.T) {
	f := newFake()
	ts := newServer(t, f)
	for _, c := range []struct{ path, body string }{
		{"/api/sessions/s1/send", `{"text":"hola","enter":true}`},
		{"/api/sessions/s1/input", "\x1b[A"},
		{"/api/sessions/s1/kill", ""},
		{"/api/sessions/s1/workflow", `{"action":"approve"}`},
		{"/api/plans/p/retry", `{"stage":"b"}`},
		{"/api/sessions", `{"dir":"/repo"}`},
	} {
		if r := post(t, ts.URL+c.path, c.body); r.StatusCode != http.StatusOK {
			t.Fatalf("%s: %d", c.path, r.StatusCode)
		}
	}
	if len(f.sent) != 1 || f.sent[0] != "s1:hola" || string(f.raw) != "\x1b[A" || f.killed != "s1" {
		t.Fatalf("%v %q %q", f.sent, f.raw, f.killed)
	}
	if strings.Join(f.actions, ",") != "wf:s1:approve,plan:p:retry:b" {
		t.Fatalf("%v", f.actions)
	}
	if r := post(t, ts.URL+"/api/sessions/s1/workflow", `{"action":"rm -rf"}`); r.StatusCode != http.StatusBadRequest {
		t.Fatalf("bad action: %d", r.StatusCode)
	}
	if r := post(t, ts.URL+"/api/plans/p/clean", `{}`); r.StatusCode != http.StatusBadRequest {
		t.Fatalf("bad plan action: %d", r.StatusCode)
	}
}

// readEvent reads one SSE message (event name and joined data).
func readEvent(t *testing.T, br *bufio.Reader) (string, string) {
	t.Helper()
	var name string
	var data []string
	for {
		line, err := br.ReadString('\n')
		if err != nil {
			t.Fatal(err)
		}
		line = strings.TrimRight(line, "\n")
		switch {
		case line == "":
			if name != "" || data != nil {
				return name, strings.Join(data, "\n")
			}
		case strings.HasPrefix(line, "event: "):
			name = line[7:]
		case strings.HasPrefix(line, "data: "):
			data = append(data, line[6:])
		}
	}
}

func TestEventsSSE(t *testing.T) {
	f := newFake()
	log := filepath.Join(t.TempDir(), "events.jsonl")
	_ = os.WriteFile(log, []byte(`{"Name":"old1"}`+"\n"+`{"Name":"old2"}`+"\n"), 0o600)
	s := New(f, globalcfg.Default().Dashboard, slog.New(slog.NewTextHandler(io.Discard, nil)))
	s.EventLog = log
	ts := httptest.NewServer(s.Handler())
	defer ts.Close()
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	req, _ := http.NewRequestWithContext(ctx, "GET", ts.URL+"/api/events", nil)
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	br := bufio.NewReader(resp.Body)
	for _, want := range []string{"old1", "old2"} {
		if _, data := readEvent(t, br); !strings.Contains(data, want) {
			t.Fatalf("replay: %q want %s", data, want)
		}
	}
	if name, _ := readEvent(t, br); name != "hello" {
		t.Fatal(name)
	}
	f.bus.Publish(events.Event{Name: plan.OutputEvent, Payload: json.RawMessage(`{"plan":"p"}`)}) // filtered
	f.bus.Publish(events.Event{SessionID: "s1", Name: "Stop", Payload: json.RawMessage(`{"x":1}`)})
	_, data := readEvent(t, br)
	var e events.Event
	if err := json.Unmarshal([]byte(data), &e); err != nil || e.Name != "Stop" || e.SessionID != "s1" {
		t.Fatalf("%q %v", data, err)
	}
}

func TestSessionStream(t *testing.T) {
	f := newFake()
	f.sessions = []session.Info{{ID: "s1", Running: true}}
	ts := newServer(t, f)
	resp, err := http.Get(ts.URL + "/api/sessions/s1/stream")
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	br := bufio.NewReader(resp.Body)
	decodeChunk := func() string {
		name, data := readEvent(t, br)
		b, err := base64.StdEncoding.DecodeString(data)
		if name != "data" || err != nil {
			t.Fatalf("%s %q %v", name, data, err)
		}
		return string(b)
	}
	if got := decodeChunk(); got != "backlog" {
		t.Fatal(got)
	}
	f.out <- []byte("live\r\n")
	if got := decodeChunk(); got != "live\r\n" {
		t.Fatal(got)
	}
	close(f.out)
	if name, _ := readEvent(t, br); name != "exit" {
		t.Fatal(name)
	}
	r2, _ := http.Get(ts.URL + "/api/sessions/zzz/stream")
	r2.Body.Close()
	if r2.StatusCode != http.StatusNotFound {
		t.Fatalf("unknown: %d", r2.StatusCode)
	}
}

func TestStaticFallback(t *testing.T) {
	ts := newServer(t, newFake())
	for _, p := range []string{"/", "/projects/x"} {
		resp, err := http.Get(ts.URL + p)
		if err != nil {
			t.Fatal(err)
		}
		b, _ := io.ReadAll(resp.Body)
		resp.Body.Close()
		if resp.StatusCode != 200 || !strings.Contains(string(b), "<html") {
			t.Fatalf("%s: %d", p, resp.StatusCode)
		}
	}
	resp, _ := http.Get(ts.URL + "/api/nope")
	resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("api 404: %d", resp.StatusCode)
	}
}

func TestDelegateInSnapshotAndStream(t *testing.T) {
	f := newFake()
	now := time.Now()
	f.sessions = []session.Info{{ID: "s1", Dir: "/repo/sub", Started: now, Running: true}}
	f.delegs = []delegation.Info{
		{ID: "d1", Role: "explore", Backend: "opencode", Model: "m", Parent: "s1", Dir: "/elsewhere", Started: now, Running: true},
		{ID: "d2", Role: "review", Backend: "claude", Dir: "/orphan/sub", Started: now, Error: "boom"},
	}
	f.delegOut = make(chan []byte, 4)
	ts := newServer(t, f)
	resp, err := http.Get(ts.URL + "/api/snapshot")
	if err != nil {
		t.Fatal(err)
	}
	var snap Snapshot
	err = json.NewDecoder(resp.Body).Decode(&snap)
	resp.Body.Close()
	if err != nil {
		t.Fatal(err)
	}
	var repo, orphan *Project
	for i := range snap.Projects {
		switch snap.Projects[i].Root {
		case "/repo":
			repo = &snap.Projects[i]
		case "/orphan":
			orphan = &snap.Projects[i]
		}
	}
	if repo == nil || orphan == nil {
		t.Fatalf("projects %+v", snap.Projects)
	}
	var d1 Agent
	for _, a := range repo.Agents {
		if a.ID == "d1" {
			d1 = a
		}
	}
	if d1.Kind != KindDelegate || d1.Parent != "s1" || d1.Role != "explore" || d1.Backend != "opencode" || !d1.Running {
		t.Fatalf("d1 %+v", d1)
	}
	if len(orphan.Agents) != 1 || orphan.Agents[0].Kind != KindDelegate || orphan.Agents[0].Exit != 1 {
		t.Fatalf("orphan %+v", orphan.Agents)
	}

	sr, err := http.Get(ts.URL + "/api/sessions/d1/stream")
	if err != nil {
		t.Fatal(err)
	}
	defer sr.Body.Close()
	br := bufio.NewReader(sr.Body)
	name, data := readEvent(t, br)
	if b, _ := base64.StdEncoding.DecodeString(data); name != "data" || string(b) != "dback" {
		t.Fatalf("backlog %s %q", name, data)
	}
	f.delegOut <- []byte("more")
	name, data = readEvent(t, br)
	if b, _ := base64.StdEncoding.DecodeString(data); name != "data" || string(b) != "more" {
		t.Fatalf("live %s %q", name, data)
	}
	close(f.delegOut)
	if name, _ := readEvent(t, br); name != "exit" {
		t.Fatal(name)
	}
}

func TestBackendsEndpoint(t *testing.T) {
	f := newFake()
	ts := newServer(t, f)
	resp, err := http.Get(ts.URL + "/api/backends?plan=p1&project=/r")
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != 200 {
		t.Fatalf("status %d: %s", resp.StatusCode, body)
	}
	var got struct {
		Backends []agent.BackendInfo `json:"backends"`
	}
	if err := json.Unmarshal(body, &got); err != nil || len(got.Backends) != 2 || got.Backends[1].DefaultModel != "m" {
		t.Fatalf("body %s err %v", body, err)
	}
	if !strings.Contains(string(body), `"efforts":[]`) {
		t.Fatalf("efforts must be an empty list: %s", body)
	}
	if len(f.actions) != 1 || f.actions[0] != "backends:p1:/r" {
		t.Fatalf("actions %v", f.actions)
	}
	resp, err = http.Get(ts.URL + "/api/backends?plan=nope")
	if err != nil {
		t.Fatal(err)
	}
	resp.Body.Close()
	if resp.StatusCode != 400 {
		t.Fatalf("status %d", resp.StatusCode)
	}
}

// One project per repository: a symlinked path groups with the real one.
func TestRootFinderCanonicalizesSymlinks(t *testing.T) {
	real := t.TempDir()
	link := filepath.Join(t.TempDir(), "link")
	if err := os.Symlink(real, link); err != nil {
		t.Fatal(err)
	}
	want, err := filepath.EvalSymlinks(real)
	if err != nil {
		t.Fatal(err)
	}
	r := newRootFinder(gitRoot) // not a repo: gitRoot returns the dir itself
	if got := r.root(link); got != want {
		t.Fatalf("root(link) = %q, want %q", got, want)
	}
	if got := r.root(real); got != want {
		t.Fatalf("root(real) = %q, want %q", got, want)
	}
}
