package memory

import (
	"context"
	"fmt"
	"strings"

	"github.com/tomasweigenast/better-code/internal/prompts"
)

// Extract runs the memory role over a finished run in the background and
// lets it propose memories with `bc memory propose`. It reports whether a run
// was started. It is skipped when extraction is off, when there is no
// runner, when the run is trivial, when the run belongs to the memory role
// itself (no recursion), and once bc is shutting down.
func (s *Service) Extract(job ExtractJob) bool {
	if !s.ExtractOn || s.Runner == nil || job.Source.Role == "memory" {
		return false
	}
	text := strings.TrimSpace(job.Transcript)
	if len(text) < s.Policy.MinTranscript {
		return false
	}
	s.mu.Lock()
	if s.closing {
		s.mu.Unlock()
		return false
	}
	base := s.ctx
	s.wg.Add(1)
	s.mu.Unlock()
	if base == nil {
		base = context.Background()
	}
	go func() {
		defer s.wg.Done()
		select {
		case s.sem <- struct{}{}:
		case <-base.Done():
			return
		}
		defer func() { <-s.sem }()
		s.runExtract(base, job, text)
	}()
	return true
}

func (s *Service) runExtract(base context.Context, job ExtractJob, text string) {
	ctx, cancel := context.WithTimeout(base, s.Policy.ExtractTimeout)
	defer cancel()
	ev := Event{Kind: EventExtract, Project: job.Project.Key, Author: job.Source.Author, Stage: job.Source.Stage,
		Role: job.Source.Role, Plan: job.Source.Plan}
	fail := func(err error) {
		s.Log.Warn("memory: extraction", "project", job.Project.Key, "stage", job.Source.Stage, "err", err)
		ev.Note = "error: " + err.Error()
		s.emit(ev)
	}
	prompt := prompts.Render("memory.extract", map[string]any{
		"Transcript": Redact(tail(text, s.Policy.ExtractChars)),
		"Existing":   bulletList(append(append([]string{}, job.Existing...), s.known(ctx, job.Project)...), 300),
		"Max":        5,
	})
	ev.Note = "start"
	s.emit(ev)
	ans, err := s.Runner.Run(ctx, Job{Dir: job.Dir, Prompt: prompt, Source: job.Source, Timeout: s.Policy.ExtractTimeout})
	if err != nil {
		fail(err)
		return
	}
	ev.CostUSD = ans.CostUSD
	s.addSpent(ans.CostUSD)
	ev.Note = "done"
	s.emit(ev)
}

// known are the titles already saved or pending in a project.
func (s *Service) known(ctx context.Context, p Project) []string {
	var out []string
	if st, err := s.Engine(); err == nil {
		if recent, err := st.Recent(ctx, p.Key, 200); err == nil {
			for _, m := range recent {
				out = append(out, m.Title)
			}
		}
	}
	if pending, err := s.ListProposals(p, StatusPending); err == nil {
		for _, q := range pending {
			out = append(out, q.Title)
		}
	}
	return out
}

// ScanMax is how many memories one codebase analysis may propose.
const ScanMax = 15

// ScanBrief is the brief of the agent that analyzes the project's codebase.
func (s *Service) ScanBrief(ctx context.Context, p Project, focus string) string {
	return prompts.Render("memory.scan", map[string]any{
		"Existing": bulletList(s.known(ctx, p), 300), "Focus": oneLine(strings.TrimSpace(focus), 500), "Max": ScanMax})
}

// bulletList renders up to max titles, one per line.
func bulletList(items []string, max int) string {
	if len(items) == 0 {
		return "(ninguno)"
	}
	var b strings.Builder
	for i, it := range items {
		if i == max {
			fmt.Fprintf(&b, "- … y %d más\n", len(items)-max)
			break
		}
		fmt.Fprintf(&b, "- %s\n", oneLine(it, 160))
	}
	return strings.TrimRight(b.String(), "\n")
}
