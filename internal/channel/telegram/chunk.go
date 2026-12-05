package telegram

import "strings"

// MaxMessage is below Telegram's 4096-character limit.
const MaxMessage = 4000

// Chunk splits text into pieces of at most max runes, preferring to break at
// newlines. Empty text yields one placeholder chunk so callers always send.
func Chunk(text string, max int) []string {
	text = strings.TrimSpace(text)
	if text == "" {
		return []string{"(sin texto)"}
	}
	var out []string
	r := []rune(text)
	for len(r) > max {
		cut := max
		// look back up to a quarter of the window for a newline
		for i := max; i > max*3/4; i-- {
			if r[i-1] == '\n' {
				cut = i
				break
			}
		}
		out = append(out, strings.TrimRight(string(r[:cut]), "\n"))
		r = []rune(strings.TrimLeft(string(r[cut:]), "\n"))
	}
	if len(r) > 0 {
		out = append(out, string(r))
	}
	return out
}
