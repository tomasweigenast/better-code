package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/ipc"
)

// liveTimeout bounds best-effort live reports (activity, status line): a
// slow or absent daemon must never slow Claude down.
const liveTimeout = 300 * time.Millisecond

// userStatusTimeout bounds the user's own statusLine command.
const userStatusTimeout = 2 * time.Second

// statusLine is Claude Code's statusLine command in bc sessions: it reports
// the JSON it gets on stdin to the daemon, then prints the user's own status
// line (if one is configured) or a short default one.
func statusLine(in io.Reader, out io.Writer) error {
	payload, _ := io.ReadAll(io.LimitReader(in, 1<<20))
	if id := os.Getenv("BC_SESSION_ID"); id != "" && json.Valid(payload) {
		_, _ = client.DoTimeout(ipc.Request{Op: ipc.OpHook, ID: id, Event: ipc.EventStatusLine, Payload: payload}, liveTimeout)
	}
	if cmd := userStatusLine(); cmd != "" {
		if line, err := runUserStatusLine(cmd, payload); err == nil {
			_, err = out.Write(line)
			return err
		}
	}
	_, err := fmt.Fprintln(out, defaultStatusLine(payload))
	return err
}

// userStatusLine is the statusLine command the user configured (project
// local, project, then user settings), skipping bc's own.
func userStatusLine() string {
	var files []string
	if dir := os.Getenv("CLAUDE_PROJECT_DIR"); dir != "" {
		files = append(files, filepath.Join(dir, ".claude", "settings.local.json"), filepath.Join(dir, ".claude", "settings.json"))
	}
	home := os.Getenv("CLAUDE_CONFIG_DIR")
	if home == "" {
		if h, err := os.UserHomeDir(); err == nil {
			home = filepath.Join(h, ".claude")
		}
	}
	if home != "" {
		files = append(files, filepath.Join(home, "settings.json"))
	}
	for _, f := range files {
		b, err := os.ReadFile(f)
		if err != nil {
			continue
		}
		var s struct {
			StatusLine struct {
				Type    string `json:"type"`
				Command string `json:"command"`
			} `json:"statusLine"`
		}
		if json.Unmarshal(b, &s) != nil || s.StatusLine.Command == "" {
			continue
		}
		if strings.Contains(s.StatusLine.Command, " statusline") && strings.Contains(s.StatusLine.Command, "bc") {
			continue // ours: avoid recursion
		}
		return s.StatusLine.Command
	}
	return ""
}

func runUserStatusLine(command string, payload []byte) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), userStatusTimeout)
	defer cancel()
	c := exec.CommandContext(ctx, "sh", "-c", command)
	c.Stdin = bytes.NewReader(payload)
	c.Stderr = io.Discard
	return c.Output()
}

// defaultStatusLine is "model · ctx 42% · $0.12".
func defaultStatusLine(payload []byte) string {
	var p struct {
		Model struct {
			DisplayName string `json:"display_name"`
		} `json:"model"`
		Cost struct {
			TotalCostUSD float64 `json:"total_cost_usd"`
		} `json:"cost"`
		Context *struct {
			Size           float64  `json:"context_window_size"`
			UsedPercentage *float64 `json:"used_percentage"`
			Current        *struct {
				Input       float64 `json:"input_tokens"`
				CacheCreate float64 `json:"cache_creation_input_tokens"`
				CacheRead   float64 `json:"cache_read_input_tokens"`
			} `json:"current_usage"`
		} `json:"context_window"`
	}
	_ = json.Unmarshal(payload, &p)
	parts := []string{"bc"}
	if p.Model.DisplayName != "" {
		parts = append(parts, p.Model.DisplayName)
	}
	if c := p.Context; c != nil {
		switch {
		case c.UsedPercentage != nil:
			parts = append(parts, fmt.Sprintf("ctx %.0f%%", *c.UsedPercentage))
		case c.Current != nil && c.Size > 0:
			parts = append(parts, fmt.Sprintf("ctx %.0f%%", 100*(c.Current.Input+c.Current.CacheCreate+c.Current.CacheRead)/c.Size))
		}
	}
	if p.Cost.TotalCostUSD > 0 {
		parts = append(parts, fmt.Sprintf("$%.2f", p.Cost.TotalCostUSD))
	}
	return strings.Join(parts, " · ")
}
