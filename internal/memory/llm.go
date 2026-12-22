package memory

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"hash/crc32"
	"math/rand"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// errNoEntries means the project has no memories: the LLM step is skipped.
var errNoEntries = errors.New("the project has no memories")

// searchCap is the most rows one engram search returns (engram caps it at 20).
const searchCap = 20

// pickOut is the outcome of the LLM step.
type pickOut struct {
	hits  []Memory
	mode  string  // full, index or candidates
	empty bool    // the model said nothing is relevant
	cost  float64 // US$, when the runner reports it
}

// llmPick is the LLM recall step (measured in the engram evaluation):
//
//   - the whole project fits FullBudget: the model reads every memory in full;
//   - up to IndexMax entries: it reads the complete id/type/title index;
//   - above that: Haiku rewrites the query into Spanish and English keywords,
//     and the model reads a candidate set (engram any(raw), all(raw) and
//     any(keywords), union capped at CandidateMax), title plus the first
//     CandidateChars of content.
//
// The model answers {"ids": [...]} with positions in the list it read; those
// are mapped back to this project's memories, anything else is dropped. An
// empty answer means nothing is relevant. Answers are cached per (query,
// revision of the project).
func (s *Service) llmPick(ctx context.Context, st Store, p Project, query string, limit int) (pickOut, error) {
	all, err := st.Recent(ctx, p.Key, s.Policy.IndexMax+1)
	if err != nil {
		return pickOut{}, err
	}
	if len(all) == 0 {
		return pickOut{}, errNoEntries
	}
	s.mu.Lock()
	m, _ := s.local(p).readMeta()
	s.mu.Unlock()

	key := cacheKey(p.Key, m.Rev, query, limit)
	s.mu.Lock()
	entry, hit := s.cache[key]
	s.mu.Unlock()
	if hit && time.Now().Before(entry.exp) {
		return s.fromIDs(ctx, st, p, entry.ids, limit, entry.mode), nil
	}

	var out pickOut
	var list []Memory
	var lines []string
	switch {
	case len(all) <= s.Policy.IndexMax && totalChars(all) <= s.Policy.FullBudget:
		out.mode = "full"
		list = shuffled(all, crc32.ChecksumIEEE([]byte(p.Key)))
		lines = numbered(list, func(m Memory) string {
			return fmt.Sprintf("%s | %s | %s", m.Type, oneLine(m.Title, 0), oneLine(m.Content, 0))
		})
	case len(all) <= s.Policy.IndexMax:
		out.mode = "index"
		list = shuffled(all, crc32.ChecksumIEEE([]byte(p.Key)))
		lines = numbered(list, func(m Memory) string {
			return fmt.Sprintf("%s | %s", m.Type, oneLine(m.Title, 0))
		})
	default:
		out.mode = "candidates"
		kw, rc, err := s.rewrite(ctx, p, Redact(query))
		out.cost += rc
		if err != nil {
			return out, err
		}
		list, err = s.candidates(ctx, st, p, query, kw)
		if err != nil {
			return out, err
		}
		lines = numbered(list, func(m Memory) string {
			return fmt.Sprintf("%s | %s", oneLine(m.Title, 0), oneLine(m.Content, s.Policy.CandidateChars))
		})
	}
	if len(list) == 0 {
		out.empty = true
		s.mu.Lock()
		s.remember(key, nil, out.mode)
		s.mu.Unlock()
		return out, nil
	}

	// the model reads the query redacted, like everything else it is sent
	user := prompts.Render("memory.pick.user", map[string]any{
		"Query": Redact(query), "Memories": strings.Join(lines, "\n"),
	})
	ans, err := s.Runner.Run(ctx, Job{Dir: p.Root, System: prompts.Render("memory.pick", nil), Prompt: user,
		Source: Provenance{Role: "memory"}, Recall: true, Timeout: s.Policy.AutoTimeout})
	out.cost += ans.CostUSD
	if err != nil {
		return out, err
	}
	var parsed struct {
		IDs []json.RawMessage `json:"ids"`
	}
	if err := parseJSON(ans.Text, &parsed); err != nil {
		return out, err
	}
	var ids []int64
	seen := map[int64]bool{}
	for _, pos := range positions(parsed.IDs) {
		if pos >= 1 && pos <= len(list) && !seen[list[pos-1].ID] {
			seen[list[pos-1].ID] = true
			ids = append(ids, list[pos-1].ID)
		}
	}
	if limit > 0 && len(ids) > limit {
		ids = ids[:limit]
	}
	s.mu.Lock()
	s.remember(key, ids, out.mode)
	s.mu.Unlock()
	res := s.fromIDs(ctx, st, p, ids, limit, out.mode)
	res.cost += out.cost
	return res, nil
}

