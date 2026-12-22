package memory

import "testing"

func TestRedactCombinations(t *testing.T) {
	cases := []struct{ in, want string }{
		{"Token: sk-abcdefghijklmnopqrstuvwx", "Token: [REDACTED]"},
		{"token=sk-abcdefghijklmnopqrstuvwx", "token=[REDACTED]"},
		{"Authorization: Bearer abc", "Authorization: Bearer [REDACTED]"},
		{"Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123", "Authorization: Bearer [REDACTED]"},
		{`password="a b c"`, `password="[REDACTED]"`},
		{"password='hunter two'", "password='[REDACTED]'"},
		{`{"password": "x y", "user": "ana"}`, `{"password": "[REDACTED]", "user": "ana"}`},
		{`{"api_key": "abc123def456"}`, `{"api_key": "[REDACTED]"}`},
		{"https://ana:s3cr3tpass@db.example.com/x", "https://[REDACTED]@db.example.com/x"},
		{"api_key=AKIAABCDEFGHIJKLMNOP", "api_key=[REDACTED]"},
		{"password=hunter2", "password=[REDACTED]"},
		{"Authorization: abc", "Authorization: [REDACTED]"},
		{"secret: ghp_abcdefghijklmnopqrstuvwxyz0123456789", "secret: [REDACTED]"},
	}
	for _, c := range cases {
		if got := Redact(c.in); got != c.want {
			t.Errorf("Redact(%q)\n got %q\nwant %q", c.in, got, c.want)
		}
	}
}

func TestRedactKeepsProse(t *testing.T) {
	for _, s := range []string{
		"token: how it is rotated",
		"password = required field",
		"El campo token: se rota cada 90 días",
		"secret: required",
		"Usar Bearer tokens en el header",
	} {
		if got := Redact(s); got != s {
			t.Errorf("prose changed: %q -> %q", s, got)
		}
	}
}

func TestRedactIsIdempotent(t *testing.T) {
	for _, s := range []string{"Token: sk-abcdefghijklmnopqrstuvwx", "password=\"a b\"", "https://u:p@h"} {
		once := Redact(s)
		if twice := Redact(once); twice != once {
			t.Errorf("not idempotent: %q -> %q -> %q", s, once, twice)
		}
	}
}
