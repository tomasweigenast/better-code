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

	"github.com/tomasweigenast/better-code/internal/events"
	"github.com/tomasweigenast/better-code/internal/session"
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
	if got := b.callback(ctl, "k:s1:esc"); got != "ok" || len(ctl.raw) != 1 || ctl.raw[0][0] != 0x1b {
		t.Fatalf("esc: %q %v", got, ctl.raw)
	}
	if got := b.callback(ctl, "k:s1:clear"); got != "ok" || ctl.sent[0] != "s1:/clear" {
		t.Fatalf("clear: %q %v", got, ctl.sent)
	}
	if b.callback(ctl, "bogus") != "?" {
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
	text, btns := render(e)
	if text != "[s1] listo para tu OK" || len(btns) != 1 || len(btns[0]) != 2 || btns[0][0].Data != "k:s1:approve" {
		t.Fatalf("%q %+v", text, btns)
	}
	e.Payload = []byte(`{"text":"info"}`)
	if _, btns := render(e); btns != nil {
		t.Fatal("informational notices have no buttons")
	}
}

func TestRenderAsk(t *testing.T) {
	ev := events.Event{SessionID: "s1", Name: askEvent,
		Payload: []byte(`{"action":"asked","question":{"id":"q3","text":"¿A o B?"}}`)}
	text, _ := render(ev)
	if !strings.Contains(text, "¿A o B?") || !strings.Contains(text, "/answer q3") {
		t.Fatal(text)
	}
	ev.Payload = []byte(`{"action":"asked","question":{"id":"q4","plan":"p","text":"x"}}`)
	if text, _ := render(ev); text != "" {
		t.Fatal("plan questions come as plan notices:", text)
	}
	if !isQuestionID("q12") || isQuestionID("calc-ops") || isQuestionID("q") {
		t.Fatal("isQuestionID")
	}
}