// positions reads the positions the model answered: numbers, or numeric
// strings ("3"), which models do send. Anything else is dropped.
func positions(raw []json.RawMessage) []int {
	var out []int
	for _, r := range raw {
		var n int
		if err := json.Unmarshal(r, &n); err == nil {
			if n > 0 {
				out = append(out, n)
			}
			continue
		}
		var str string
		if err := json.Unmarshal(r, &str); err == nil {
			if n, err := strconv.Atoi(strings.TrimSpace(str)); err == nil {
				out = append(out, n)
			}
		}
	}
	return out
}

// fromIDs turns remembered ids into memories of the project (deleted or
// foreign ones are dropped).
func (s *Service) fromIDs(ctx context.Context, st Store, p Project, ids []int64, limit int, mode string) pickOut {
	out := pickOut{mode: mode, empty: len(ids) == 0}
	for _, id := range ids {
		if limit > 0 && len(out.hits) >= limit {
			break
		}
		m, err := st.Get(ctx, p.Key, id, false)
		if err != nil {
			continue
		}
		out.hits = append(out.hits, m)
	}
	if len(out.hits) == 0 {
		out.empty = true
	}
	return out
}

// rewrite asks Haiku for the keywords of the query (Spanish and English).
func (s *Service) rewrite(ctx context.Context, p Project, query string) (string, float64, error) {
	ans, err := s.Runner.Run(ctx, Job{Dir: p.Root, System: prompts.Render("memory.rewrite", nil), Prompt: query,
		Source: Provenance{Role: "memory"}, Recall: true, Timeout: s.Policy.AutoTimeout})
	if err != nil {
		return "", ans.CostUSD, err
	}
	var parsed struct {
		Keywords []string `json:"keywords"`
	}
	if err := parseJSON(ans.Text, &parsed); err != nil {
		return "", ans.CostUSD, err
	}
	return strings.Join(parsed.Keywords, " "), ans.CostUSD, nil
}

// candidates is the union of engram any(raw), all(raw) and any(keywords),
// deduplicated in that order, capped at CandidateMax and shuffled per query.
func (s *Service) candidates(ctx context.Context, st Store, p Project, query, kw string) ([]Memory, error) {
	var out []Memory
	seen := map[int64]bool{}
	add := func(hits []Hit) {
		for _, h := range hits {
			if !seen[h.ID] && len(out) < s.Policy.CandidateMax {
				seen[h.ID] = true
				out = append(out, h.Memory)
			}
		}
	}
	for _, q := range []struct {
		text string
		mode MatchMode
	}{{query, MatchAny}, {query, MatchAll}, {kw, MatchAny}} {
		if strings.TrimSpace(q.text) == "" {
			continue
		}
		hits, err := st.Search(ctx, p.Key, q.text, q.mode, searchCap)
		if err != nil {
			return nil, err
		}
		add(hits)
	}
	return shuffled(out, crc32.ChecksumIEEE([]byte(query))), nil
}

// shuffled returns a copy of ms in a seeded order (neutral positions: the
// model never sees the store's order or ids).
func shuffled(ms []Memory, seed uint32) []Memory {
	out := append([]Memory{}, ms...)
	rand.New(rand.NewSource(int64(seed))).Shuffle(len(out), func(i, j int) { out[i], out[j] = out[j], out[i] })
	return out
}

// numbered renders ms as "N | ..." lines, N from 1.
func numbered(ms []Memory, line func(Memory) string) []string {
	out := make([]string, 0, len(ms))
	for i, m := range ms {
		out = append(out, fmt.Sprintf("%d | %s", i+1, line(m)))
	}
	return out
}

func totalChars(ms []Memory) int {
	n := 0
	for _, m := range ms {
		n += len(m.Content)
	}
	return n
}

// remember stores an answer (s.mu held).
func (s *Service) remember(key string, ids []int64, mode string) {
	if len(s.cache) > 256 {
		now := time.Now()
		for k, v := range s.cache {
			if now.After(v.exp) {
				delete(s.cache, k)
			}
		}
		if len(s.cache) > 256 {
			s.cache = map[string]cacheEntry{}
		}
	}
	s.cache[key] = cacheEntry{ids: ids, mode: mode, exp: time.Now().Add(s.Policy.CacheTTL)}
}

func cacheKey(project string, rev int64, query string, limit int) string {
	sum := sha256.Sum256([]byte(fmt.Sprintf("%s\x00%d\x00%d\x00%s", project, rev, limit, query)))
	return hex.EncodeToString(sum[:])
}

// oneLine collapses whitespace; max > 0 caps it in runes.
func oneLine(s string, max int) string {
	s = strings.Join(strings.Fields(s), " ")
	if r := []rune(s); max > 0 && len(r) > max {
		return string(r[:max]) + "…"
	}
	return s
}

var jsonObject = regexp.MustCompile(`(?s)\{.*\}`)

// parseJSON reads the first JSON object of an answer into v.
func parseJSON(out string, v any) error {
	raw := jsonObject.FindString(out)
	if raw == "" {
		return errors.New("the answer has no JSON object")
	}
	if err := json.Unmarshal([]byte(raw), v); err != nil {
		return fmt.Errorf("bad answer: %v", err)
	}
	return nil
}
