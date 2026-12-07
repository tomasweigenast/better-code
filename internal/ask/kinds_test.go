package ask

import (
	"strings"
	"testing"
)

func TestValidate(t *testing.T) {
	for _, tc := range []struct {
		q  Question
		ok bool
	}{
		{Question{Text: "¿qué nombre?"}, true},
		{Question{Text: "x", Options: []string{"a", "b"}}, false},
		{Question{Text: "x", Kind: KindSingle, Options: []string{"a"}}, false},
		{Question{Text: "x", Kind: KindSingle, Options: []string{"a", "b"}, Recommended: 2}, false},
		{Question{Text: "x", Kind: KindMulti, Options: []string{"a", "b"}, Recommended: 1}, true},
	} {
		if err := tc.q.Validate(); (err == nil) != tc.ok {
			t.Errorf("%+v: err=%v", tc.q, err)
		}
	}
}

func TestRenderChoices(t *testing.T) {
	single := Question{Text: "¿b == 0?", Kind: KindSingle, Options: []string{"ZeroDivisionError", "None"}, Recommended: 0}
	got, err := single.Render(Reply{Selected: []int{0}, Notes: map[int]string{0: "con mensaje en español"}})
	if err != nil || !strings.Contains(got, "Respuesta: ZeroDivisionError (la recomendada)") || !strings.Contains(got, "con mensaje en español") {
		t.Fatal(got, err)
	}
	if _, err := single.Render(Reply{Selected: []int{0}, Other: "nan"}); err == nil {
		t.Fatal("single admits one choice")
	}
	if got, _ := single.Render(Reply{Other: "devolver nan"}); !strings.Contains(got, "otra") {
		t.Fatal(got)
	}
	multi := Question{Text: "¿qué tests?", Kind: KindMulti, Options: []string{"unit", "cli", "fuzz"}, Recommended: 0}
	got, err = multi.Render(Reply{Selected: []int{2, 0}, Other: "doctest", Text: "rápido"})
	if err != nil || !strings.Contains(got, "- unit\n- fuzz\n- Otra: doctest") || !strings.Contains(got, "Comentario: rápido") {
		t.Fatal(got, err)
	}
	if _, err := multi.Render(Reply{}); err == nil {
		t.Fatal("empty reply")
	}
}

func TestParseReplyAndAnswer(t *testing.T) {
	q := Question{Kind: KindMulti, Options: []string{"a", "b", "c"}}
	if r := q.ParseReply("1, 3"); len(r.Selected) != 2 || r.Selected[1] != 2 {
		t.Fatal(r)
	}
	if r := q.ParseReply("ninguna"); r.Other != "ninguna" {
		t.Fatal(r)
	}
	if r := q.ParseReply("9"); r.Other != "9" {
		t.Fatal("out of range numbers are free text:", r)
	}
	reg := New()
	asked := reg.Ask(Question{Text: "¿cuál?", Kind: KindSingle, Options: []string{"a", "b"}, Recommended: 1})
	got, err := reg.Answer(asked.ID, "2")
	if err != nil || got.Answer != "Respuesta: b (la recomendada)" || got.Reply == nil {
		t.Fatal(got, err)
	}
}
