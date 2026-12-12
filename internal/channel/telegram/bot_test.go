package telegram

import (
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/tomasweigenast/better-code/internal/ask"
	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/plan"
	"github.com/tomasweigenast/better-code/internal/session"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

func TestChunk(t *testing.T) {
	if got := Chunk("  ", 10); len(got) != 1 || got[0] != "(sin texto)" {
		t.Fatalf("empty: %v", got)
	}
	long := strings.Repeat("abcdefghi\n", 10)
	for _, c := range Chunk(long, 25) {
		if len([]rune(c)) > 25 {
			t.Fatalf("chunk too long: %q", c)
		}
	}
	joined := strings.Join(Chunk(strings.Repeat("é", 100), 30), "")
	if joined != strings.Repeat("é", 100) {
		t.Fatal("lost runes")
	}
}

type fakeCtl struct {
	mu   sync.Mutex
	sent []string
	raw  [][]byte
	ev   chan events.Event
}

func (f *fakeCtl) Sessions() []session.Info {
	return []session.Info{{ID: "s1", Dir: "/tmp", Running: true, Started: time.Now()}}
}
func (f *fakeCtl) Send(id, text string, enter bool) error {
	f.mu.Lock()
	f.sent = append(f.sent, id+":"+text)
	f.mu.Unlock()
	return nil
}
func (f *fakeCtl) Raw(id string, b []byte) error {
	f.mu.Lock()
	f.raw = append(f.raw, b)
	f.mu.Unlock()
	return nil
}
func (f *fakeCtl) Kill(string) error { return nil }
func (f *fakeCtl) Subscribe() (<-chan events.Event, func()) {
	return f.ev, func() {}
}

func TestBotEndToEnd(t *testing.T) {
	var mu sync.Mutex
	var messages []map[string]any
	served := false
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		var p map[string]any
		_ = json.Unmarshal(body, &p)
		switch {
		case strings.HasSuffix(r.URL.Path, "/getUpdates"):
			mu.Lock()
			first := !served
			served = true
			mu.Unlock()
			if first {
				io.WriteString(w, `{"ok":true,"result":[
				 {"update_id":1,"message":{"from":{"id":42},"chat":{"id":42},"text":"hola claude"}},
				 {"update_id":2,"message":{"from":{"id":666},"chat":{"id":666},"text":"hack"}},
				 {"update_id":3,"message":{"from":{"id":42},"chat":{"id":42},"text":"/slash clear"}}]}`)
				return
			}
			time.Sleep(50 * time.Millisecond)
			io.WriteString(w, `{"ok":true,"result":[]}`)
		case strings.HasSuffix(r.URL.Path, "/sendMessage"):
			mu.Lock()
			messages = append(messages, p)
			mu.Unlock()
			io.WriteString(w, `{"ok":true,"result":{}}`)
		default:
			io.WriteString(w, `{"ok":true,"result":true}`)
		}
	}))
	defer srv.Close()

	b := New(Config{Token: "x", Users: []int64{42}}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	b.api.base = srv.URL
	ctl := &fakeCtl{ev: make(chan events.Event, 4)}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go b.Run(ctx, ctl)

	ctl.ev <- events.Event{SessionID: "s1", Name: "Stop", Payload: json.RawMessage(`{"last_assistant_message":"listo"}`)}

	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		ctl.mu.Lock()
		n := len(ctl.sent)
		ctl.mu.Unlock()
		mu.Lock()
		m := len(messages)
		mu.Unlock()
		if n >= 2 && m >= 1 {
			break
		}
		time.Sleep(20 * time.Millisecond)
	}
	ctl.mu.Lock()
	defer ctl.mu.Unlock()
	if len(ctl.sent) != 2 || ctl.sent[0] != "s1:hola claude" || ctl.sent[1] != "s1:/clear" {
		t.Fatalf("sent = %v (unauthorized user must be ignored)", ctl.sent)
	}
	mu.Lock()
	defer mu.Unlock()
	if len(messages) == 0 || !strings.Contains(messages[0]["text"].(string), "listo") {
		t.Fatalf("stop not mirrored: %v", messages)
	}
	if messages[0]["reply_markup"] == nil {
		t.Fatal("expected inline buttons")
	}
}

