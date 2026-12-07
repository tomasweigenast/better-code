package telegram

import (
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/events"
)

func TestRenderPermissionRequest(t *testing.T) {
	e := events.Event{SessionID: "s1", Name: "PermissionRequest",
		Payload: []byte(`{"tool_name":"Bash","tool_input":{"command":"rm -rf build"},"permission_suggestions":[{"type":"addRules"}]}`)}
	text, btns := render(e, false)
	if text != "[s1] 🔐 Claude pide permiso: Bash `rm -rf build`" || len(btns) != 1 || len(btns[0]) != 3 || btns[0][1].Data != "k:s1:always" {
		t.Fatalf("%q %+v", text, btns)
	}
	// The generic notification for the same dialog is suppressed.
	n := events.Event{SessionID: "s1", Name: "Notification", Payload: []byte(`{"message":"Claude needs your permission","bc_duplicate":true}`)}
	if text, _ := render(n, false); text != "" {
		t.Fatal("duplicate notification:", text)
	}
	n.Payload = []byte(`{"message":"Claude needs your permission"}`)
	if text, _ := render(n, false); text == "" {
		t.Fatal("a lone notification is still shown")
	}
}

func TestRenderStopDiffAndAlerts(t *testing.T) {
	e := events.Event{SessionID: "s1", Name: "Stop", Payload: []byte(`{"last_assistant_message":"ok","bc_diff":{"files":2,"added":5,"removed":1}}`)}
	if text, _ := render(e, true); !strings.HasPrefix(text, "[s1] ✅ turno terminado · 2 archivos +5 −1") {
		t.Fatal(text)
	}
	a := events.Event{SessionID: "s1", Name: "bc.alert", Payload: []byte(`{"session":"s1","kind":"stuck","text":"no activity for 10m"}`)}
	if text, btns := render(a, false); !strings.Contains(text, "trabada") || len(btns) != 1 {
		t.Fatal(text, btns)
	}
}
