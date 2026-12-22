package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"os"
	"strconv"
	"strings"
	"time"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
	"github.com/tomasweigenast/better-code/internal/ipc"
	"github.com/tomasweigenast/better-code/internal/memory"
)

const memoryUsage = `usage:
  bc memory status                         engine state (installed, running, extract, llm)
  bc memory enable [--no-extract] [--no-llm] [--backend b] [--model m]
                                           install engram (checksum verified) and turn memory on
  bc memory disable                        turn memory off (the engine stops)
  bc memory search "<texto>" [--limit n] [--json]
                                           find memories of this project (text, then LLM if weak)
  bc memory get <id> [--history] [--json]  one memory (with its earlier revisions)
  bc memory ls [--limit n]                 the most recent memories, pinned marked
  bc memory add --type decision|convention|gotcha|fact --title "..." [--topic k] < contenido
  bc memory edit <id> [--type t] [--title "..."] [--topic k] [< contenido]
  bc memory rm <id> [--hard]               forget a memory
  bc memory pin|unpin <id>                 pinned memories are always injected
  bc memory propose --type t --title "..." [--topic k] < contenido
                                           suggest a memory for approval (agents use this)
  bc memory scan [--focus "..."] [--backend b] [--model m]
                                           an agent analyzes the codebase and proposes memories (default sonnet)
  bc memory pending                        proposals waiting for approval
  bc memory approve <id>... | --all        save proposals
  bc memory reject <id>... [--reason r]    discard proposals
  bc memory context [texto]                what would be injected into an agent's prompt
  bc memory log [--limit n]                recent memory events of this project`

// memoryDo sends one memory action. When the daemon does not answer (a
// sandbox blocking its socket), search and ls read the project's snapshot.
func memoryDo(action string, args any, fallback func() (any, error)) (json.RawMessage, error) {
	cwd, _ := os.Getwd()
	req := ipc.Request{Op: ipc.OpMemory, Action: action, ID: os.Getenv("BC_SESSION_ID"), Dir: cwd, Stage: os.Getenv("BC_ROLE")}
	if args != nil {
		req.Payload, _ = json.Marshal(args)
	}
	resp, err := client.Do(req)
	if err != nil && resp == nil && fallback != nil {
		out, ferr := fallback()
		if ferr != nil {
			return nil, fmt.Errorf("%w (%v)", err, ferr)
		}
		fmt.Fprintln(os.Stderr, "(leído del disco: bc no responde)")
		b, _ := json.Marshal(out)
		return b, nil
	}
	if err != nil {
		return nil, err
	}
	return resp.Output, nil
}

// memoryContextOf asks the daemon for the memory block of dir (the project's
// original directory). "" when memory is off or the daemon does not answer.
func memoryContextOf(dir, query string) string {
	req := ipc.Request{Op: ipc.OpMemory, Action: "context", ID: os.Getenv("BC_SESSION_ID"), Dir: dir, Stage: os.Getenv("BC_ROLE")}
	req.Payload, _ = json.Marshal(memoryArgs{Query: query})
	resp, err := client.DoTimeout(req, 6*time.Second)
	if err != nil || resp == nil || !resp.OK {
		return ""
	}
	var s string
	_ = json.Unmarshal(resp.Output, &s)
	return s
}

// memoryArgs is the payload shape of the memory actions.
type memoryArgs struct {
	ID       int64                `json:"id,omitempty"`
	IDs      []string             `json:"ids,omitempty"`
	Type     string               `json:"type,omitempty"`
	Title    string               `json:"title,omitempty"`
	Content  string               `json:"content,omitempty"`
	Topic    string               `json:"topic,omitempty"`
	Query    string               `json:"query,omitempty"`
	Limit    int                  `json:"limit,omitempty"`
	Hard     bool                 `json:"hard,omitempty"`
	Pinned   bool                 `json:"pinned,omitempty"`
	History  bool                 `json:"history,omitempty"`
	Reason   string               `json:"reason,omitempty"`
	Status   string               `json:"status,omitempty"`
	Author   string               `json:"author,omitempty"`
	Source   string               `json:"source,omitempty"`
	Explicit bool                 `json:"explicit,omitempty"`
	Focus    string               `json:"focus,omitempty"`
	Backend  string               `json:"backend,omitempty"`
	Model    string               `json:"model,omitempty"`
	Edit     *memory.ProposalEdit `json:"edit,omitempty"`
	Patch    *memory.Patch        `json:"patch,omitempty"`
}

