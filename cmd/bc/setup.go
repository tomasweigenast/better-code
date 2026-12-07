package main

import (
	"flag"
	"fmt"
	"os"
	"os/exec"
	"runtime"

	"gopkg.in/yaml.v3"

	"github.com/tomasweigenast/better-code/internal/client"
	"github.com/tomasweigenast/better-code/internal/configui"
	"github.com/tomasweigenast/better-code/internal/globalcfg"
)

// firstRun asks for the global settings the first time bc is used from a
// terminal. Without one nothing is written and the defaults apply.
func firstRun(cmd string) {
	switch cmd {
	case "daemon", "hook", "setup", "version", "--version", "-v", "help", "-h", "--help":
		return
	}
	if globalcfg.Exists() || !configui.Interactive() {
		return
	}
	fmt.Fprintln(os.Stderr, "Primera vez con bc: elegí la configuración global (se puede cambiar con `bc setup`).")
	fmt.Fprintln(os.Stderr)
	if err := editGlobal(); err != nil {
		fmt.Fprintln(os.Stderr, "bc: setup:", err)
	}
	fmt.Fprintln(os.Stderr)
}

func editGlobal() error {
	cur, err := globalcfg.Load()
	if err != nil {
		cur = globalcfg.Default()
	}
	cfg, saved, err := configui.RunGlobal(os.Stdin, os.Stderr, cur)
	if err != nil || !saved {
		return err
	}
	if err := globalcfg.Save(cfg); err != nil {
		return err
	}
	fmt.Fprintln(os.Stderr, "guardado en", globalcfg.Path())
	if cfg.Dashboard != cur.Dashboard {
		fmt.Fprintln(os.Stderr, "si el daemon ya corre, reinicialo para aplicar el cambio (ojo: cierra las sesiones abiertas)")
	}
	return nil
}

func setupCmd(args []string) error {
	fs := flag.NewFlagSet("setup", flag.ContinueOnError)
	show := fs.Bool("show", false, "print the global settings")
	defaults := fs.Bool("defaults", false, "write the default settings without asking")
	if err := fs.Parse(args); err != nil {
		return err
	}
	switch {
	case *show:
		cfg, err := globalcfg.Load()
		if err != nil {
			return err
		}
		b, err := yaml.Marshal(cfg)
		if err == nil {
			fmt.Printf("# %s\n%s", globalcfg.Path(), b)
		}
		return err
	case *defaults:
		if err := globalcfg.Save(globalcfg.Default()); err != nil {
			return err
		}
		fmt.Println("saved", globalcfg.Path())
		return nil
	}
	if !configui.Interactive() {
		return fmt.Errorf("bc setup needs a terminal (use --show or --defaults)")
	}
	return editGlobal()
}

func dashboardCmd(args []string) error {
	fs := flag.NewFlagSet("dashboard", flag.ContinueOnError)
	noOpen := fs.Bool("no-open", false, "only print the URL")
	if err := fs.Parse(args); err != nil {
		return err
	}
	cfg, err := globalcfg.Load()
	if err != nil {
		return err
	}
	if !cfg.Dashboard.Enabled {
		return fmt.Errorf("the dashboard is disabled (enable it with bc setup)")
	}
	if err := client.EnsureDaemon(); err != nil {
		return err
	}
	url := cfg.Dashboard.URL()
	fmt.Println(url)
	if *noOpen {
		return nil
	}
	opener := "xdg-open"
	if runtime.GOOS == "darwin" {
		opener = "open"
	}
	return exec.Command(opener, url).Start()
}
