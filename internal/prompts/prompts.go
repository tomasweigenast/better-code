// Package prompts holds every prompt bc sends to an agent (role system
// prompts, workflow and plan instructions, hook messages). Each prompt is a
// text/template with a default; overrides live in prompts.yml (see Use) and
// can be edited by hand or from the dashboard.
package prompts

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"text/template"
	"time"

	"gopkg.in/yaml.v3"
)

// Prompt describes one configurable prompt.
type Prompt struct {
	Key         string   `json:"key"`
	Description string   `json:"description"`
	Vars        []string `json:"vars,omitempty"` // template fields: {{.Name}}
	Default     string   `json:"default"`
}

var (
	mu        sync.Mutex
	path      string            // prompts.yml; "" means defaults only
	overrides map[string]string // key -> template text
	modTime   time.Time
	size      int64
)

// Use sets the overrides file. Without it only the defaults apply (tests).
// The file is re-read whenever it changes.
func Use(p string) {
	mu.Lock()
	defer mu.Unlock()
	path, overrides, modTime, size = p, nil, time.Time{}, 0
}

// Path returns the overrides file set by Use.
func Path() string {
	mu.Lock()
	defer mu.Unlock()
	return path
}

// List returns every prompt, sorted by key.
func List() []Prompt {
	out := make([]Prompt, 0, len(registry))
	for _, p := range registry {
		out = append(out, p)
	}
	sort.Slice(out, func(i, j int) bool { return out[i].Key < out[j].Key })
	return out
}

// Get returns the prompt with key.
func Get(key string) (Prompt, bool) {
	p, ok := registry[key]
	return p, ok
}

// Overrides returns a copy of the current overrides.
func Overrides() map[string]string {
	mu.Lock()
	defer mu.Unlock()
	reload()
	out := make(map[string]string, len(overrides))
	for k, v := range overrides {
		out[k] = v
	}
	return out
}

// reload re-reads the file if it changed. Must be called with mu held.
func reload() {
	if path == "" {
		return
	}
	fi, err := os.Stat(path)
	if err != nil {
		overrides, modTime, size = nil, time.Time{}, 0
		return
	}
	if overrides != nil && fi.ModTime().Equal(modTime) && fi.Size() == size {
		return
	}
	m, err := readFile(path)
	if err != nil {
		// A broken file keeps the defaults; the dashboard/Set report errors.
		m = map[string]string{}
	}
	overrides, modTime, size = m, fi.ModTime(), fi.Size()
}

func readFile(p string) (map[string]string, error) {
	b, err := os.ReadFile(p)
	if err != nil {
		return nil, err
	}
	m := map[string]string{}
	if err := yaml.Unmarshal(b, &m); err != nil && !errors.Is(err, io.EOF) {
		return nil, fmt.Errorf("%s: %w", p, err)
	}
	return m, nil
}

// Text returns the effective template text of key (override or default).
func Text(key string) string {
	mu.Lock()
	reload()
	t, ok := overrides[key]
	mu.Unlock()
	if ok && strings.TrimSpace(t) != "" {
		return t
	}
	return registry[key].Default
}

// Render executes the prompt key with data. An override that fails to parse
// or execute falls back to the default. Unknown keys panic (programming error).
func Render(key string, data map[string]any) string {
	p, ok := registry[key]
	if !ok {
		panic("prompts: unknown key " + key)
	}
	full := make(map[string]any, len(p.Vars))
	for _, v := range p.Vars {
		full[v] = ""
	}
	for k, v := range data {
		full[k] = v
	}
	data = full
	if t := Text(key); t != p.Default {
		if s, err := execute(t, data); err == nil {
			return s
		}
	}
	s, err := execute(p.Default, data)
	if err != nil {
		panic(fmt.Sprintf("prompts: default %s: %v", key, err))
	}
	return s
}

func execute(text string, data map[string]any) (string, error) {
	t, err := template.New("p").Option("missingkey=zero").Parse(text)
	if err != nil {
		return "", err
	}
	var b bytes.Buffer
	if err := t.Execute(&b, data); err != nil {
		return "", err
	}
	return strings.TrimSpace(b.String()), nil
}

// Validate parses text as the template of key and executes it with sample
// data; unknown fields are errors.
func Validate(key, text string) error {
	p, ok := registry[key]
	if !ok {
		return fmt.Errorf("unknown prompt %q", key)
	}
	if strings.TrimSpace(text) == "" {
		return fmt.Errorf("%s: empty prompt", key)
	}
	t, err := template.New(key).Option("missingkey=error").Parse(text)
	if err != nil {
		return err
	}
	sample := map[string]any{}
	for _, v := range p.Vars {
		sample[v] = "x"
	}
	if err := t.Execute(io.Discard, sample); err != nil {
		return fmt.Errorf("%v (available: %s)", err, varList(p.Vars))
	}
	return nil
}

func varList(vs []string) string {
	if len(vs) == 0 {
		return "none"
	}
	out := make([]string, len(vs))
	for i, v := range vs {
		out[i] = "{{." + v + "}}"
	}
	return strings.Join(out, ", ")
}

// Set validates and stores an override for key.
func Set(key, text string) error {
	if err := Validate(key, text); err != nil {
		return err
	}
	return update(func(m map[string]string) { m[key] = text })
}

// Reset removes the override of key.
func Reset(key string) error {
	if _, ok := registry[key]; !ok {
		return fmt.Errorf("unknown prompt %q", key)
	}
	return update(func(m map[string]string) { delete(m, key) })
}

func update(f func(map[string]string)) error {
	mu.Lock()
	defer mu.Unlock()
	if path == "" {
		return errors.New("prompts: no overrides file configured")
	}
	m, err := readFile(path)
	if err != nil {
		if !os.IsNotExist(err) {
			return err
		}
		m = map[string]string{}
	}
	f(m)
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	var b []byte
	if len(m) > 0 {
		if b, err = yaml.Marshal(m); err != nil {
			return err
		}
	}
	tmp := path + ".tmp"
	if err := os.WriteFile(tmp, b, 0o600); err != nil {
		return err
	}
	if err := os.Rename(tmp, path); err != nil {
		return err
	}
	overrides = nil // force reload
	return nil
}
