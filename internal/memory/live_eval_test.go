//go:build live

package memory

// Live validation of the LLM recall step against the real claude CLI and a
// real engram, on the engram evaluation dataset. Opt-in only:
//
//	BC_LIVE_EVAL=1 BC_LIVE_DATA=<data.json> BC_LIVE_OUT=<result.json> \
//	  go test -tags live -run TestLiveRecall -count=1 -timeout 60m ./internal/memory/
//
// The data file holds the 10,150 rows (projects, titles, content, target
// labels) and the 51 labelled and 10 no-answer queries exactly as frozen in
// the evaluation; nothing here tunes them. The engram runs in an isolated
// home; the claude child keeps the user's HOME (its login). Spend is capped.

import (
	"context"
	"encoding/json"
	"fmt"
	"log/slog"
	"os"
	"path/filepath"
	"sort"
	"sync"
	"testing"
	"time"
)

const liveBudgetUSD = 3.0

type liveData struct {
	Items []struct {
		Project, Type, Title, Content, Target string
	} `json:"items"`
	Queries []struct {
		QID, Cat, Project, Query, Target string
	} `json:"queries"`
	NR []struct {
		QID, Project, Query string
	} `json:"nr"`
}

// capRunner is the production recall runner (memory.Claude) with a spend cap.
type capRunner struct {
	c     Claude
	mu    sync.Mutex
	spent float64
}

func (r *capRunner) Run(ctx context.Context, job Job) (Answer, error) {
	r.mu.Lock()
	over := r.spent >= liveBudgetUSD
	r.mu.Unlock()
	if over {
		return Answer{}, fmt.Errorf("live budget reached (US$%.2f)", liveBudgetUSD)
	}
	if !job.Recall {
		return Answer{}, fmt.Errorf("live harness runs recall only")
	}
	ans, err := r.c.Run(ctx, job.System, job.Prompt)
	r.mu.Lock()
	r.spent += ans.CostUSD
	r.mu.Unlock()
	return ans, err
}

type liveRow struct {
	QID, Cat, Project, Target string
	S1Hit, LLMHit             bool
	Method, Mode, Note        string
	Hits                      int
	FalsePick                 bool
	Millis                    int64
	CostUSD                   float64
	S1Millis                  int64
}

func TestLiveRecall(t *testing.T) {
	if os.Getenv("BC_LIVE_EVAL") != "1" {
		t.Skip("set BC_LIVE_EVAL=1 (opt-in: real claude, real engram, spend capped at US$3)")
	}
	raw, err := os.ReadFile(os.Getenv("BC_LIVE_DATA"))
	if err != nil {
		t.Fatal(err)
	}
	var data liveData
	if err := json.Unmarshal(raw, &data); err != nil {
		t.Fatal(err)
	}
	home, err := os.MkdirTemp("/tmp", "bcl.")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.RemoveAll(home) })
	t.Setenv("BC_HOME", home)
	log := slog.New(slog.NewTextHandler(os.Stderr, &slog.HandlerOptions{Level: slog.LevelWarn}))

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	if _, err := Install(ctx, home); err != nil {
		t.Fatalf("install engram: %v", err)
	}
	ready := make(chan *Engram, 1)
	sup := &Supervisor{Home: home, Bin: BinPath(home), Log: log, OnReady: func(e *Engram) {
		if e != nil {
			select {
			case ready <- e:
			default:
			}
		}
	}}
	done := make(chan struct{})
	go func() { _ = sup.Run(ctx); close(done) }()
	defer func() { cancel(); <-done }()
	var eng *Engram
	select {
	case eng = <-ready:
	case <-time.After(60 * time.Second):
		t.Fatal("engram did not start")
	}

	// Ingest: every row into its project, remembering the engram id of each target.
	targetIDs := map[string][]int64{}
	t0 := time.Now()
	for i, it := range data.Items {
		m, err := eng.Save(ctx, it.Project, Draft{Type: it.Type, Title: it.Title, Content: it.Content,
			Prov: Provenance{Author: "live-eval"}}, "")
		if err != nil {
			t.Fatalf("ingest row %d: %v", i, err)
		}
		if it.Target != "" {
			targetIDs[it.Target] = append(targetIDs[it.Target], m.ID)
		}
	}
	ingest := time.Since(t0)
	t.Logf("ingested %d rows in %s; %d targets", len(data.Items), ingest.Round(time.Second), len(targetIDs))

	runner := &capRunner{c: Claude{Model: "haiku", Dir: RecallDir(home), MaxUSD: "0.10"}}
	svc := NewService(home, log)
	svc.SetStore(eng)
	svc.Runner, svc.LLM = runner, true
	svc.Policy.ExplicitTimeout = 30 * time.Second

	proj := func(name string) Project {
		return Project{Key: name, Root: filepath.Join(home, "projects", name)}
	}
	run := func(qid, cat, project, query, target string) liveRow {
		p := proj(project)
		row := liveRow{QID: qid, Cat: cat, Project: project, Target: target}
		s1t := time.Now()
		s1, _, err := svc.textSearch(ctx, eng, p, query, 5)
		row.S1Millis = time.Since(s1t).Milliseconds()
		if err != nil {
			t.Fatalf("%s text search: %v", qid, err)
		}
		for _, m := range s1 {
			if inSet(targetIDs[target], m.ID) {
				row.S1Hit = true
			}
		}
		st := time.Now()
		res, err := svc.Search(ctx, p, query, SearchOpts{Limit: 5, Explicit: true})
		row.Millis = time.Since(st).Milliseconds()
		if err != nil {
			t.Fatalf("%s search: %v", qid, err)
		}
		row.Method, row.Mode, row.Note, row.Hits, row.CostUSD = res.Method, res.Mode, res.Note, len(res.Hits), res.CostUSD
		for _, m := range res.Hits {
			if target != "" && inSet(targetIDs[target], m.ID) {
				row.LLMHit = true
			}
		}
		row.FalsePick = target == "" && res.Method == "llm" && len(res.Hits) > 0
		return row
	}

	var rows, nrows []liveRow
	for _, q := range data.Queries {
		r := run(q.QID, q.Cat, q.Project, q.Query, q.Target)
		rows = append(rows, r)
		t.Logf("%s %-10s llm=%v s1=%v method=%s mode=%s hits=%d %dms $%.4f %s", r.QID, r.Cat, r.LLMHit, r.S1Hit,
			r.Method, r.Mode, r.Hits, r.Millis, r.CostUSD, r.Note)
	}
	for _, q := range data.NR {
		r := run(q.QID, "no_answer", q.Project, q.Query, "")
		nrows = append(nrows, r)
		t.Logf("%s no-answer method=%s hits=%d false=%v %dms $%.4f %s", r.QID, r.Method, r.Hits, r.FalsePick, r.Millis, r.CostUSD, r.Note)
	}

	rep := summarize(rows, nrows, runner.spent, ingest)
	t.Logf("\n%s", rep.text)
	if out := os.Getenv("BC_LIVE_OUT"); out != "" {
		b, _ := json.MarshalIndent(map[string]any{"summary": rep.data, "labelled": rows, "no_answer": nrows}, "", " ")
		_ = os.WriteFile(out, b, 0o600)
	}
}

