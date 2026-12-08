package dashboard

import (
	"net/http"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/workflow"
)

// PromptSetting is one configurable prompt with its effective value.
type PromptSetting struct {
	Key         string   `json:"key"`
	Description string   `json:"description"`
	Vars        []string `json:"vars,omitempty"`
	Default     string   `json:"default"`
	Value       string   `json:"value"`  // effective template
	Custom      bool     `json:"custom"` // overridden in prompts.yml
}

// ProjectConfig is the part of a project's workflow config the dashboard
// edits. Steps always holds the effective steps (legacy pipeline + checks
// are converted).
type ProjectConfig struct {
	Steps           []workflow.Group   `json:"steps"`
	OnDone          string             `json:"on_done"`
	AfterApproval   []string           `json:"after_approval"`
	Hold            []string           `json:"hold"`
	MaxReviewRounds int                `json:"max_review_rounds"`
	CommitPrompt    string             `json:"commit_prompt"`
	ReadGuard       workflow.ReadGuard `json:"read_guard"`
	Compact         *workflow.Compact  `json:"compact,omitempty"`
}

// ProjectSettings is a project's workflow config.
type ProjectSettings struct {
	Root     string        `json:"root"`
	Name     string        `json:"name"`
	Path     string        `json:"path"`
	Config   ProjectConfig `json:"config"`
	Defaults ProjectConfig `json:"defaults"`
	// Stored is false when the project has no config file yet (defaults shown).
	Stored bool `json:"stored"`
}

// BackendEntry is one configured CLI backend.
type BackendEntry struct {
	Name string         `json:"name"`
	Spec agent.ExecSpec `json:"spec"`
	// Installed reports whether Command is found in the daemon's PATH.
	Installed bool `json:"installed"`
}

// BackendsSettings is the backends file of a scope: global ("") or a project root.
type BackendsSettings struct {
	Scope    string         `json:"scope"`
	Path     string         `json:"path"`
	Exists   bool           `json:"exists"`
	Backends []BackendEntry `json:"backends"`
	// Inherited are the global backends a project scope sees (and may override).
	Inherited []BackendEntry `json:"inherited"`
	Presets   []BackendEntry `json:"presets"`
}

// TelegramSettings never carries the token, only whether one is set.
type TelegramSettings struct {
	Path     string  `json:"path"`
	Users    []int64 `json:"users"`
	TokenSet bool    `json:"token_set"`
	// FromEnv means BC_TELEGRAM_TOKEN overrides the file.
	FromEnv bool `json:"from_env"`
}

// Settings is the configuration the dashboard can read and change.
type Settings interface {
	GlobalSettings() (globalcfg.Config, string, error) // config and its path
	SaveGlobalSettings(globalcfg.Config) error
	PromptSettings() ([]PromptSetting, string)
	SavePrompt(key, text string) error
	ResetPrompt(key string) error
	ProjectSettings() ([]ProjectSettings, error)
	SaveProjectSettings(root string, cfg ProjectConfig) error
	// ResetProjectSettings deletes the project's config (back to defaults).
	ResetProjectSettings(root string) error
	BackendSettings(scope string) (BackendsSettings, error)
	// SaveBackendSettings replaces every backend of the scope.
	SaveBackendSettings(scope string, specs map[string]agent.ExecSpec) error
	TelegramSettings() (TelegramSettings, error)
	// SaveTelegramSettings stores users; an empty token keeps the current one.
	SaveTelegramSettings(users []int64, token string) error
}

func (s *Server) settingsRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/settings/global", func(w http.ResponseWriter, r *http.Request) {
		cfg, path, err := s.b.GlobalSettings()
		if err != nil {
			httpError(w, http.StatusInternalServerError, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"config": cfg, "path": path, "running": s.cfg})
	})
	mux.HandleFunc("PUT /api/settings/global", func(w http.ResponseWriter, r *http.Request) {
		var cfg globalcfg.Config
		if err := decode(r, &cfg); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SaveGlobalSettings(cfg))
	})
	mux.HandleFunc("GET /api/settings/prompts", func(w http.ResponseWriter, r *http.Request) {
		list, path := s.b.PromptSettings()
		writeJSON(w, http.StatusOK, map[string]any{"prompts": list, "path": path})
	})
	mux.HandleFunc("PUT /api/settings/prompts/{key}", func(w http.ResponseWriter, r *http.Request) {
		var req struct {
			Text string `json:"text"`
		}
		if err := decode(r, &req); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SavePrompt(r.PathValue("key"), req.Text))
	})
	mux.HandleFunc("DELETE /api/settings/prompts/{key}", func(w http.ResponseWriter, r *http.Request) {
		save(w, s.b.ResetPrompt(r.PathValue("key")))
	})
	mux.HandleFunc("GET /api/settings/projects", func(w http.ResponseWriter, r *http.Request) {
		list, err := s.b.ProjectSettings()
		if err != nil {
			httpError(w, http.StatusInternalServerError, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, map[string]any{"projects": list})
	})
	mux.HandleFunc("PUT /api/settings/projects", func(w http.ResponseWriter, r *http.Request) {
		var req struct {
			Root   string        `json:"root"`
			Config ProjectConfig `json:"config"`
		}
		if err := decode(r, &req); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SaveProjectSettings(req.Root, req.Config))
	})
	mux.HandleFunc("DELETE /api/settings/projects", func(w http.ResponseWriter, r *http.Request) {
		save(w, s.b.ResetProjectSettings(r.URL.Query().Get("root")))
	})
	mux.HandleFunc("GET /api/settings/backends", func(w http.ResponseWriter, r *http.Request) {
		f, err := s.b.BackendSettings(r.URL.Query().Get("scope"))
		if err != nil {
			httpError(w, http.StatusInternalServerError, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, f)
	})
	mux.HandleFunc("PUT /api/settings/backends", func(w http.ResponseWriter, r *http.Request) {
		var req struct {
			Scope    string                    `json:"scope"`
			Backends map[string]agent.ExecSpec `json:"backends"`
		}
		if err := decode(r, &req); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SaveBackendSettings(req.Scope, req.Backends))
	})
	mux.HandleFunc("GET /api/settings/telegram", func(w http.ResponseWriter, r *http.Request) {
		t, err := s.b.TelegramSettings()
		if err != nil {
			httpError(w, http.StatusInternalServerError, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, t)
	})
	mux.HandleFunc("PUT /api/settings/telegram", func(w http.ResponseWriter, r *http.Request) {
		var req struct {
			Users []int64 `json:"users"`
			Token string  `json:"token"`
		}
		if err := decode(r, &req); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SaveTelegramSettings(req.Users, req.Token))
	})
}

// save answers a settings write: 200 {ok} or 400 with the validation error.
func save(w http.ResponseWriter, err error) {
	if err != nil {
		httpError(w, http.StatusBadRequest, err.Error())
		return
	}
	writeJSON(w, http.StatusOK, map[string]bool{"ok": true})
}
