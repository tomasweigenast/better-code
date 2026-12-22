package dashboard

import (
	"os"
	"testing"
)

// TestMain keeps the whole run out of the real ~/.better-code. t.Setenv is not
// enough: a session that ends after its test still writes, when BC_HOME is
// already back to its old value.
func TestMain(m *testing.M) {
	dir, err := os.MkdirTemp("", "bct")
	if err != nil {
		panic(err)
	}
	os.Setenv("BC_HOME", dir)
	code := m.Run()
	_ = os.RemoveAll(dir)
	os.Exit(code)
}
