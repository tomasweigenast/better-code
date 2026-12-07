package globalcfg

import "testing"

func TestDefaultsWhenMissing(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	t.Setenv("BC_DASHBOARD_PORT", "")
	if Exists() {
		t.Fatal("should not exist")
	}
	cfg, err := Load()
	if err != nil || cfg != Default() {
		t.Fatalf("%+v %v", cfg, err)
	}
}

func TestRoundTripAndEnv(t *testing.T) {
	t.Setenv("BC_HOME", t.TempDir())
	t.Setenv("BC_DASHBOARD_PORT", "")
	want := Config{Dashboard: Dashboard{Enabled: false, Port: 9000, Bind: "127.0.0.1"}}
	if err := Save(want); err != nil {
		t.Fatal(err)
	}
	got, err := Load()
	if err != nil || got != want || !Exists() {
		t.Fatalf("%+v %v", got, err)
	}
	t.Setenv("BC_DASHBOARD_PORT", "8123")
	if got, err := Load(); err != nil || got.Dashboard.Port != 8123 {
		t.Fatalf("%+v %v", got, err)
	}
	t.Setenv("BC_DASHBOARD_PORT", "x")
	if _, err := Load(); err == nil {
		t.Fatal("want error")
	}
}

func TestValidate(t *testing.T) {
	c := Default()
	c.Dashboard.Port = 70000
	if c.Validate() == nil {
		t.Fatal("port out of range")
	}
	if _, err := Parse([]byte("dashboard:\n  nope: 1\n")); err == nil {
		t.Fatal("unknown key")
	}
	if c, err := Parse([]byte("dashboard:\n  port: 8080\n")); err != nil || !c.Dashboard.Enabled || c.Dashboard.Port != 8080 {
		t.Fatalf("%+v %v", c, err)
	}
}

func TestURL(t *testing.T) {
	if u := Default().Dashboard.URL(); u != "http://localhost:7777/" {
		t.Fatal(u)
	}
}

func TestTelemetryDefaultOnAndDisable(t *testing.T) {
	if !Default().Telemetry {
		t.Fatal("telemetry should default on")
	}
	cfg, err := Parse([]byte("telemetry: false\n"))
	if err != nil || cfg.Telemetry {
		t.Fatalf("%v %+v", err, cfg)
	}
	cfg, err = Parse([]byte("editor: zed\n"))
	if err != nil || !cfg.Telemetry {
		t.Fatalf("%v %+v", err, cfg)
	}
}
