package workflow

import (
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
	"time"
)

// Queue is a directory of prompt files (*.md), consumed in name order. A
// consumed prompt is moved to done/.
type Queue struct{ Dir string }

var slugRe = regexp.MustCompile(`[^a-z0-9]+`)

// Add stores a prompt and returns the file name.
func (q Queue) Add(text string) (string, error) {
	text = strings.TrimSpace(text)
	if text == "" {
		return "", fmt.Errorf("empty prompt")
	}
	if err := os.MkdirAll(q.Dir, 0o755); err != nil {
		return "", err
	}
	first, _, _ := strings.Cut(text, "\n")
	slug := strings.Trim(slugRe.ReplaceAllString(strings.ToLower(first), "-"), "-")
	if len(slug) > 40 {
		slug = strings.Trim(slug[:40], "-")
	}
	if slug == "" {
		slug = "prompt"
	}
	base := time.Now().Format("20060102-150405.000000000") + "-" + slug
	name := base + ".md"
	for i := 2; ; i++ {
		f, err := os.OpenFile(filepath.Join(q.Dir, name), os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o644)
		if err == nil {
			_, werr := f.WriteString(text + "\n")
			if cerr := f.Close(); werr == nil {
				werr = cerr
			}
			return name, werr
		}
		if !os.IsExist(err) {
			return "", err
		}
		name = fmt.Sprintf("%s-%d.md", base, i)
	}
}

// List returns the pending prompt file names in order.
func (q Queue) List() ([]string, error) {
	ents, err := os.ReadDir(q.Dir)
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	var names []string
	for _, e := range ents {
		if !e.IsDir() && strings.HasSuffix(e.Name(), ".md") {
			names = append(names, e.Name())
		}
	}
	sort.Strings(names)
	return names, nil
}

// Pop returns the next prompt and moves it to done/. ok is false when empty.
func (q Queue) Pop() (name, text string, ok bool, err error) {
	names, err := q.List()
	if err != nil || len(names) == 0 {
		return "", "", false, err
	}
	name = names[0]
	b, err := os.ReadFile(filepath.Join(q.Dir, name))
	if err != nil {
		return "", "", false, err
	}
	done := filepath.Join(q.Dir, "done")
	if err := os.MkdirAll(done, 0o755); err != nil {
		return "", "", false, err
	}
	if err := os.Rename(filepath.Join(q.Dir, name), filepath.Join(done, name)); err != nil {
		return "", "", false, err
	}
	return name, strings.TrimSpace(string(b)), true, nil
}