type report struct {
	text string
	data map[string]any
}

func summarize(rows, nrows []liveRow, spent float64, ingest time.Duration) report {
	cats := []string{"direct", "no_accent", "identifier", "paraphrase", "cross_lang"}
	recall := func(rs []liveRow, llm bool) (float64, int) {
		n, hit := 0, 0
		for _, r := range rs {
			n++
			if (llm && r.LLMHit) || (!llm && r.S1Hit) {
				hit++
			}
		}
		if n == 0 {
			return 0, 0
		}
		return 100 * float64(hit) / float64(n), n
	}
	var text string
	data := map[string]any{}
	text += "recall@5 (labelled, 51 queries)\n"
	for _, mode := range []bool{false, true} {
		name := "S1 text"
		if mode {
			name = "production (S2 + LLM)"
		}
		all, n := recall(rows, mode)
		line := fmt.Sprintf("  %-22s ALL %.1f%% (%d/%d)", name, all, int(all*float64(n)/100+0.5), n)
		for _, c := range cats {
			var sub []liveRow
			for _, r := range rows {
				if r.Cat == c {
					sub = append(sub, r)
				}
			}
			v, k := recall(sub, mode)
			line += fmt.Sprintf(" | %s %.1f%% (%d)", c, v, k)
		}
		text += line + "\n"
		data[map[bool]string{false: "s1", true: "production"}[mode]] = all
	}
	var falsePicks int
	for _, r := range nrows {
		if r.FalsePick {
			falsePicks++
		}
	}
	text += fmt.Sprintf("no-answer queries: %d, false picks (LLM returned >=1): %d\n", len(nrows), falsePicks)
	var lat, llmLat []float64
	var cost float64
	modes := map[string]int{}
	var fallbacks int
	for _, r := range append(append([]liveRow{}, rows...), nrows...) {
		lat = append(lat, float64(r.Millis))
		cost += r.CostUSD
		modes[r.Mode]++
		if r.Method == "text" || r.Note != "" {
			fallbacks++
		}
		if r.Method == "llm" || r.Method == "none" {
			llmLat = append(llmLat, float64(r.Millis))
		}
	}
	p := func(xs []float64, q float64) float64 {
		if len(xs) == 0 {
			return 0
		}
		sort.Float64s(xs)
		return xs[int(q*float64(len(xs)-1))]
	}
	text += fmt.Sprintf("latency per search (all): p50 %.0f ms, p95 %.0f ms; LLM steps: p50 %.0f ms, p95 %.0f ms\n",
		p(lat, .5), p(lat, .95), p(llmLat, .5), p(llmLat, .95))
	text += fmt.Sprintf("cost reported by claude: US$%.4f over %d searches (meter: US$%.4f); modes %v; text fallbacks/notes %d\n",
		cost, len(lat), spent, modes, fallbacks)
	text += fmt.Sprintf("ingest: %s\n", ingest.Round(time.Second))
	data["false_picks"] = falsePicks
	data["cost_usd"] = cost
	data["meter_usd"] = spent
	data["p50_ms"] = p(lat, .5)
	data["p95_ms"] = p(lat, .95)
	return report{text: text, data: data}
}

func inSet(ids []int64, id int64) bool {
	for _, x := range ids {
		if x == id {
			return true
		}
	}
	return false
}
