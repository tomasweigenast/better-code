package main

import (
	"bytes"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"strings"

	"github.com/tomasweigenast/better-code/internal/agent"
	"github.com/tomasweigenast/better-code/internal/hooks"
	"github.com/tomasweigenast/better-code/skills"
)

const suggestedUsage = `usage: bc suggested [dir] [--global] [--dry-run] [--force] [--only skills,hooks,backends] [--uninstall]

Installs what better-code recommends to save tokens:
  skills    bc-* skills (ask, delegate, review, tests, read, plan) in .claude/skills
  hooks     read guard: PreToolUse Read|Bash blocks unbounded reads of big files
  backends  ~/.better-code/backends.yml example (opencode, cmd, codex, gemini)

Project scope writes <dir>/.claude/{skills,settings.local.json}; --global writes
~/.claude/{skills,settings.json}. Re-running is safe; --uninstall removes only
what bc installed and left unchanged.`

func suggestedCmd(args []string) error {
	fs := flag.NewFlagSet("suggested", flag.ContinueOnError)
	global := fs.Bool("global", false, "install for every project (~/.claude)")
	dry := fs.Bool("dry-run", false, "show what would change")
	force := fs.Bool("force", false, "overwrite skills you edited")
	only := fs.String("only", "skills,hooks,backends", "comma-separated subset")
	uninstall := fs.Bool("uninstall", false, "remove what bc installed")
	fs.Usage = func() { fmt.Fprintln(os.Stderr, suggestedUsage) }
	var pos []string
	for len(args) > 0 { // allow the dir before or after the flags
		if err := fs.Parse(args); err != nil {
			return err
		}
		if fs.NArg() == 0 {
			break
		}
		pos = append(pos, fs.Arg(0))
		args = fs.Args()[1:]
	}
	want := map[string]bool{}
	for _, p := range strings.Split(*only, ",") {
		switch p = strings.TrimSpace(p); p {
		case "skills", "hooks", "backends":
			want[p] = true
		case "":
		default:
			return fmt.Errorf("--only: unknown item %q (skills, hooks, backends)", p)
		}
	}
	base, settings := "", ""
	if *global {
		h, err := os.UserHomeDir()
		if err != nil {
			return err
		}
		base, settings = filepath.Join(h, ".claude"), filepath.Join(h, ".claude", "settings.json")
	} else {
		dir := "."
		if len(pos) > 0 {
			dir = pos[0]
		}
		abs, err := filepath.Abs(dir)
		if err != nil {
			return err
		}
		base, settings = filepath.Join(abs, ".claude"), filepath.Join(abs, ".claude", "settings.local.json")
	}
	exe, err := os.Executable()
	if err != nil {
		return err
	}
	s := suggested{skillsRoot: filepath.Join(base, "skills"), settings: settings,
		backends: filepath.Join(store().Home, "backends.yml"), bcPath: exe, dry: *dry, force: *force}
	prefix := ""
	if *dry {
		prefix = "(dry-run) "
	}
	for _, item := range []string{"skills", "hooks", "backends"} {
		if !want[item] {
			continue
		}
		var lines []string
		if *uninstall {
			lines, err = s.remove(item)
		} else {
			lines, err = s.install(item)
		}
		for _, l := range lines {
			fmt.Println(prefix + l)
		}
		if err != nil {
			return err
		}
	}
	return nil
}

type suggested struct {
	skillsRoot, settings, backends, bcPath string
	dry, force                             bool
}

func (s suggested) install(item string) ([]string, error) {
	var out []string
	switch item {
	case "skills":
		for _, n := range skills.Names() {
			st := skills.Status(s.skillsRoot, n)
			switch {
			case st == skills.Current:
				out = append(out, "= skill "+n+" (al día)")
				continue
			case st == skills.Modified && !s.force:
				out = append(out, "! skill "+n+" editada: no se pisa (usá --force)")
				continue
			}
			if !s.dry {
				if _, err := skills.Install(s.skillsRoot, n); err != nil {
					return out, err
				}
			}
			mark := "+ skill "
			if st == skills.Outdated {
				mark = "↑ skill (actualizada) "
			}
			out = append(out, mark+n+" → "+filepath.Join(s.skillsRoot, n))
		}
	case "hooks":
		e := hooks.ReadGuardEntry(s.bcPath)
		miss, err := hooks.Plan(s.settings, []hooks.Entry{e})
		if err != nil {
			return out, err
		}
		if len(miss) == 0 {
			return append(out, "= hook read-guard (ya instalado en "+s.settings+")"), nil
		}
		if !s.dry {
			if _, err := hooks.Merge(s.settings, miss); err != nil {
				return out, err
			}
		}
		out = append(out, fmt.Sprintf("+ hook PreToolUse %s → %s", e.Matcher, s.settings))
	case "backends":
		if _, err := os.Stat(s.backends); err == nil {
			return append(out, "= backends "+s.backends+" (existe, no se toca)"), nil
		}
		if !s.dry {
			if err := os.MkdirAll(filepath.Dir(s.backends), 0o700); err != nil {
				return out, err
			}
			if err := os.WriteFile(s.backends, []byte(agent.Example), 0o600); err != nil {
				return out, err
			}
		}
		out = append(out, "+ backends de ejemplo → "+s.backends+" (probalos con: bc backends test opencode)")
	}
	return out, nil
}

func (s suggested) remove(item string) ([]string, error) {
	var out []string
	switch item {
	case "skills":
		if s.dry {
			for _, n := range skills.Names() {
				if st := skills.Status(s.skillsRoot, n); st != skills.Missing {
					out = append(out, fmt.Sprintf("- skill %s (%s)", n, st))
				}
			}
			return out, nil
		}
		rm, skip, err := skills.Uninstall(s.skillsRoot)
		for _, n := range rm {
			out = append(out, "- skill "+n)
		}
		for _, n := range skip {
			out = append(out, "! skill "+n+" editada: se conserva")
		}
		return out, err
	case "hooks":
		e := []hooks.Entry{hooks.ReadGuardEntry(s.bcPath)}
		if s.dry {
			miss, err := hooks.Plan(s.settings, e)
			if err == nil && len(miss) == 0 {
				out = append(out, "- hook read-guard de "+s.settings)
			}
			return out, err
		}
		n, err := hooks.Unmerge(s.settings, e)
		if n > 0 {
			out = append(out, "- hook read-guard de "+s.settings)
		}
		return out, err
	case "backends":
		b, err := os.ReadFile(s.backends)
		if err != nil {
			return out, nil
		}
		if !bytes.Equal(b, []byte(agent.Example)) {
			return append(out, "! "+s.backends+" editado: se conserva"), nil
		}
		if !s.dry {
			if err := os.Remove(s.backends); err != nil {
				return out, err
			}
		}
		out = append(out, "- "+s.backends)
	}
	return out, nil
}
