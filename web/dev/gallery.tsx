// Dev-only gallery of every ui component in its states. Not part of the app
// bundle: open /dev/gallery.html on the dev server (?theme=light or dark).
import { useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import "@fontsource/jetbrains-mono/400.css";
import "../src/styles/index.css";
import {
  Badge, Button, Card, Checkbox, ChipList, Dialog, EmptyState, Field, IconButton, Input, KeyValueRows,
  Menu, OrderedChecklist, RadioGroup, Section, Select, StatusLine, Switch, Tabs, Textarea, Tooltip,
  type SelectOption,
} from "../src/ui";
import "./gallery.css";
import { Bell, Pencil, Play, Plus, Settings, Trash2 } from "lucide-react";

const theme = new URLSearchParams(location.search).get("theme");
if (theme === "light" || theme === "dark") document.documentElement.dataset.theme = theme;

const LONG = "Anthropic Claude Opus with extended reasoning, a very long label that must truncate";
const modelOptions: SelectOption<string>[] = [
  { value: "", label: "Default (from the backend)" },
  { value: "opus", label: "Opus", group: "Claude" },
  { value: "sonnet", label: "Sonnet", group: "Claude" },
  { value: "haiku", label: "Haiku", group: "Claude" },
  { value: "long", label: LONG, group: "Claude" },
  { value: "gemini", label: "Gemini 2.5 Pro", group: "Other" },
  { value: "retired", label: "Retired model", disabled: true, group: "Other" },
];

function Demo({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="gal-block">
      <h2 className="gal-title">{title}</h2>
      <div className="gal-row">{children}</div>
    </section>
  );
}

function Gallery() {
  const [sel, setSel] = useState("");
  const [sel2, setSel2] = useState("long");
  const [check, setCheck] = useState(true);
  const [checkMixed, setCheckMixed] = useState<boolean | "indeterminate">("indeterminate");
  const [on, setOn] = useState(false);
  const [radio, setRadio] = useState("ip");
  const [tab, setTab] = useState("runs");
  const [dialog, setDialog] = useState(false);
  const [order, setOrder] = useState(["review", "tests"]);
  const [chips, setChips] = useState(["go test ./...", "make lint"]);
  const [kv, setKv] = useState<Record<string, string>>({ ANTHROPIC_LOG: "info" });
  const [text, setText] = useState("");

  return (
    <main className="gal">
      <header className="gal-head">
        <h1>ui gallery</h1>
        <p className="muted">Every component in its states. Theme: <a href="?theme=light">light</a> · <a href="?theme=dark">dark</a> · <a href="?">system</a></p>
      </header>

      <Demo title="Button">
        <Button>Default</Button>
        <Button variant="primary">Primary</Button>
        <Button variant="ok">Ok</Button>
        <Button variant="danger">Danger</Button>
        <Button variant="ghost">Ghost</Button>
        <Button variant="danger-ghost">Danger ghost</Button>
        <Button size="sm">Small</Button>
        <Button size="sm" variant="primary" icon={<Play size={13} aria-hidden />}>Run</Button>
        <Button disabled>Disabled</Button>
        <Button busy>Busy</Button>
        <Button block>Block</Button>
      </Demo>

      <Demo title="IconButton">
        <IconButton label="Settings" icon={<Settings size={16} aria-hidden />} />
        <IconButton label="Edit" size="sm" icon={<Pencil size={13} aria-hidden />} />
        <IconButton label="Notifications" active icon={<Bell size={16} aria-hidden />} />
        <IconButton label="Delete" danger icon={<Trash2 size={16} aria-hidden />} />
        <IconButton label="Disabled" disabled icon={<Plus size={16} aria-hidden />} />
      </Demo>

      <Demo title="Badge">
        <Badge>Accent</Badge>
        <Badge tone="neutral">Neutral</Badge>
        <Badge tone="warn">Command not found</Badge>
        <Badge tone="working">Working</Badge>
        <Badge tone="waiting">Needs approval</Badge>
        <Badge tone="failed">Failed</Badge>
        <Badge tone="done">Done</Badge>
      </Demo>

      <Demo title="Select (short, long, grouped, empty value, disabled option, invalid)">
        <div className="gal-col"><Field label="Model">{(p) => (
          <Select id={p.id} value={sel} onChange={setSel} options={modelOptions} />
        )}</Field></div>
        <div className="gal-col narrow"><Field label="Long label, narrow trigger">{(p) => (
          <Select id={p.id} value={sel2} onChange={setSel2} options={modelOptions} />
        )}</Field></div>
        <div className="gal-col"><Field label="Invalid" error="Pick a model">{(p) => (
          <Select id={p.id} value="" onChange={() => {}} invalid options={modelOptions} />
        )}</Field></div>
        <div className="gal-col"><Field label="Small, block">{(p) => (
          <Select id={p.id} size="sm" block value="opus" onChange={() => {}} options={modelOptions} />
        )}</Field></div>
        <div className="gal-col"><Field label="Disabled">{(p) => (
          <Select id={p.id} disabled value="opus" onChange={() => {}} options={modelOptions} />
        )}</Field></div>
      </Demo>

      <Demo title="Input, Textarea">
        <div className="gal-col"><Field label="Name" hint="Shown in the sidebar">{(p) => <Input id={p.id} aria-describedby={p.describedBy} placeholder="backend-refactor" />}</Field></div>
        <div className="gal-col"><Field label="Path" hint="Absolute path">{(p) => <Input id={p.id} aria-describedby={p.describedBy} mono defaultValue="/work/better-code" />}</Field></div>
        <div className="gal-col"><Field label="Port" error="Must be between 1 and 65535">{(p) => <Input id={p.id} aria-describedby={p.describedBy} type="number" defaultValue={70000} />}</Field></div>
        <div className="gal-col"><Field label="Disabled">{(p) => <Input id={p.id} aria-describedby={p.describedBy} disabled defaultValue="read only" />}</Field></div>
        <div className="gal-col wide"><Field label="Prompt">{(p) => <Textarea id={p.id} aria-describedby={p.describedBy} mono rows={3} value={text} onChange={(e) => setText(e.target.value)} placeholder="Ctrl+Enter sends" />}</Field></div>
      </Demo>

      <Demo title="Checkbox, Switch">
        <Checkbox checked={check} onCheckedChange={setCheck} label="Read guard" description="Block reads of large files without a range" />
        <Checkbox checked={false} onCheckedChange={() => {}} label="Unchecked" />
        <Checkbox checked={checkMixed} onCheckedChange={setCheckMixed} label="Indeterminate" />
        <Checkbox checked disabled onCheckedChange={() => {}} label="Disabled" />
        <Checkbox checked={check} onCheckedChange={setCheck} aria-label="Bare box" />
        <Switch checked={on} onCheckedChange={setOn} label="Telemetry" description="Sends counts to the local collector" />
        <Switch checked disabled onCheckedChange={() => {}} label="Disabled switch" />
      </Demo>

      <Demo title="RadioGroup (list, grid)">
        <div className="gal-col wide">
          <RadioGroup aria-label="Stall policy" value={radio} onChange={setRadio} options={[
            { value: "ip", label: "Per IP", help: "Simplest; shared NATs share a limit" },
            { value: "key", label: "Per API key", help: "Recommended for multi-user setups" },
            { value: "off", label: "Off", help: "No limit", disabled: true },
          ]} />
        </div>
        <div className="gal-col wide">
          <RadioGroup aria-label="Layout" layout="grid" value={radio} onChange={setRadio} options={[
            { value: "ip", label: "Per IP" }, { value: "key", label: "Per key" }, { value: "both", label: "Both" },
          ]} />
        </div>
      </Demo>

      <Demo title="Field, Section, StatusLine">
        <div className="gal-col wide"><Section title="Concurrency" help="How many stages run at the same time in one plan.">
          <Field label="Max parallel" hint="1 to 20" inline>{(p) => <Input id={p.id} aria-describedby={p.describedBy} type="number" defaultValue={3} />}</Field>
        </Section></div>
        <div className="gal-col"><StatusLine status={{ ok: true, text: "Saved" }} /><StatusLine status={{ ok: false, text: "HTTP 500: daemon busy" }} /></div>
      </Demo>

      <Demo title="Tabs">
        <div className="gal-col wide">
          <Tabs aria-label="Demo tabs" value={tab} onChange={setTab} items={[
            { value: "runs", label: "Runs", count: 3 }, { value: "prompts", label: "Prompts" }, { value: "backends", label: "Backends", count: 0 }, { value: "off", label: "Disabled", disabled: true },
          ]} />
        </div>
      </Demo>

      <Demo title="Dialog, Menu, Tooltip">
        <Button onClick={() => setDialog(true)}>Open dialog</Button>
        <Dialog open={dialog} onOpenChange={setDialog} title="Discard changes?" description="The stage keeps its previous settings."
          footer={<><Button onClick={() => setDialog(false)}>Cancel</Button><Button variant="danger" onClick={() => setDialog(false)}>Discard</Button></>}>
          <p>Changes that were not applied are lost.</p>
        </Dialog>
        <Menu label="Stage actions" trigger={<Button>Actions</Button>} items={[
          { kind: "label", label: "This stage" },
          { label: "Retry", icon: <Play size={13} aria-hidden />, onSelect: () => {}, shortcut: "R" },
          { label: "Edit steps", icon: <Pencil size={13} aria-hidden />, onSelect: () => {} },
          { kind: "separator" },
          { label: "Cancel", danger: true, icon: <Trash2 size={13} aria-hidden />, onSelect: () => {} },
          { label: "Unavailable", disabled: true, onSelect: () => {} },
        ]} />
        <Tooltip content="Opens the stage console"><IconButton label="Console" icon={<Play size={16} aria-hidden />} /></Tooltip>
      </Demo>

      <Demo title="Card">
        <div className="gal-col wide"><Card title="Stage panel" actions={<Badge tone="waiting">Needs approval</Badge>}>
          <p className="muted">Card body. Titles, actions and content are optional.</p>
        </Card></div>
        <div className="gal-col wide"><Card dense title="Dense list">
          <p className="muted">Dense padding for lists.</p>
        </Card></div>
      </Demo>

      <Demo title="EmptyState">
        <div className="gal-col wide"><EmptyState title="No agents running" description="Start one here, or run bc run in a repository." actions={<Button variant="primary">Start a session</Button>} /></div>
        <div className="gal-col wide"><EmptyState compact title="No memories yet" description="Nothing has been saved for this project." /></div>
        <div className="gal-col wide"><EmptyState tone="error" title="Can't reach the daemon" description="fetch failed. Start it with bc daemon." /></div>
      </Demo>

      <Demo title="Lists: ChipList, OrderedChecklist, KeyValueRows">
        <div className="gal-col wide"><ChipList label="Checks" value={chips} onChange={setChips} placeholder="command" inserts={[{ value: "make test", help: "Run the Makefile test target" }]} /></div>
        <div className="gal-col wide"><OrderedChecklist value={order} onChange={setOrder} options={[
          { value: "review", label: "Review", help: "Second opinion on the diff" },
          { value: "tests", label: "Tests", help: "Run the project's tests" },
          { value: "lint", label: "Lint" },
        ]} /></div>
        <div className="gal-col wide"><KeyValueRows value={kv} onChange={setKv} keyLabel="Variable" valueLabel="Value" keyPlaceholder="NAME" valuePlaceholder="value" /></div>
      </Demo>
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<Gallery />);
