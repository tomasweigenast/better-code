package memory

import (
	"context"
	"fmt"
	"strings"
)

// Propose queues a memory for approval. Nothing is saved until someone
// approves it, so this works even when the engine is down. It reports
// skipped when the same title is already saved or pending.
func (s *Service) Propose(ctx context.Context, p Project, d Draft) (Proposal, bool, error) {
	if err := d.Normalize(); err != nil {
		return Proposal{}, false, err
	}
	d.Title, d.Content = Redact(d.Title), Redact(d.Content)
	d.TopicKey = normalizeTopic(d.TopicKey)
	pending, err := s.ListProposals(p, StatusPending)
	if err != nil {
		return Proposal{}, false, err
	}
	titles := []string{}
	for _, q := range pending {
		titles = append(titles, q.Title)
		if sameTitle(q.Title, d.Title) {
			return q, true, nil
		}
	}
	if st, err := s.Engine(); err == nil {
		recent, err := st.Recent(ctx, p.Key, 300)
		if err != nil {
			return Proposal{}, false, err
		}
		for _, m := range recent {
			if sameTitle(m.Title, d.Title) {
				return Proposal{Project: p.Key, Status: StatusApproved, Type: m.Type, Title: m.Title, Memory: m.ID,
					Reason: "already saved"}, true, nil
			}
		}
	}
	now := s.nowFunc()
	prop := Proposal{ID: newID(), Project: p.Key, Status: StatusPending, Type: d.Type, Title: d.Title,
		Content: d.Content, TopicKey: d.TopicKey, Source: d.Prov, CreatedAt: now, UpdatedAt: now}
	if err := s.writeProposal(p, prop); err != nil {
		return Proposal{}, false, err
	}
	s.emit(Event{Kind: EventProposed, Project: p.Key, Proposal: prop.ID, Type: prop.Type, Title: prop.Title,
		Author: prop.Source.Author, Stage: prop.Source.Stage, Role: prop.Source.Role, Plan: prop.Source.Plan})
	return prop, false, nil
}

// sameTitle compares titles loosely (case and spacing).
func sameTitle(a, b string) bool {
	return strings.EqualFold(strings.Join(strings.Fields(a), " "), strings.Join(strings.Fields(b), " "))
}

// writeProposal appends the new state of a proposal and keeps the pending count.
func (s *Service) writeProposal(p Project, prop Proposal) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.noteRoot(p)
	if err := s.local(p).appendProposal(prop); err != nil {
		return err
	}
	if s.pending != nil {
		s.pending[p.Key] = countPending(s.local(p))
	}
	return nil
}

func countPending(l local) int {
	all, _ := l.readProposals()
	n := 0
	for _, q := range all {
		if q.Status == StatusPending {
			n++
		}
	}
	return n
}

// ListProposals returns the proposals of a project with the given status
// ("" for all), oldest first.
func (s *Service) ListProposals(p Project, status string) ([]Proposal, error) {
	s.mu.Lock()
	all, err := s.local(p).readProposals()
	s.mu.Unlock()
	if err != nil {
		return nil, err
	}
	var out []Proposal
	for _, q := range all {
		if status == "" || q.Status == status {
			out = append(out, q)
		}
	}
	return out, nil
}

// PendingCounts returns the pending proposals per project key (computed from
// the project directories on first use, then kept up to date).
func (s *Service) PendingCounts() map[string]int {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.pending == nil {
		s.pending = map[string]int{}
		for _, key := range projectKeys(s.Home) {
			if n := countPending(local{dir: Project{Key: key}.Dir(s.Home)}); n > 0 {
				s.pending[key] = n
			}
		}
	}
	out := make(map[string]int, len(s.pending))
	for k, v := range s.pending {
		if v > 0 {
			out[k] = v
		}
	}
	return out
}

// PendingByRoot returns the pending proposals of every project that has
// memory under home, keyed by project root.
func (s *Service) PendingByRoot() map[string]int {
	counts := s.PendingCounts()
	out := map[string]int{}
	for root, key := range ProjectRoots(s.Home) {
		if n := counts[key]; n > 0 {
			out[root] = n
		}
	}
	return out
}

