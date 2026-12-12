package configui

import (
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

func press(m wizard, keys ...Key) {
	for _, k := range keys {
		m.Key(k)
	}
}

var (
	up    = Key{Kind: KUp}
	down  = Key{Kind: KDown}
	enter = Key{Kind: KEnter}
	space = Key{Kind: KRune, Rune: ' '}
)

func TestParseKeys(t *testing.T) {
	got := ParseKeys([]byte("\x1b[A\x1b[B\x1b[D\r \x7fa\x03\x1b"))
	want := []KeyKind{KUp, KDown, KLeft, KEnter, KRune, KBackspace, KRune, KCtrlC, KEsc}
	if len(got) != len(want) {
		t.Fatalf("%+v", got)
	}
	for i := range want {
		if got[i].Kind != want[i] {
			t.Fatalf("key %d: %+v want %v", i, got[i], want[i])
		}
	}
	if k := ParseKeys([]byte("é")); len(k) != 1 || k[0].Rune != 'é' {
		t.Fatalf("utf8: %+v", k)
	}
}

func TestWizardDefaultsRoundTrip(t *testing.T) {
	m := NewModel(workflow.Default())
	for i := 0; i < 6; i++ {
		press(m, enter)
	}
	press(m, enter) // summary
	if !m.Done() || m.Cancelled() {
		t.Fatal("should be done")
	}
	got, err := m.Config()
	want := workflow.Default()
	if err != nil || got.OnDone != want.OnDone || len(got.Pipeline) != 2 || len(got.AfterApproval) != 3 || len(got.Hold) != 3 || got.Limits != want.Limits {
		t.Fatalf("%+v %v", got, err)
	}
}

func TestWizardEdits(t *testing.T) {
	m := NewModel(workflow.Default())
	press(m, space)                                                     // pipeline: toggle review off
	press(m, enter, down, enter)                                        // on_done -> auto
	press(m, enter, enter)                                              // after_approval, hold unchanged
	press(m, Key{Kind: KBackspace}, Key{Kind: KRune, Rune: '5'}, enter) // rounds 5
	for _, r := range "hacé commit" {
		press(m, Key{Kind: KRune, Rune: r})
	}
	press(m, enter, enter)
	cfg, err := m.Config()
	if err != nil || !m.Done() {
		t.Fatal(err, m.Done())
	}
	if len(cfg.Pipeline) != 1 || cfg.Pipeline[0] != "tests" || cfg.OnDone != workflow.OnDoneAuto ||
		cfg.Limits.MaxReviewRounds != 5 || cfg.CommitPrompt != "hacé commit" {
		t.Fatalf("%+v", cfg)
	}
}

func TestWizardNavigationAndCancel(t *testing.T) {
	m := NewModel(workflow.Default())
	press(m, Key{Kind: KLeft}, enter, Key{Kind: KLeft})
	if m.idx != 0 {
		t.Fatal("left goes back, clamped at 0:", m.idx)
	}
	for i := 0; i < 4; i++ {
		press(m, enter)
	}
	// rounds field: empty input must not advance
	press(m, Key{Kind: KBackspace}, enter)
	if m.idx != 4 || m.err == "" {
		t.Fatalf("empty number must be rejected: idx=%d err=%q", m.idx, m.err)
	}
	press(m, Key{Kind: KEsc})
	if !m.Cancelled() || !m.Done() {
		t.Fatal("esc cancels")
	}
}

func TestView(t *testing.T) {
	m := NewModel(workflow.Default())
	v := m.View()
	if !strings.Contains(v, "[x] review") || !strings.HasSuffix(strings.SplitAfter(v, "\r\n")[0], "\r\n") {
		t.Fatal(v)
	}
	for i := 0; i < 6; i++ {
		press(m, enter)
	}
	if !strings.Contains(m.View(), "Resumen") {
		t.Fatal("summary view")
	}
}

func TestGlobalWizard(t *testing.T) {
	m := NewGlobalModel(globalcfg.Default())
	press(m, enter) // dashboard: yes
	for range 4 {
		press(m, Key{Kind: KBackspace})
	}
	press(m, Key{Kind: KRune, Rune: '9'}, Key{Kind: KRune, Rune: '0'}, enter)
	press(m, down, enter) // stalled agents: fallback
	press(m, enter)       // summary
	if !m.Done() || m.Cancelled() {
		t.Fatal("should be done")
	}
	got, err := m.Config()
	if err != nil || !got.Dashboard.Enabled || got.Dashboard.Port != 90 || got.OnAgentStall != "fallback" {
		t.Fatalf("%+v %v", got, err)
	}

	m = NewGlobalModel(globalcfg.Default())
	press(m, down, enter)
	press(m, Key{Kind: KBackspace}, Key{Kind: KBackspace}, Key{Kind: KBackspace}, Key{Kind: KBackspace})
	press(m, Key{Kind: KRune, Rune: '0'}, enter, enter, enter) // port 0 is invalid
	if m.Done() {
		t.Fatal("port 0 must not save")
	}
	if got, _ := m.Config(); got.Dashboard.Enabled {
		t.Fatal("dashboard should be off")
	}
}
