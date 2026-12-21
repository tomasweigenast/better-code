package memory

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

// local is the state bc keeps next to engram, per project: the sidecar
// (pins and a revision counter), the proposal queue and the read-only
// snapshot that sandboxed agents read. It lives under <home>/memory/<key>/.
//
// Callers hold Service.mu.
type local struct {
	dir string
}

// meta is the sidecar: what engram does not store for bc.
type meta struct {
	// Rev changes on every write; the LLM recall cache is keyed by it.
	Rev    int64   `json:"rev"`
	Pinned []int64 `json:"pinned,omitempty"`
}

func (l local) metaPath() string      { return filepath.Join(l.dir, "meta.json") }
func (l local) proposalsPath() string { return filepath.Join(l.dir, "proposals.jsonl") }

// SnapshotPath is the read-only copy of a project's memories that sandboxed
// agents can read when they cannot reach the daemon.
func SnapshotPath(home string, p Project) string {
	return filepath.Join(p.Dir(home), "memory.jsonl")
}

func (l local) readMeta() (meta, error) {
	var m meta
	b, err := os.ReadFile(l.metaPath())
	if os.IsNotExist(err) {
		return m, nil
	}
	if err != nil {
		return m, err
	}
	return m, json.Unmarshal(b, &m)
}

func (l local) writeMeta(m meta) error {
	b, err := json.Marshal(m)
	if err != nil {
		return err
	}
	return writeAtomic(l.metaPath(), append(b, '\n'))
}

// pinnedSet returns the pinned ids of the sidecar.
func (l local) pinnedSet() (map[int64]bool, error) {
	m, err := l.readMeta()
	set := map[int64]bool{}
	for _, id := range m.Pinned {
		set[id] = true
	}
	return set, err
}

// bump increments the revision and applies change to the sidecar.
func (l local) bump(change func(*meta)) (meta, error) {
	m, err := l.readMeta()
	if err != nil {
		return m, err
	}
	change(&m)
	m.Rev++
	return m, l.writeMeta(m)
}

// readProposals folds the proposal log: the last line of each id wins.
func (l local) readProposals() ([]Proposal, error) {
	f, err := os.Open(l.proposalsPath())
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	defer f.Close()
	byID := map[string]Proposal{}
	var order []string
	sc := bufio.NewScanner(f)
	sc.Buffer(make([]byte, 64<<10), 4<<20)
	for sc.Scan() {
		var p Proposal
		if json.Unmarshal(sc.Bytes(), &p) != nil || p.ID == "" {
			continue
		}
		if _, seen := byID[p.ID]; !seen {
			order = append(order, p.ID)
		}
		byID[p.ID] = p
	}
	out := make([]Proposal, 0, len(order))
	for _, id := range order {
		out = append(out, byID[id])
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].CreatedAt.Before(out[j].CreatedAt) })
	return out, sc.Err()
}

// appendProposal records the new state of p. The log is compacted (one line
// per proposal) once it grows past compactAt lines.
const compactAt = 2000

func (l local) appendProposal(p Proposal) error {
	if err := os.MkdirAll(l.dir, 0o700); err != nil {
		return err
	}
	b, err := json.Marshal(p)
	if err != nil {
		return err
	}
	f, err := os.OpenFile(l.proposalsPath(), os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o600)
	if err != nil {
		return err
	}
	if _, err := f.Write(append(b, '\n')); err != nil {
		f.Close()
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if n, _ := countLines(l.proposalsPath()); n > compactAt {
		all, err := l.readProposals()
		if err != nil {
			return err
		}
		var buf bytes.Buffer
		for _, q := range all {
			qb, _ := json.Marshal(q)
			buf.Write(append(qb, '\n'))
		}
		return writeAtomic(l.proposalsPath(), buf.Bytes())
	}
	return nil
}

func countLines(path string) (int, error) {
	b, err := os.ReadFile(path)
	if err != nil {
		return 0, err
	}
	return bytes.Count(b, []byte{'\n'}), nil
}

// writeSnapshot writes memories (JSON lines) for sandboxed readers.
func (l local) writeSnapshot(home string, p Project, mems []Memory) error {
	var buf bytes.Buffer
	for _, m := range mems {
		m.History = nil
		b, _ := json.Marshal(m)
		buf.Write(append(b, '\n'))
	}
	return writeAtomic(SnapshotPath(home, p), buf.Bytes())
}

// writeAtomic writes path through a temporary file in the same directory.
func writeAtomic(path string, data []byte) error {
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	tmp, err := os.CreateTemp(filepath.Dir(path), ".tmp-*")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	if _, err := tmp.Write(data); err != nil {
		tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), path)
}

// ReadSnapshot returns the memories of a project's snapshot that match every
// term of query (case-insensitive), newest first. It is the sandbox fallback
// of `bc memory search`: no LLM, no engram, read only.
func ReadSnapshot(home string, p Project, query string, limit int) ([]Memory, error) {
	b, err := os.ReadFile(SnapshotPath(home, p))
	if os.IsNotExist(err) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	terms := strings.Fields(strings.ToLower(query))
	var out []Memory
	for _, line := range strings.Split(string(b), "\n") {
		if line == "" {
			continue
		}
		var m Memory
		if json.Unmarshal([]byte(line), &m) != nil {
			continue
		}
		text := strings.ToLower(m.Title + " " + m.Content + " " + m.TopicKey)
		match := true
		for _, t := range terms {
			if !strings.Contains(text, t) {
				match = false
				break
			}
		}
		if match {
			out = append(out, m)
		}
	}
	sort.SliceStable(out, func(i, j int) bool { return out[i].UpdatedAt.After(out[j].UpdatedAt) })
	if limit > 0 && len(out) > limit {
		out = out[:limit]
	}
	return out, nil
}

// FormatMemories renders memories as lines for a terminal.
func FormatMemories(ms []Memory) string {
	var b strings.Builder
	for _, m := range ms {
		pin := ""
		if m.Pinned {
			pin = " 📌"
		}
		fmt.Fprintf(&b, "%d\t%s\t%s%s\t%s\n", m.ID, m.Type, m.Title, pin, who(m))
	}
	return b.String()
}

// who is "author · stage" of a memory, "" when unknown.
func who(m Memory) string {
	var parts []string
	seen := map[string]bool{}
	for _, s := range []string{m.Author, m.Stage, m.Role} {
		if s != "" && !seen[s] {
			seen[s] = true
			parts = append(parts, s)
		}
	}
	if !m.UpdatedAt.IsZero() {
		parts = append(parts, m.UpdatedAt.Local().Format(time.DateTime))
	}
	return strings.Join(parts, " · ")
}

// projectKeys lists the project keys that have a memory directory under home.
func projectKeys(home string) []string {
	ents, err := os.ReadDir(filepath.Join(home, "memory"))
	if err != nil {
		return nil
	}
	var out []string
	for _, e := range ents {
		if e.IsDir() {
			out = append(out, e.Name())
		}
	}
	return out
}

// ProjectRoots maps the root of every project that has memory under home to
// its project key (roots are written by Service when a project first gets a
// memory or a proposal).
func ProjectRoots(home string) map[string]string {
	out := map[string]string{}
	for _, key := range projectKeys(home) {
		b, err := os.ReadFile(filepath.Join(home, "memory", key, "root"))
		if err != nil {
			continue
		}
		if root := strings.TrimSpace(string(b)); root != "" {
			out[root] = key
		}
	}
	return out
}
