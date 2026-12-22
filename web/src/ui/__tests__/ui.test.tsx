import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { Badge, Button, Dialog, EmptyState, Field, Textarea, cx } from "../index";

describe("cx", () => {
  it("joins truthy class names and drops the rest", () => {
    expect(cx("a", false, null, undefined, "b")).toBe("a b");
    expect(cx(false, "")).toBe("");
  });
});

describe("Button", () => {
  it("maps variant and size onto the existing .btn classes", () => {
    const html = renderToStaticMarkup(<Button variant="primary" size="sm">Run</Button>);
    expect(html).toContain('class="btn primary sm"');
    expect(html).toContain('type="button"');
  });

  it("disables and marks busy", () => {
    const html = renderToStaticMarkup(<Button busy>Save</Button>);
    expect(html).toContain("disabled");
    expect(html).toContain('aria-busy="true"');
  });
});

describe("Badge", () => {
  it("uses the console state class names", () => {
    expect(renderToStaticMarkup(<Badge tone="working">Working</Badge>)).toContain('class="badge s-working"');
    expect(renderToStaticMarkup(<Badge tone="warn">x</Badge>)).toContain('class="badge warn"');
  });
});

describe("Field", () => {
  it("points the label at the control and the hint at describedby", () => {
    const html = renderToStaticMarkup(
      <Field label="Name" hint="Shown in the sidebar" id="name">
        {(p) => <Textarea id={p.id} aria-describedby={p.describedBy} />}
      </Field>,
    );
    expect(html).toContain('for="name"');
    expect(html).toContain('id="name-hint"');
    expect(html).toContain('aria-describedby="name-hint"');
  });

  it("shows the error as an alert and marks the field invalid", () => {
    const html = renderToStaticMarkup(<Field label="Port" error="Out of range">{() => null}</Field>);
    expect(html).toContain('role="alert"');
    expect(html).toContain("ui-field invalid");
  });
});

describe("EmptyState", () => {
  it("renders the error tone as an alert", () => {
    const html = renderToStaticMarkup(<EmptyState tone="error" title="Can't reach the daemon" />);
    expect(html).toContain('role="alert"');
    expect(html).toContain("Can&#x27;t reach the daemon");
  });
});

describe("Dialog", () => {
  it("renders nothing while closed", () => {
    const html = renderToStaticMarkup(<Dialog open={false} onOpenChange={() => {}} title="Hidden">body</Dialog>);
    expect(html).toBe("");
  });
});
