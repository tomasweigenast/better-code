package telegram

import (
	"context"
	"net/http"
	"strings"
	"testing"
)

// Network errors are logged: they must not carry the bot token.
func TestErrorsHideToken(t *testing.T) {
	a := &api{base: "http://127.0.0.1:1/botSECRET", http: http.DefaultClient}
	err := a.call(context.Background(), "getUpdates", nil, nil)
	if err == nil || strings.Contains(err.Error(), "SECRET") {
		t.Fatalf("err = %v", err)
	}
}