// memoryCmd is `bc memory ...`.
func memoryCmd(args []string) error {
	if len(args) == 0 {
		return errors.New(memoryUsage)
	}
	sub, rest := args[0], args[1:]
	fs := flag.NewFlagSet("memory "+sub, flag.ContinueOnError)
	fs.Usage = func() { fmt.Fprintln(os.Stderr, memoryUsage) }
	jsonOut := fs.Bool("json", false, "print JSON")
	limit := fs.Int("limit", 0, "how many")
	history := fs.Bool("history", false, "with earlier revisions")
	hard := fs.Bool("hard", false, "delete for good")
	all := fs.Bool("all", false, "every pending proposal")
	typ := fs.String("type", "", "decision, convention, gotcha or fact")
	title := fs.String("title", "", "one line")
	topic := fs.String("topic", "", "stable topic key: saving again with it updates the memory")
	reason := fs.String("reason", "", "why it is rejected")
	noExtract := fs.Bool("no-extract", false, "enable: do not extract memories from runs")
	noLLM := fs.Bool("no-llm", false, "enable: no LLM recall step")
	backend := fs.String("backend", "", "enable: backend of the memory role; scan: backend of the agent")
	model := fs.String("model", "", "enable: model of the memory role; scan: model of the agent")
	focus := fs.String("focus", "", "scan: what to look at")
	pos, err := splitFlags(fs, rest)
	if err != nil {
		return err
	}
	cwd, _ := os.Getwd()
	switch sub {
	case "status":
		return printMemoryStatus(*jsonOut)
	case "enable":
		return memoryEnable(*noExtract, *noLLM, *backend, *model)
	case "disable":
		_, err := memoryDo("disable", nil, nil)
		if err == nil {
			fmt.Println("memoria desactivada")
		}
		return err
	case "search":
		q := strings.TrimSpace(strings.Join(pos, " "))
		if q == "" {
			return errors.New("usage: bc memory search \"<texto>\"")
		}
		a := memoryArgs{Query: q, Limit: *limit, Explicit: true, Author: os.Getenv("BC_AGENT")}
		var res memory.Result
		out, err := memoryDo("search", a, func() (any, error) {
			p, err := memory.Resolve(ipc.Home(), cwd)
			if err != nil {
				return nil, err
			}
			ms, err := memory.ReadSnapshot(ipc.Home(), p, q, *limit)
			return memory.Result{Hits: ms, Method: "snapshot", Note: "copia de solo lectura"}, err
		})
		if err != nil {
			return err
		}
		if err := json.Unmarshal(out, &res); err != nil {
			return err
		}
		return printResult(res, *jsonOut)
	case "get":
		id, err := idArg(pos)
		if err != nil {
			return err
		}
		out, err := memoryDo("get", memoryArgs{ID: id, History: *history}, func() (any, error) {
			p, err := memory.Resolve(ipc.Home(), cwd)
			if err != nil {
				return nil, err
			}
			ms, err := memory.ReadSnapshot(ipc.Home(), p, "", 100000)
			if err != nil {
				return nil, err
			}
			for _, m := range ms {
				if m.ID == id {
					return m, nil
				}
			}
			return nil, fmt.Errorf("no hay una memoria con id %d en la copia", id)
		})
		if err != nil {
			return err
		}
		var m memory.Memory
		if err := json.Unmarshal(out, &m); err != nil {
			return err
		}
		return printMemory(m, *jsonOut)
	case "ls":
		out, err := memoryDo("ls", memoryArgs{Limit: *limit}, func() (any, error) {
			p, err := memory.Resolve(ipc.Home(), cwd)
			if err != nil {
				return nil, err
			}
			return memory.ReadSnapshot(ipc.Home(), p, "", *limit)
		})
		if err != nil {
			return err
		}
		var ms []memory.Memory
		if err := json.Unmarshal(out, &ms); err != nil {
			return err
		}
		return printList(ms, *jsonOut)
	case "add":
		content, err := contentArg()
		if err != nil {
			return err
		}
		out, err := memoryDo("add", memoryArgs{Type: *typ, Title: *title, Content: content, Topic: *topic, Author: os.Getenv("BC_AGENT")}, nil)
		if err != nil {
			return err
		}
		return printJSONOr(out, *jsonOut, func(m memory.Memory) string { return fmt.Sprintf("guardado #%d", m.ID) })
	case "edit", "update":
		if len(pos) == 0 {
			return errors.New("usage: bc memory update <id> | edit <proposal-id>")
		}
		content, err := contentArg()
		if err != nil {
			return err
		}
		if strings.HasPrefix(pos[0], "p") {
			e := memory.ProposalEdit{}
			if flagSet(fs, "type") {
				e.Type = typ
			}
			if flagSet(fs, "title") {
				e.Title = title
			}
			if flagSet(fs, "topic") {
				e.TopicKey = topic
			}
			if content != "" {
				e.Content = &content
			}
			out, err := memoryDo("edit", memoryArgs{IDs: pos[:1], Edit: &e}, nil)
			if err != nil {
				return err
			}
			fmt.Printf("propuesta %s actualizada\n", pos[0])
			_ = out
			return nil
		}
		id, err := idArg(pos)
		if err != nil {
			return err
		}
		patch := memory.Patch{}
		if flagSet(fs, "type") {
			patch.Type = typ
		}
		if flagSet(fs, "title") {
			patch.Title = title
		}
		if flagSet(fs, "topic") {
			patch.TopicKey = topic
		}
		if content != "" {
			patch.Content = &content
		}
		out, err := memoryDo("update", memoryArgs{ID: id, Patch: &patch}, nil)
		if err != nil {
			return err
		}
		return printJSONOr(out, *jsonOut, func(m memory.Memory) string { return fmt.Sprintf("actualizado #%d", m.ID) })
	case "rm":
		id, err := idArg(pos)
		if err != nil {
			return err
		}
		_, err = memoryDo("rm", memoryArgs{ID: id, Hard: *hard}, nil)
		if err == nil {
			fmt.Printf("borrado #%d\n", id)
		}
		return err
	case "pin", "unpin":
		id, err := idArg(pos)
		if err != nil {
			return err
		}
		out, err := memoryDo("pin", memoryArgs{ID: id, Pinned: sub == "pin"}, nil)
		if err != nil {
			return err
		}
		return printJSONOr(out, *jsonOut, func(m memory.Memory) string { return fmt.Sprintf("%s #%d", sub+"ned", m.ID) })
	case "scan":
		out, err := memoryDo("scan", memoryArgs{Focus: *focus, Backend: *backend, Model: *model}, nil)
		if err != nil {
			return err
		}
		if *jsonOut {
			return printRaw(out)
		}
		var r struct{ Agent string }
		_ = json.Unmarshal(out, &r)
		fmt.Printf("analizando el código con %s, en segundo plano. Se ve en vivo en el dashboard (bc agents ls para detenerlo).\nCuando termine: bc memory pending, y bc memory approve <id>... | --all\n", r.Agent)
		return nil
	case "propose":
		content, err := contentArg()
		if err != nil {
			return err
		}
		src := os.Getenv("BC_MEMORY_SOURCE")
		out, err := memoryDo("propose", memoryArgs{Type: *typ, Title: *title, Content: content, Topic: *topic,
			Author: os.Getenv("BC_AGENT"), Source: src}, nil)
		if err != nil {
			return err
		}
		var r struct {
			Proposal memory.Proposal `json:"proposal"`
			Skipped  bool            `json:"skipped"`
		}
		if err := json.Unmarshal(out, &r); err != nil {
			return err
		}
		if *jsonOut {
			return printRaw(out)
		}
		if r.Skipped {
			fmt.Printf("ya existe (%s): %s\n", r.Proposal.Status, r.Proposal.Title)
			return nil
		}
		fmt.Printf("propuesta %s: %s\n", r.Proposal.ID, r.Proposal.Title)
		return nil
	case "pending":
		out, err := memoryDo("pending", memoryArgs{}, nil)
		if err != nil {
			return err
		}
		var ps []memory.Proposal
		if err := json.Unmarshal(out, &ps); err != nil {
			return err
		}
		return printProposals(ps, *jsonOut)
	case "approve", "reject":
		ids := pos
		if sub == "approve" && *all {
			out, err := memoryDo("pending", memoryArgs{}, nil)
			if err != nil {
				return err
			}
			var ps []memory.Proposal
			if err := json.Unmarshal(out, &ps); err != nil {
				return err
			}
			ids = nil
			for _, p := range ps {
				ids = append(ids, p.ID)
			}
		}
		if len(ids) == 0 {
			return fmt.Errorf("usage: bc memory %s <proposal-id>...", sub)
		}
		out, err := memoryDo(sub, memoryArgs{IDs: ids, Reason: *reason}, nil)
		if err != nil {
			return err
		}
		if *jsonOut {
			return printRaw(out)
		}
		var rs []memory.ApproveResult
		if err := json.Unmarshal(out, &rs); err != nil {
			return err
		}
		for _, r := range rs {
			switch {
			case r.Error != "":
				fmt.Printf("%s: error: %s\n", r.ID, r.Error)
			case r.Memory != nil:
				fmt.Printf("%s: guardado #%d\n", r.ID, r.Memory.ID)
			default:
				fmt.Printf("%s: %s\n", r.ID, sub+"do")
			}
		}
		return nil
	case "context":
		out, err := memoryDo("context", memoryArgs{Query: strings.Join(pos, " ")}, nil)
		if err != nil {
			return err
		}
		var s string
		if err := json.Unmarshal(out, &s); err != nil {
			return err
		}
		if s == "" {
			fmt.Println("(nada que inyectar)")
		}
		fmt.Print(s)
		return nil
	case "log":
		out, err := memoryDo("activity", memoryArgs{Limit: *limit}, nil)
		if err != nil {
			return err
		}
		var evs []memory.Event
		if err := json.Unmarshal(out, &evs); err != nil {
			return err
		}
		for _, e := range evs {
			fmt.Printf("%s\t%s\t%s\t%s\n", e.Time.Local().Format("15:04:05"), e.Kind, e.Title+e.Query, memWho(e))
		}
		return nil
	}
	return fmt.Errorf("unknown memory command %q\n%s", sub, memoryUsage)
}

