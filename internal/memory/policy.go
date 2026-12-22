package memory

import "time"

// Policy holds every tunable of recall, extraction and context injection in
// one place. The values below are the defaults; the measured ones replace
// them here and nowhere else.
type Policy struct {
	// Text search (engram), strategy S1: match_mode=all on the raw query;
	// when it returns fewer than FillBelow hits, the rest is filled with
	// match_mode=any on the query without stopwords.
	FillBelow int
	// WeakBelow: the LLM step runs when the strict (all) search returns fewer
	// than this many hits. See DefaultPolicy for the measured caveat.
	WeakBelow int
	// IndexMax is the largest project (entries) whose complete id/type/title
	// index fits the LLM step. Above it, Haiku rewrites the query into keywords
	// and the LLM reads a candidate set instead.
	IndexMax int
	// CandidateMax caps the union of the candidate search; CandidateChars is the
	// content shown per candidate.
	CandidateMax   int
	CandidateChars int
	// FullBudget is the characters of memory content the LLM step gets in
	// full (when the whole project fits). Above it, the index or candidates.
	FullBudget int
	// AutoTimeout bounds the whole recall (text + LLM) when bc injects context
	// on its own (headless or delegated start); ExplicitTimeout when someone
	// runs `bc memory search`. SessionStart never calls the LLM.
	AutoTimeout     time.Duration
	ExplicitTimeout time.Duration
	// CacheTTL is how long an LLM answer for (query, revision) is reused.
	CacheTTL time.Duration
	// EngineWait is how long a search or context read waits for the engine
	// when it is restarting (instead of failing at once).
	EngineWait time.Duration
	// SessionTimeout bounds the memory block of a SessionStart hook (never
	// calls the LLM; the hook must not wait on the engine for long).
	SessionTimeout time.Duration
	// ContextBudget is the characters of memory injected into a prompt
	// (about 1,500 tokens).
	ContextBudget int
	// ContextResults is the cap on memories injected by search (pinned ones
	// are always included while they fit).
	ContextResults int
	// MinTranscript is the shortest run worth extracting from (characters).
	MinTranscript int
	// ExtractChars is how much of the end of a run the extractor reads.
	ExtractChars int
	// ExtractConcurrency bounds parallel extractions.
	ExtractConcurrency int
	// ExtractTimeout bounds one extraction run.
	ExtractTimeout time.Duration
}

// DefaultPolicy is the policy bc uses unless overridden in code.
//
// Trigger (WeakBelow): the LLM step runs when the strict search (match_mode
// all, raw query) returns fewer than WeakBelow hits. Caveat, measured in the
// engram evaluation (51 labelled + 10 no-answer queries): this trigger fired
// on 100% of them, so it is NOT validated as a filter. It is kept because the
// LLM is the only fallback that reached 80%+ recall, but it does not skip any
// query in practice; the real cost is one model call per search.
func DefaultPolicy() Policy {
	return Policy{
		FillBelow:          5,
		WeakBelow:          3,
		IndexMax:           2500,
		CandidateMax:       50,
		CandidateChars:     200,
		FullBudget:         24000,
		AutoTimeout:        12 * time.Second,
		ExplicitTimeout:    30 * time.Second,
		CacheTTL:           30 * time.Minute,
		EngineWait:         3 * time.Second,
		SessionTimeout:     3 * time.Second,
		ContextBudget:      6000,
		ContextResults:     8,
		MinTranscript:      1500,
		ExtractChars:       12000,
		ExtractConcurrency: 2,
		ExtractTimeout:     10 * time.Minute,
	}
}

// stopwords are dropped from the query of the fill search (es + en). The
// list is the one used in the engram evaluation.
var stopwords = map[string]bool{}

func init() {
	for _, w := range []string{
		"de", "la", "el", "que", "en", "y", "a", "los", "las", "del", "se", "por", "con", "un", "una", "para", "es", "lo",
		"como", "cómo", "qué", "cuándo", "cuál", "si", "no", "al", "su", "sus", "o", "pero", "son", "hay", "más", "muy",
		"cuánto", "cuanto", "dónde", "donde", "the", "of", "to", "in", "and", "is", "we", "how", "do", "why", "what",
		"which", "our", "for", "on", "at", "be", "it", "a", "an", "by", "from", "are", "does", "did", "when", "where",
		"who", "this", "that",
	} {
		stopwords[w] = true
	}
}