// pendingOne fetches a proposal that is still pending.
func (s *Service) pendingOne(p Project, id string) (Proposal, error) {
	s.mu.Lock()
	all, err := s.local(p).readProposals()
	s.mu.Unlock()
	if err != nil {
		return Proposal{}, err
	}
	for _, q := range all {
		if q.ID == id {
			if q.Status != StatusPending {
				return q, fmt.Errorf("proposal %s is already %s", id, q.Status)
			}
			return q, nil
		}
	}
	return Proposal{}, fmt.Errorf("no proposal %q in this project", id)
}

// EditProposal changes a pending proposal before it is approved.
func (s *Service) EditProposal(p Project, id string, e ProposalEdit) (Proposal, error) {
	q, err := s.pendingOne(p, id)
	if err != nil {
		return Proposal{}, err
	}
	d := Draft{Type: q.Type, Title: q.Title, Content: q.Content, TopicKey: q.TopicKey}
	if e.Type != nil {
		d.Type = *e.Type
	}
	if e.Title != nil {
		d.Title = *e.Title
	}
	if e.Content != nil {
		d.Content = *e.Content
	}
	if e.TopicKey != nil {
		d.TopicKey = *e.TopicKey
	}
	if err := d.Normalize(); err != nil {
		return Proposal{}, err
	}
	q.Type, q.Title, q.Content = d.Type, Redact(d.Title), Redact(d.Content)
	q.TopicKey = normalizeTopic(d.TopicKey)
	q.UpdatedAt = s.nowFunc()
	if err := s.writeProposal(p, q); err != nil {
		return Proposal{}, err
	}
	s.emit(Event{Kind: EventProposed, Project: p.Key, Proposal: q.ID, Type: q.Type, Title: q.Title, Note: "edited"})
	return q, nil
}

// Approve saves pending proposals as memories. Each save carries the
// proposal id as its operation id, so a retry never duplicates a memory.
func (s *Service) Approve(ctx context.Context, p Project, ids []string) []ApproveResult {
	s.approve.Lock()
	defer s.approve.Unlock()
	out := make([]ApproveResult, 0, len(ids))
	for _, id := range ids {
		q, err := s.pendingOne(p, id)
		if err != nil {
			out = append(out, ApproveResult{ID: id, Error: err.Error()})
			continue
		}
		m, err := s.Save(ctx, p, Draft{Type: q.Type, Title: q.Title, Content: q.Content, TopicKey: q.TopicKey, Prov: q.Source}, "prop-"+q.ID)
		if err != nil {
			out = append(out, ApproveResult{ID: id, Error: err.Error()})
			continue
		}
		q.Status, q.Memory, q.UpdatedAt = StatusApproved, m.ID, s.nowFunc()
		if err := s.writeProposal(p, q); err != nil {
			out = append(out, ApproveResult{ID: id, Error: err.Error()})
			continue
		}
		s.emit(Event{Kind: EventApproved, Project: p.Key, ID: m.ID, Proposal: q.ID, Type: q.Type, Title: q.Title,
			Author: q.Source.Author, Stage: q.Source.Stage, Role: q.Source.Role, Plan: q.Source.Plan})
		out = append(out, ApproveResult{ID: id, Memory: &m})
	}
	return out
}

// Reject discards pending proposals.
func (s *Service) Reject(p Project, ids []string, reason string) ([]ApproveResult, error) {
	out := make([]ApproveResult, 0, len(ids))
	for _, id := range ids {
		q, err := s.pendingOne(p, id)
		if err != nil {
			out = append(out, ApproveResult{ID: id, Error: err.Error()})
			continue
		}
		q.Status, q.Reason, q.UpdatedAt = StatusRejected, reason, s.nowFunc()
		if err := s.writeProposal(p, q); err != nil {
			return out, err
		}
		s.emit(Event{Kind: EventRejected, Project: p.Key, Proposal: q.ID, Type: q.Type, Title: q.Title,
			Author: q.Source.Author, Stage: q.Source.Stage, Role: q.Source.Role, Plan: q.Source.Plan})
		out = append(out, ApproveResult{ID: id})
	}
	return out, nil
}