// memWho labels an event's author.
func memWho(e memory.Event) string {
	return strings.Trim(strings.Join([]string{e.Author, e.Stage, e.Role}, " · "), " · ")
}

// flagSet reports whether flag name was given on the command line.
func flagSet(fs *flag.FlagSet, name string) bool {
	seen := false
	fs.Visit(func(f *flag.Flag) {
		if f.Name == name {
			seen = true
		}
	})
	return seen
}

// splitFlags parses flags that may appear before or after positional args.
func splitFlags(fs *flag.FlagSet, args []string) ([]string, error) {
	var pos []string
	for len(args) > 0 {
		if err := fs.Parse(args); err != nil {
			return nil, err
		}
		if fs.NArg() == 0 {
			break
		}
		pos = append(pos, fs.Arg(0))
		args = fs.Args()[1:]
	}
	return pos, nil
}

func idArg(pos []string) (int64, error) {
	if len(pos) == 0 {
		return 0, errors.New("an id is required")
	}
	id, err := strconv.ParseInt(pos[0], 10, 64)
	if err != nil {
		return 0, fmt.Errorf("%q is not a memory id", pos[0])
	}
	return id, nil
}

// contentArg is the memory text: stdin when it is piped.
func contentArg() (string, error) {
	b, err := readInput("")
	if err != nil {
		return "", err
	}
	return strings.TrimSpace(string(b)), nil
}

