package hooks

import (
	"bufio"
	"encoding/json"
	"fmt"
	"os"
	"path/filepath"
	"strconv"
	"strings"
)

// ReadGuardMatcher is the PreToolUse matcher of the read guard.
const ReadGuardMatcher = "Read|Bash"

const readGuardReason = "Archivo grande (%s, más de %d líneas). No lo leas entero: usá Read con offset/limit, " +
	"`rg -n -C 3 <patrón> <archivo>` o `sed -n 'A,Bp'`. Si necesitás entenderlo completo, delegá: " +
	"bc delegate read --path <archivo> --brief \"<pregunta>\" (ver skill bc-read)."

// Deny builds a PreToolUse deny decision.
func Deny(reason string) string {
	var sb strings.Builder
	enc := json.NewEncoder(&sb)
	enc.SetEscapeHTML(false)
	_ = enc.Encode(map[string]any{"hookSpecificOutput": map[string]any{
		"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": reason,
	}})
	return strings.TrimSpace(sb.String())
}

type toolCall struct {
	ToolName  string `json:"tool_name"`
	Cwd       string `json:"cwd"`
	ToolInput struct {
		FilePath string          `json:"file_path"`
		Limit    json.RawMessage `json:"limit"`
		Command  string          `json:"command"`
	} `json:"tool_input"`
}

// ReadGuard decides on a PreToolUse payload for Read or Bash. It returns the
// deny JSON, or "" to let the call through. Any doubt lets it through.
func ReadGuard(payload []byte, minLines int) string {
	if minLines <= 0 {
		return ""
	}
	var c toolCall
	if json.Unmarshal(payload, &c) != nil {
		return ""
	}
	root := c.Cwd
	if p := os.Getenv("CLAUDE_PROJECT_DIR"); p != "" {
		root = p
	}
	if root == "" {
		return ""
	}
	var files []string
	switch c.ToolName {
	case "Read":
		if n, ok := number(c.ToolInput.Limit); ok && n <= minLines {
			return ""
		}
		files = []string{c.ToolInput.FilePath}
	case "Bash":
		files = bashFiles(c.ToolInput.Command, minLines)
	default:
		return ""
	}
	for _, f := range files {
		if f == "" {
			continue
		}
		if !filepath.IsAbs(f) {
			f = filepath.Join(c.Cwd, f)
		}
		if !inside(root, f) || binaryExt(f) {
			continue
		}
		if bigFile(f, minLines) {
			rel, _ := filepath.Rel(root, f)
			return Deny(fmt.Sprintf(readGuardReason, rel, minLines))
		}
	}
	return ""
}

func number(raw json.RawMessage) (int, bool) {
	if len(raw) == 0 || string(raw) == "null" {
		return 0, false
	}
	var f float64
	if json.Unmarshal(raw, &f) == nil {
		return int(f), true
	}
	var s string
	if json.Unmarshal(raw, &s) == nil {
		n, err := strconv.Atoi(s)
		return n, err == nil
	}
	return 0, false
}

func inside(root, f string) bool {
	rel, err := filepath.Rel(root, f)
	return err == nil && rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))
}

func binaryExt(f string) bool {
	switch strings.ToLower(filepath.Ext(f)) {
	case ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".pdf", ".zip", ".gz", ".tar", ".woff", ".woff2", ".ttf", ".otf":
		return true
	}
	return false
}

// bigFile reports whether f is a regular file with more than n lines.
func bigFile(f string, n int) bool {
	fh, err := os.Open(f)
	if err != nil {
		return false
	}
	defer fh.Close()
	if fi, err := fh.Stat(); err != nil || !fi.Mode().IsRegular() {
		return false
	}
	r := bufio.NewReaderSize(fh, 64<<10)
	lines := 0
	for {
		chunk, err := r.ReadSlice('\n')
		if len(chunk) > 0 && chunk[len(chunk)-1] == '\n' {
			lines++
			if lines > n {
				return true
			}
		}
		if err == bufio.ErrBufferFull {
			continue
		}
		if err != nil { // io.EOF included
			return false
		}
	}
}

// bashFiles returns the files a simple cat/head/tail/less/more command would
// dump unbounded. Anything with shell syntax, or bounded, returns nil.
func bashFiles(cmd string, minLines int) []string {
	if strings.ContainsAny(cmd, "|&;<>()$`*?[]{}\n\\") {
		return nil
	}
	toks, ok := split(cmd)
	if !ok || len(toks) < 2 {
		return nil
	}
	prog := filepath.Base(toks[0])
	var files []string
	bounded := false
	switch prog {
	case "cat", "less", "more":
		for _, t := range toks[1:] {
			if strings.HasPrefix(t, "-") {
				continue
			}
			files = append(files, t)
		}
		return files
	case "head", "tail":
		args := toks[1:]
		lines := -1
		for i := 0; i < len(args); i++ {
			t := args[i]
			switch {
			case t == "-n" || t == "--lines":
				if i+1 >= len(args) {
					return nil
				}
				i++
				lines = atoiLines(args[i])
			case strings.HasPrefix(t, "--lines="):
				lines = atoiLines(strings.TrimPrefix(t, "--lines="))
			case strings.HasPrefix(t, "-n"):
				lines = atoiLines(t[2:])
			case len(t) > 1 && t[0] == '-' && isDigits(t[1:]):
				lines = atoiLines(t[1:])
			case strings.HasPrefix(t, "-"):
				return nil // -f, -c, unknown flags: let it through
			default:
				files = append(files, t)
			}
		}
		if lines < 0 {
			bounded = true // default is 10 lines
		} else if lines <= minLines {
			bounded = true
		}
		if bounded {
			return nil
		}
		return files
	}
	return nil
}

func atoiLines(s string) int {
	if strings.HasPrefix(s, "+") { // tail -n +N: from line N to the end
		return 1 << 30
	}
	n, err := strconv.Atoi(s)
	if err != nil {
		return 1 << 30
	}
	return n
}

func isDigits(s string) bool {
	for _, r := range s {
		if r < '0' || r > '9' {
			return false
		}
	}
	return s != ""
}

// split tokenizes a command line with simple single/double quotes.
func split(s string) ([]string, bool) {
	var toks []string
	var cur strings.Builder
	in, quote := false, rune(0)
	for _, r := range s {
		switch {
		case quote != 0:
			if r == quote {
				quote = 0
			} else {
				cur.WriteRune(r)
			}
		case r == '\'' || r == '"':
			quote, in = r, true
		case r == ' ' || r == '\t':
			if in {
				toks = append(toks, cur.String())
				cur.Reset()
				in = false
			}
		default:
			cur.WriteRune(r)
			in = true
		}
	}
	if quote != 0 {
		return nil, false
	}
	if in {
		toks = append(toks, cur.String())
	}
	return toks, true
}
