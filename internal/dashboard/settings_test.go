package dashboard

import (
	"encoding/json"
	"errors"
	"net/http"
	"strings"
	"testing"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
)

// fakeSettings is an in-memory Settings for the fake backend.
type fakeSettings struct {
	global   globalcfg.Config
	prompts  map[string]string
	project  map[string]string
	backends string
	tgUsers  []int64
	tgToken  string
}

func (f *fake) settings() *fakeSettings {
	if f.cfg == nil {
		f.cfg = &fakeSettings{global: globalcfg.Default(), prompts: map[string]string{}, project: map[string]string{"/repo": "on_done: ask\n"}}
	}
	return f.cfg
}

func (f *fake) GlobalSettings() (globalcfg.Config, string, error) {
	return f.settings().global, "/home/config.yml", nil
}
func (f *fake) SaveGlobalSettings(c globalcfg.Config) error {
	if err := c.Validate(); err != nil {
		return err
	}
	f.settings().global = c
	return nil
}
func (f *fake) PromptSettings() ([]PromptSetting, string) {
	v, custom := f.settings().prompts["plan.merge"]
	if !custom {
		v = "default"
	}
	return []PromptSetting{{Key: "plan.merge", Default: "default", Value: v, Custom: custom}}, "/home/prompts.yml"
}
func (f *fake) SavePrompt(key, text string) error {
	if strings.Contains(text, "{{.Nope}}") {
		return errors.New("map has no entry for key \"Nope\"")
	}
	f.settings().prompts[key] = text
	return nil
}
func (f *fake) ResetPrompt(key string) error { delete(f.settings().prompts, key); return nil }
func (f *fake) ProjectSettings() ([]ProjectSettings, error) {
	var out []ProjectSettings
	for root, y := range f.settings().project {
		out = append(out, ProjectSettings{Root: root, Name: "repo", YAML: y, Stored: true})
	}
	return out, nil
}
func (f *fake) SaveProjectSettings(root, y string) error {
	if strings.Contains(y, "bogus") {
		return errors.New("config: field bogus not found")
	}
	f.settings().project[root] = y
	return nil
}
func (f *fake) BackendSettings() (FileSettings, error) {
	return FileSettings{Path: "/home/backends.yml", YAML: f.settings().backends}, nil
}
func (f *fake) SaveBackendSettings(y string) error { f.settings().backends = y; return nil }
func (f *fake) TelegramSettings() (TelegramSettings, error) {
	s := f.settings()
	return TelegramSettings{Users: s.tgUsers, TokenSet: s.tgToken != ""}, nil
}
func (f *fake) SaveTelegramSettings(users []int64, token string) error {
	s := f.settings()
	s.tgUsers = users
	if token != "" {
		s.tgToken = token
	}
	return nil
}

func do(t *testing.T, method, url, body string, xbc bool) (*http.Response, map[string]any) {
	t.Helper()
	req, _ := http.NewRequest(method, url, strings.NewReader(body))
	if xbc {
		req.Header.Set("X-BC", "1")
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	defer resp.Body.Close()
	var m map[string]any
	_ = json.NewDecoder(resp.Body).Decode(&m)
	return resp, m
}

func TestSettingsAPI(t *testing.T) {
	f := newFake()
	ts := newServer(t, f)

	// Writes need X-BC.
	if resp, _ := do(t, "PUT", ts.URL+"/api/settings/global", `{}`, false); resp.StatusCode != http.StatusForbidden {
		t.Fatal("PUT without X-BC:", resp.StatusCode)
	}
	// Global: invalid port is rejected with the validation error, valid saved.
	if resp, m := do(t, "PUT", ts.URL+"/api/settings/global", `{"dashboard":{"enabled":true,"port":70000,"bind":"127.0.0.1"}}`, true); resp.StatusCode != 400 || m["error"] == nil {
		t.Fatal("bad port accepted", resp.StatusCode, m)
	}
	if resp, _ := do(t, "PUT", ts.URL+"/api/settings/global", `{"dashboard":{"enabled":false,"port":8000,"bind":"127.0.0.1"}}`, true); resp.StatusCode != 200 {
		t.Fatal(resp.StatusCode)
	}
	if _, m := do(t, "GET", ts.URL+"/api/settings/global", "", false); m["config"].(map[string]any)["dashboard"].(map[string]any)["port"] != 8000.0 {
		t.Fatal(m)
	}
	// Prompts: save, reject bad template, reset.
	if resp, m := do(t, "PUT", ts.URL+"/api/settings/prompts/plan.merge", `{"text":"{{.Nope}}"}`, true); resp.StatusCode != 400 || !strings.Contains(m["error"].(string), "Nope") {
		t.Fatal(resp.StatusCode, m)
	}
	do(t, "PUT", ts.URL+"/api/settings/prompts/plan.merge", `{"text":"mergeá {{.Plan}}"}`, true)
	if _, m := do(t, "GET", ts.URL+"/api/settings/prompts", "", false); !m["prompts"].([]any)[0].(map[string]any)["custom"].(bool) {
		t.Fatal(m)
	}
	do(t, "DELETE", ts.URL+"/api/settings/prompts/plan.merge", "", true)
	if f.cfg.prompts["plan.merge"] != "" {
		t.Fatal("reset failed")
	}
	// Projects.
	if resp, _ := do(t, "PUT", ts.URL+"/api/settings/projects", `{"root":"/repo","yaml":"bogus: 1"}`, true); resp.StatusCode != 400 {
		t.Fatal("invalid project config accepted")
	}
	do(t, "PUT", ts.URL+"/api/settings/projects", `{"root":"/repo","yaml":"on_done: auto\n"}`, true)
	if f.cfg.project["/repo"] != "on_done: auto\n" {
		t.Fatal(f.cfg.project)
	}
	// Backends.
	do(t, "PUT", ts.URL+"/api/settings/backends", `{"yaml":"backends: {}\n"}`, true)
	if _, m := do(t, "GET", ts.URL+"/api/settings/backends", "", false); m["yaml"] != "backends: {}\n" {
		t.Fatal(m)
	}
	// Telegram: the token is write-only.
	do(t, "PUT", ts.URL+"/api/settings/telegram", `{"users":[42],"token":"1:secret"}`, true)
	resp, m := do(t, "GET", ts.URL+"/api/settings/telegram", "", false)
	if resp.StatusCode != 200 || m["token_set"] != true {
		t.Fatal(m)
	}
	for k, v := range m {
		if s, ok := v.(string); ok && strings.Contains(s, "secret") || k == "token" {
			t.Fatal("token leaked:", m)
		}
	}
}

func TestPlanAnswerAction(t *testing.T) {
	f := newFake()
	ts := newServer(t, f)
	if resp := post(t, ts.URL+"/api/plans/p/answer", `{"stage":"c","text":"a primero"}`); resp.StatusCode != 200 {
		t.Fatal(resp.StatusCode)
	}
	if f.actions[len(f.actions)-1] != "plan:p:answer:c" {
		t.Fatal(f.actions)
	}
}