func printMemoryStatus(jsonOut bool) error {
	out, err := memoryDo("status", nil, nil)
	if err != nil {
		return err
	}
	if jsonOut {
		return printRaw(out)
	}
	var st struct {
		Enabled   bool   `json:"enabled"`
		Installed bool   `json:"installed"`
		Version   string `json:"version"`
		Running   bool   `json:"running"`
		Extract   bool   `json:"extract"`
		LLMRecall bool   `json:"llm_recall"`
		Backend   string `json:"backend"`
		Model     string `json:"model"`
		Engram    struct {
			Error string `json:"error"`
		} `json:"engram"`
	}
	if err := json.Unmarshal(out, &st); err != nil {
		return err
	}
	fmt.Printf("memoria: %s\n", onOff(st.Enabled))
	fmt.Printf("engram %s: %s\n", st.Version, map[bool]string{true: "instalado", false: "no instalado"}[st.Installed])
	fmt.Printf("motor: %s\n", map[bool]string{true: "corriendo", false: "no corre"}[st.Running])
	if st.Engram.Error != "" {
		fmt.Printf("error: %s\n", st.Engram.Error)
	}
	fmt.Printf("extracción: %s · recuerdo con LLM: %s (%s/%s)\n", onOff(st.Extract), onOff(st.LLMRecall), st.Backend, st.Model)
	return nil
}

