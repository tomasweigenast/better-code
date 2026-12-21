package memory

import (
	"regexp"
	"strings"
)

// tokenPatterns are the obvious secrets with a recognizable shape. They run
// after keyValue, which never touches a value that is already redacted.
var tokenPatterns = []struct {
	re   *regexp.Regexp
	repl string
}{
	{regexp.MustCompile(`-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----`), "[REDACTED PRIVATE KEY]"},
	{regexp.MustCompile(`AKIA[0-9A-Z]{16}`), "[REDACTED AWS KEY]"},
	{regexp.MustCompile(`gh[pousr]_[A-Za-z0-9]{30,}`), "[REDACTED GITHUB TOKEN]"},
	{regexp.MustCompile(`github_pat_[A-Za-z0-9_]{30,}`), "[REDACTED GITHUB TOKEN]"},
	{regexp.MustCompile(`sk-[A-Za-z0-9_-]{20,}`), "[REDACTED API KEY]"},
	{regexp.MustCompile(`xox[baprs]-[A-Za-z0-9-]{10,}`), "[REDACTED SLACK TOKEN]"},
	{regexp.MustCompile(`eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}`), "[REDACTED JWT]"},
	{regexp.MustCompile(`(?i)bearer\s+[A-Za-z0-9._~+/=-]{16,}`), "Bearer [REDACTED]"},
	// credentials in a URL: scheme://user:pass@host
	{regexp.MustCompile(`([a-zA-Z][a-zA-Z0-9+.-]*://)[^\s/@:]+:[^\s/@]+@`), "${1}[REDACTED]@"},
}

// keyValue matches "key: value", "key=value", "key": "value" for credential
// keys. Group 1 is the key, 2 the separator, 3 an optional auth scheme, 4 the value.
var keyValue = regexp.MustCompile(`(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|authorization)("?\s*[:=]\s*)((?:(?:bearer|basic)\s+)?)("[^"]*"|'[^']*'|[^\s"',;]+)`)

// Redact replaces obvious secrets in s. Keyed values are redacted only when
// they look like a credential (see secretLike), so ordinary prose such as
// "token: how it is rotated" is left as it is.
func Redact(s string) string {
	s = redactKeyValues(s)
	for _, p := range tokenPatterns {
		s = p.re.ReplaceAllString(s, p.repl)
	}
	return s
}

func redactKeyValues(s string) string {
	idx := keyValue.FindAllStringSubmatchIndex(s, -1)
	if len(idx) == 0 {
		return s
	}
	var b strings.Builder
	last := 0
	for _, m := range idx {
		key := strings.ToLower(s[m[2]:m[3]])
		vs, ve := m[8], m[9]
		val := s[vs:ve]
		if strings.HasPrefix(val, "[REDACTED") {
			continue
		}
		if key != "authorization" && !secretLike(val) {
			continue
		}
		b.WriteString(s[last:vs])
		if q := val[:1]; q == `"` || q == `'` {
			b.WriteString(q + "[REDACTED]" + q) // keep the quotes
		} else {
			b.WriteString("[REDACTED]")
		}
		last = ve
	}
	b.WriteString(s[last:])
	return b.String()
}

// secretLike decides whether a value after a credential key is a secret:
// any quoted value, a long value, a value with a digit (hunter2), or a
// medium one with a symbol. Plain short words after "token:" are prose.
func secretLike(v string) bool {
	if strings.HasPrefix(v, `"`) || strings.HasPrefix(v, `'`) {
		return true
	}
	n := len(v)
	if n >= 16 {
		return true
	}
	hasDigit, hasSymbol := false, false
	for _, c := range v {
		switch {
		case c >= '0' && c <= '9':
			hasDigit = true
		case strings.ContainsRune("-_./+=@#$%!*&^~", c):
			hasSymbol = true
		}
	}
	return (hasDigit && n >= 4) || (hasSymbol && n >= 8)
}