func TestCallback(t *testing.T) {
	b := New(Config{Token: "x", Users: []int64{1}}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	ctl := &fakeCtl{}
	if got, _ := b.callback(ctl, "k:s1:esc"); got != "ok" || len(ctl.raw) != 1 || ctl.raw[0][0] != 0x1b {
		t.Fatalf("esc: %q %v", got, ctl.raw)
	}
	if got, _ := b.callback(ctl, "k:s1:clear"); got != "ok" || ctl.sent[0] != "s1:/clear" {
		t.Fatalf("clear: %q %v", got, ctl.sent)
	}
	if got, _ := b.callback(ctl, "bogus"); got != "?" {
		t.Fatal("bogus data accepted")
	}
}

func TestLoadConfig(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	t.Setenv("BC_TELEGRAM_TOKEN", "")
	if _, ok, err := LoadConfig(); ok || err != nil {
		t.Fatalf("unconfigured: %v %v", ok, err)
	}
	t.Setenv("BC_TELEGRAM_TOKEN", "tok")
	if _, _, err := LoadConfig(); err == nil {
		t.Fatal("token without users must error")
	}
	t.Setenv("BC_TELEGRAM_USERS", "1, 2")
	cfg, ok, err := LoadConfig()
	if !ok || err != nil || len(cfg.Users) != 2 {
		t.Fatalf("cfg=%+v ok=%v err=%v", cfg, ok, err)
	}
}

func TestRenderWorkflowNotice(t *testing.T) {
	e := events.Event{SessionID: "s1", Name: "bc.workflow", Payload: []byte(`{"text":"listo para tu OK","ask":true}`)}
	text, btns := render(e, false)
	if text != "[s1] listo para tu OK" || len(btns) != 1 || len(btns[0]) != 2 || btns[0][0].Data != "k:s1:approve" {
		t.Fatalf("%q %+v", text, btns)
	}
	e.Payload = []byte(`{"text":"info"}`)
	if _, btns := render(e, false); btns != nil {
		t.Fatal("informational notices have no buttons")
	}
}

func TestRenderAsk(t *testing.T) {
	ev := events.Event{SessionID: "s1", Name: askEvent,
		Payload: []byte(`{"action":"asked","question":{"id":"q3","text":"¿A o B?"}}`)}
	text, _ := render(ev, false)
	if !strings.Contains(text, "¿A o B?") || !strings.Contains(text, "/answer q3") {
		t.Fatal(text)
	}
	ev.Payload = []byte(`{"action":"asked","question":{"id":"q4","plan":"p","stage":"a","text":"x","kind":"single","options":["uno","dos"]}}`)
	text, btns := render(ev, false)
	if !strings.HasPrefix(text, "[plan p/a] ") || len(btns) != 3 || btns[0][0].Data != "q:q4:1" || btns[2][0].Data != "r:q4" {
		t.Fatalf("plan question: %q %+v", text, btns)
	}
	// The plan engine's copy of the question is not repeated.
	pn := events.Event{Name: "bc.plan", Payload: []byte(`{"plan":"p","stage":"a","text":"❓ x"}`)}
	if text, _ := render(pn, false); text != "" {
		t.Fatal("duplicate plan question:", text)
	}
	if !isQuestionID("q12") || isQuestionID("calc-ops") || isQuestionID("q") {
		t.Fatal("isQuestionID")
	}
}

func TestRenderStopManaged(t *testing.T) {
	e := events.Event{SessionID: "s1", Name: "Stop", Payload: []byte(`{"last_assistant_message":"ok"}`)}
	if _, btns := render(e, false); btns == nil {
		t.Fatal("free session: expected buttons")
	}
	if text, btns := render(e, true); btns != nil || !strings.Contains(text, "ok") {
		t.Fatalf("managed session: %q %+v", text, btns)
	}
}

func TestRenderPlanFailed(t *testing.T) {
	e := events.Event{Name: "bc.plan", Payload: []byte(`{"plan":"p1","stage":"build","status":"failed","text":"falló"}`)}
	text, btns := render(e, false)
	if text != "[plan p1/build] falló" || len(btns) != 1 || btns[0][0].Data != "p:p1:build:retry" || btns[0][1].Data != "p:p1::cancel" {
		t.Fatalf("%q %+v", text, btns)
	}
}

func TestRenderDelegate(t *testing.T) {
	e := events.Event{SessionID: "s1", Name: "bc.delegate", Payload: []byte(`{"action":"end","role":"review","backend":"claude","ok":true,"answer":"LGTM"}`)}
	if text, _ := render(e, false); !strings.Contains(text, "review") || !strings.Contains(text, "LGTM") {
		t.Fatal(text)
	}
}

type planCtl struct {
	fakeCtl
	acts    []string
	answers []string
}

func (p *planCtl) PlanList() string                        { return "" }
func (p *planCtl) PlanStatus(string) (string, error)       { return "", nil }
func (p *planCtl) PlanAnswer(string, string, string) error { return nil }
func (p *planCtl) PlanStates() []plan.State                { return nil }
func (p *planCtl) QuestionList() []ask.Question            { return []ask.Question{{ID: "q1", Text: "¿sí?"}} }
func (p *planCtl) AnswerQuestion(id, text string) error {
	p.answers = append(p.answers, id+"="+text)
	return nil
}
func (p *planCtl) PlanAction(id, act, stage, text string) (string, error) {
	p.acts = append(p.acts, strings.Join([]string{id, act, stage, text}, "|"))
	return "", nil
}

func TestPlanCommands(t *testing.T) {
	b := New(Config{Token: "x", Users: []int64{1}}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	ctl := &planCtl{}
	b.command(context.Background(), ctl, 1, "/plan p1 retry build")
	b.command(context.Background(), ctl, 1, "/plan p1 reject build falta test")
	if got := b.command(context.Background(), ctl, 1, "/plan p1 retry"); !strings.HasPrefix(got, "uso:") {
		t.Fatal(got)
	}
	if res, final := b.callback(ctl, "p:p1::cancel"); !final || res != "cancel ok" {
		t.Fatal(res, final)
	}
	if res, final := b.callback(ctl, "q:q1:2"); !final || !strings.Contains(res, "2") {
		t.Fatal(res, final)
	}
	want := []string{"p1|retry|build|", "p1|reject|build|falta test", "p1|cancel||"}
	if strings.Join(ctl.acts, ",") != strings.Join(want, ",") || ctl.answers[0] != "q1=2" {
		t.Fatalf("%v %v", ctl.acts, ctl.answers)
	}
	if items := pending(ctl); len(items) != 1 || items[0].btns == nil {
		t.Fatalf("%+v", items)
	}
}

type agentCtl struct {
	planCtl
	agents []string
}

func (a *agentCtl) StopDelegation(id string) error {
	a.agents = append(a.agents, id+"|stop")
	return nil
}
func (a *agentCtl) SwitchDelegation(id string, to workflow.AgentSpec) error {
	a.agents = append(a.agents, id+"|"+to.Backend+"/"+to.Model)
	return nil
}

func TestStallCommands(t *testing.T) {
	b := New(Config{Token: "x", Users: []int64{1}}, slog.New(slog.NewTextHandler(io.Discard, nil)))
	ctl := &agentCtl{}
	ctx := context.Background()
	b.command(ctx, ctl, 1, "/plan p1 cancel build")
	b.command(ctx, ctl, 1, "/plan p1 switch build backend=codex model=gpt")
	if got := b.command(ctx, ctl, 1, "/plan p1 switch build color=red"); !strings.Contains(got, "desconocida") {
		t.Fatal(got)
	}
	want := []string{"p1|cancel|build|", `p1|switch|build|{"backend":"codex","model":"gpt"}`}
	if strings.Join(ctl.acts, "\n") != strings.Join(want, "\n") {
		t.Fatalf("%q", ctl.acts)
	}
	b.command(ctx, ctl, 1, "/agent wf-1 switch codex gpt")
	if res, final := b.callback(ctl, "a:wf-2:stop"); res != "detenido" || !final {
		t.Fatal(res)
	}
	if res, _ := b.callback(ctl, "a:wf-3:sw:claude"); !strings.Contains(res, "claude") {
		t.Fatal(res)
	}
	if strings.Join(ctl.agents, ",") != "wf-1|codex/gpt,wf-2|stop,wf-3|claude/" {
		t.Fatalf("%q", ctl.agents)
	}
}
