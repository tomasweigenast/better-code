package telegram

import "github.com/tomasweigenast/better-code/internal/transcript"

func lastText(path string) string {
	s, _ := transcript.LastAssistantText(path)
	return s
}
