package memory

import (
	"context"
	"crypto/sha256"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
	"time"
)

// A flaky network is retried from scratch; a definitive answer is not.
func TestDownloadRetries(t *testing.T) {
	old := downloadWait
	downloadWait = func(int) time.Duration { return time.Millisecond }
	defer func() { downloadWait = old }()
	for name, tc := range map[string]struct {
		fails, status int
		cut           bool
		tries         int
		err           string
	}{
		"cut connection":   {fails: 2, cut: true, tries: 3},
		"server error":     {fails: 3, status: 502, tries: 4},
		"never comes back": {fails: 99, cut: true, tries: downloadTries, err: "try again"},
		"not found":        {fails: 99, status: 404, tries: 1, err: "HTTP 404"},
	} {
		t.Run(name, func(t *testing.T) {
			n := 0
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
				if n++; n > tc.fails {
					_, _ = w.Write([]byte("whole"))
					return
				}
				if tc.cut {
					w.Header().Set("Content-Length", "100")
					_, _ = w.Write([]byte("partial"))
					panic(http.ErrAbortHandler)
				}
				w.WriteHeader(tc.status)
			}))
			defer srv.Close()
			f, err := os.CreateTemp(t.TempDir(), "d")
			if err != nil {
				t.Fatal(err)
			}
			defer f.Close()
			h := sha256.New()
			err = download(context.Background(), srv.URL, f, h)
			if n != tc.tries {
				t.Errorf("%d tries, want %d", n, tc.tries)
			}
			if tc.err != "" {
				if err == nil || !strings.Contains(err.Error(), tc.err) {
					t.Fatalf("err %v, want %q", err, tc.err)
				}
				return
			}
			want := sha256.Sum256([]byte("whole"))
			if b, _ := os.ReadFile(f.Name()); err != nil || string(b) != "whole" || string(h.Sum(nil)) != string(want[:]) {
				t.Fatalf("err %v, file %q", err, b)
			}
		})
	}
}
