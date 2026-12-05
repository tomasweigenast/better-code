package workflow

import (
	"crypto/sha256"
	"encoding/hex"
	"os"
	"path/filepath"
	"sort"

	"gopkg.in/yaml.v3"
)

// Store keeps per-project state (config and prompt queue) under Home, so
// nothing is ever written inside the repositories.
//
//	<Home>/projects/<name>-<hash>/{config.yml, dir, queue/}
type Store struct{ Home string }

// canonical resolves root to an absolute, symlink-free path.
func canonical(root string) string {
	abs, err := filepath.Abs(root)
	if err != nil {
		return root
	}
	if r, err := filepath.EvalSymlinks(abs); err == nil {
		return r
	}
	return abs
}

// ProjectDir is the state directory of the project at root.
func (s Store) ProjectDir(root string) string {
	root = canonical(root)
	sum := sha256.Sum256([]byte(root))
	return filepath.Join(s.Home, "projects", filepath.Base(root)+"-"+hex.EncodeToString(sum[:4]))
}

// ConfigPath is the project's config file.
func (s Store) ConfigPath(root string) string {
	return filepath.Join(s.ProjectDir(root), "config.yml")
}

// Exists reports whether the project has been configured.
func (s Store) Exists(root string) bool {
	_, err := os.Stat(s.ConfigPath(root))
	return err == nil
}

// Load returns the project's config, or the defaults when it has none.
func (s Store) Load(root string) (Config, error) {
	b, err := os.ReadFile(s.ConfigPath(root))
	if os.IsNotExist(err) {
		return Default(), nil
	}
	if err != nil {
		return Default(), err
	}
	return Parse(b)
}

// Save validates and writes the project's config.
func (s Store) Save(root string, cfg Config) error {
	if err := cfg.Validate(); err != nil {
		return err
	}
	dir := s.ProjectDir(root)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	b, err := yaml.Marshal(cfg)
	if err != nil {
		return err
	}
	if err := os.WriteFile(filepath.Join(dir, "dir"), []byte(canonical(root)+"\n"), 0o600); err != nil {
		return err
	}
	return os.WriteFile(s.ConfigPath(root), b, 0o600)
}

// Queue is the project's prompt queue.
func (s Store) Queue(root string) Queue {
	return Queue{Dir: filepath.Join(s.ProjectDir(root), "queue")}
}

// Projects lists the project directories that have a config, sorted.
func (s Store) Projects() ([]string, error) {
	ents, err := os.ReadDir(filepath.Join(s.Home, "projects"))
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var out []string
	for _, e := range ents {
		b, err := os.ReadFile(filepath.Join(s.Home, "projects", e.Name(), "dir"))
		if err != nil {
			continue
		}
		out = append(out, string(trimNL(b)))
	}
	sort.Strings(out)
	return out, nil
}

func trimNL(b []byte) []byte {
	for len(b) > 0 && (b[len(b)-1] == '\n' || b[len(b)-1] == '\r') {
		b = b[:len(b)-1]
	}
	return b
}
