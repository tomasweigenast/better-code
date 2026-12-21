package memory

import (
	"context"
	"sort"
	"strconv"
	"strings"
	"unicode/utf8"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// Context is the memory block injected into a prompt: the pinned memories
// first, then what matches query (or, without a query, the most recent).
// It is framed as notes that may be outdated, not as instructions. It
// returns "" when memory is off, empty or unreachable; it never fails a run.
func (s *Service) Context(ctx context.Context, p Project, query string, by Provenance) string {
	st, err := s.EngineWait(ctx, s.Policy.EngineWait)
	if err != nil {
		return ""
	}
	s.mu.Lock()
	pinned, _ := s.local(p).pinnedSet()
	s.mu.Unlock()
	var ids []int64
	for id := range pinned {
		ids = append(ids, id)
	}
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })
	var mems []Memory
	seen := map[int64]bool{}
	add := func(m Memory) {
		if !seen[m.ID] {
			seen[m.ID] = true
			mems = append(mems, m)
		}
	}
	for _, id := range ids {
		if m, err := st.Get(ctx, p.Key, id, false); err == nil {
			m.Pinned = true
			add(m)
		}
	}
	if strings.TrimSpace(query) != "" {
		res, err := s.Search(ctx, p, query, SearchOpts{Limit: s.Policy.ContextResults, By: by})
		if err == nil {
			for _, m := range res.Hits {
				add(m)
			}
		}
	} else {
		recent, err := st.Recent(ctx, p.Key, s.Policy.ContextResults)
		if err == nil {
			for _, m := range recent {
				add(m)
			}
			s.emit(Event{Kind: EventRecalled, Project: p.Key, Count: len(recent), Method: "recent",
				Author: by.Author, Stage: by.Stage, Role: by.Role, Plan: by.Plan})
		}
	}
	var items strings.Builder
	count := 0
	for _, m := range mems {
		line := contextLine(m)
		if items.Len()+len(line) > s.Policy.ContextBudget {
			break
		}
		items.WriteString(line)
		count++
	}
	if count == 0 {
		return ""
	}
	return prompts.Render("memory.context", map[string]any{"Items": strings.TrimRight(items.String(), "\n"), "Count": count})
}

// contextLine is one memory as a bullet.
func contextLine(m Memory) string {
	content := oneLine(m.Content, 400)
	meta := []string{"#" + strconv.FormatInt(m.ID, 10)}
	if m.Author != "" {
		meta = append(meta, m.Author)
	}
	if !m.UpdatedAt.IsZero() {
		meta = append(meta, m.UpdatedAt.Format("2006-01-02"))
	}
	pin := ""
	if m.Pinned {
		pin = "fijado · "
	}
	return "- " + pin + "[" + m.Type + "] " + oneLine(m.Title, 160) + ": " + content + " (" + strings.Join(meta, " · ") + ")\n"
}

// tail is the last n bytes of s, starting at a rune boundary.
func tail(s string, n int) string {
	if len(s) <= n {
		return s
	}
	i := len(s) - n
	for i < len(s) && !utf8.RuneStart(s[i]) {
		i++
	}
	return s[i:]
}
