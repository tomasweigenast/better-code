package memory

import (
	"context"
	"errors"
)

// ErrNotFound is a memory that does not exist in the project.
var ErrNotFound = errors.New("memory not found in this project")

// ErrUnavailable means the storage engine is not running (or not enabled).
var ErrUnavailable = errors.New("memory storage is not running")

// MatchMode is how the query's terms must match.
type MatchMode string

const (
	MatchAll MatchMode = "all"
	MatchAny MatchMode = "any"
)

// Hit is a memory returned by a search, with the engine's score.
type Hit struct {
	Memory
	Score float64
}

// Store is the storage engine behind memory. Every call is scoped to one
// project key; an id from another project is ErrNotFound.
//
// The engram implementation is in engram.go. Anything else that satisfies
// this interface can replace it without touching the rest of bc.
type Store interface {
	// Save stores a new memory. When opID is set, retrying the same save
	// returns the same memory instead of a duplicate.
	Save(ctx context.Context, project string, d Draft, opID string) (Memory, error)
	// Search returns memories matching query, best first.
	Search(ctx context.Context, project, query string, mode MatchMode, limit int) ([]Hit, error)
	// Recent returns the most recently updated memories.
	Recent(ctx context.Context, project string, limit int) ([]Memory, error)
	// Get returns one memory; withHistory adds its earlier revisions.
	Get(ctx context.Context, project string, id int64, withHistory bool) (Memory, error)
	// Update changes a memory's fields.
	Update(ctx context.Context, project string, id int64, p Patch) (Memory, error)
	// Delete removes a memory (soft unless hard).
	Delete(ctx context.Context, project string, id int64, hard bool) error
	// Pin marks or unmarks a memory as pinned.
	Pin(ctx context.Context, project string, id int64, pinned bool) error
	// Health checks that the engine answers.
	Health(ctx context.Context) error
	// Close releases connections (the process is stopped by its supervisor).
	Close() error
}