func onOff(b bool) string {
	if b {
		return "activada"
	}
	return "desactivada"
}

// memoryEnable turns memory on. It asks the daemon when it runs (which
// installs and starts the engine); otherwise it installs and writes the
// config itself, and the daemon starts the engine next time.
func memoryEnable(noExtract, noLLM bool, backend, model string) error {
	cfg, err := globalcfg.Load()
	if err != nil {
		return err
	}
	m := cfg.MemorySettings()
	m.Enabled = true
	if noExtract {
		m.Extract = false
	}
	if noLLM {
		m.LLMRecall = false
	}
	if backend != "" {
		m.Backend = backend
	}
	if model != "" {
		m.Model = model
	}
	if _, err := client.DoTimeout(ipc.Request{Op: ipc.OpVersion}, 500*time.Millisecond); err != nil {
		// Daemon not running: install here and write the config.
		fmt.Fprintln(os.Stderr, "descargando engram", memory.EngramVersion, "…")
		if _, err := memory.Install(context.Background(), ipc.Home()); err != nil {
			return err
		}
		cfg.Memory = &m
		if err := globalcfg.Save(cfg); err != nil {
			return err
		}
		fmt.Println("memoria activada; el daemon la inicia en su próximo arranque")
		return nil
	}
	// The daemon installs (if needed), records the config and starts the engine.
	if noExtract || noLLM || backend != "" || model != "" {
		cfg.Memory = &m
		if err := globalcfg.Save(cfg); err != nil {
			return err
		}
	}
	out, err := memoryDo("enable", nil, nil)
	if err != nil {
		return err
	}
	var st struct {
		Starting bool `json:"starting"`
	}
	_ = json.Unmarshal(out, &st)
	if st.Starting {
		fmt.Println("memoria activada; el motor todavía está arrancando (bc memory status para verlo)")
		return nil
	}
	fmt.Println("memoria activada")
	return nil
}

func printResult(res memory.Result, jsonOut bool) error {
	if jsonOut {
		b, _ := json.Marshal(res)
		fmt.Println(string(b))
		return nil
	}
	if res.Note != "" {
		fmt.Fprintf(os.Stderr, "(%s)\n", res.Note)
	}
	if len(res.Hits) == 0 {
		fmt.Println("sin resultados")
		return nil
	}
	fmt.Print(memory.FormatMemories(res.Hits))
	return nil
}

func printMemory(m memory.Memory, jsonOut bool) error {
	if jsonOut {
		b, _ := json.Marshal(m)
		fmt.Println(string(b))
		return nil
	}
	fmt.Printf("#%d [%s] %s\n%s\n", m.ID, m.Type, m.Title, memWho(memory.Event{Author: m.Author, Stage: m.Stage, Role: m.Role}))
	fmt.Printf("\n%s\n", m.Content)
	for _, h := range m.History {
		fmt.Printf("\n--- antes (%s): %s\n%s\n", h.UpdatedAt.Local().Format("2006-01-02 15:04"), h.Title, h.Content)
	}
	return nil
}

func printList(ms []memory.Memory, jsonOut bool) error {
	if jsonOut {
		b, _ := json.Marshal(ms)
		fmt.Println(string(b))
		return nil
	}
	if len(ms) == 0 {
		fmt.Println("sin memorias")
		return nil
	}
	fmt.Print(memory.FormatMemories(ms))
	return nil
}

func printProposals(ps []memory.Proposal, jsonOut bool) error {
	if jsonOut {
		b, _ := json.Marshal(ps)
		fmt.Println(string(b))
		return nil
	}
	if len(ps) == 0 {
		fmt.Println("sin propuestas pendientes")
		return nil
	}
	for _, p := range ps {
		fmt.Printf("%s\t%s\t%s\t%s\n", p.ID, p.Type, p.Title, p.Source.Author)
	}
	return nil
}

func printRaw(b []byte) error {
	fmt.Println(string(b))
	return nil
}

// printJSONOr prints a memory's JSON, or its one-line summary.
func printJSONOr(out []byte, jsonOut bool, summary func(memory.Memory) string) error {
	if jsonOut {
		return printRaw(out)
	}
	var m memory.Memory
	if err := json.Unmarshal(out, &m); err != nil {
		return err
	}
	fmt.Println(summary(m))
	return nil
}
