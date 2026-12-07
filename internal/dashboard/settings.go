package dashboard

import (
	"net/http"

	"github.com/tomasweigenast/better-code/internal/globalcfg"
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

// ProjectSettings is a project's workflow config as YAML.
type ProjectSettings struct {
	Root string `json:"root"`
	Name string `json:"name"`
	Path string `json:"path"`
	YAML string `json:"yaml"`
	// Stored is false when the project has no config file yet (defaults shown).
	Stored bool `json:"stored"`
}

// FileSettings is a YAML file edited as text.
type FileSettings struct {
	Path string `json:"path"`
	YAML string `json:"yaml"`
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
	SaveProjectSettings(root, yaml string) error
	BackendSettings() (FileSettings, error)
	SaveBackendSettings(yaml string) error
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
			Root string `json:"root"`
			YAML string `json:"yaml"`
		}
		if err := decode(r, &req); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SaveProjectSettings(req.Root, req.YAML))
	})
	mux.HandleFunc("GET /api/settings/backends", func(w http.ResponseWriter, r *http.Request) {
		f, err := s.b.BackendSettings()
		if err != nil {
			httpError(w, http.StatusInternalServerError, err.Error())
			return
		}
		writeJSON(w, http.StatusOK, f)
	})
	mux.HandleFunc("PUT /api/settings/backends", func(w http.ResponseWriter, r *http.Request) {
		var req struct {
			YAML string `json:"yaml"`
		}
		if err := decode(r, &req); err != nil {
			httpError(w, http.StatusBadRequest, err.Error())
			return
		}
		save(w, s.b.SaveBackendSettings(req.YAML))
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
