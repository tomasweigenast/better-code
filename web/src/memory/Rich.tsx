import type { ReactNode } from "react";

// Rich shows memory text written by agents. It is never HTML: the text is
// split into blocks and inline spans, and every piece is a React text node,
// so markup in the memory shows as typed. Supported: paragraphs, headings,
// bullet and numbered lists, quotes, fenced code, `code`, **bold**, *italic*.

export type Block =
  | { kind: "p"; text: string }
  | { kind: "h"; level: number; text: string }
  | { kind: "ul" | "ol"; items: string[] }
  | { kind: "quote"; text: string }
  | { kind: "code"; text: string };

export function parseBlocks(src: string): Block[] {
  const lines = src.replace(/\r\n?/g, "\n").split("\n");
  const out: Block[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length) out.push({ kind: "p", text: para.join(" ") });
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*```/.test(line)) {
      flush();
      const body: string[] = [];
      i++;
      while (i < lines.length && !/^\s*```/.test(lines[i])) body.push(lines[i++]);
      out.push({ kind: "code", text: body.join("\n") });
      continue;
    }
    if (!line.trim()) {
      flush();
      continue;
    }
    const h = /^(#{1,4})\s+(.*)$/.exec(line);
    if (h) {
      flush();
      out.push({ kind: "h", level: h[1].length, text: h[2].trim() });
      continue;
    }
    if (/^\s*>\s?/.test(line)) {
      flush();
      out.push({ kind: "quote", text: line.replace(/^\s*>\s?/, "") });
      continue;
    }
    const ul = /^\s*[-*+]\s+(.*)$/.exec(line);
    const ol = /^\s*\d+[.)]\s+(.*)$/.exec(line);
    if (ul || ol) {
      flush();
      const kind = ul ? "ul" : "ol";
      const items: string[] = [];
      let j = i;
      for (; j < lines.length; j++) {
        const m = kind === "ul" ? /^\s*[-*+]\s+(.*)$/.exec(lines[j]) : /^\s*\d+[.)]\s+(.*)$/.exec(lines[j]);
        if (!m) break;
        items.push(m[1]);
      }
      i = j - 1;
      out.push({ kind, items });
      continue;
    }
    para.push(line.trim());
  }
  flush();
  return out;
}

// inline turns one line into spans: `code`, **bold**, *italic*.
export function inline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const re = /`([^`]+)`|\*\*([^*]+)\*\*|\*([^*\s][^*]*)\*/g;
  let last = 0;
  let m: RegExpExecArray | null;
  let k = 0;
  while ((m = re.exec(text))) {
    if (m.index > last) nodes.push(text.slice(last, m.index));
    if (m[1] !== undefined) nodes.push(<code key={k++}>{m[1]}</code>);
    else if (m[2] !== undefined) nodes.push(<strong key={k++}>{m[2]}</strong>);
    else nodes.push(<em key={k++}>{m[3]}</em>);
    last = m.index + m[0].length;
  }
  if (last < text.length) nodes.push(text.slice(last));
  return nodes;
}

export function Rich({ text, className }: { text: string; className?: string }) {
  const blocks = parseBlocks(text);
  return (
    <div className={`rich ${className ?? ""}`}>
      {blocks.map((b, i) => {
        switch (b.kind) {
          case "p": return <p key={i}>{inline(b.text)}</p>;
          case "h": {
            const Tag = b.level <= 2 ? "h4" : "h5";
            return <Tag key={i}>{inline(b.text)}</Tag>;
          }
          case "quote": return <blockquote key={i}>{inline(b.text)}</blockquote>;
          case "code": return <pre key={i}><code>{b.text}</code></pre>;
          case "ul": return <ul key={i}>{b.items.map((t, j) => <li key={j}>{inline(t)}</li>)}</ul>;
          case "ol": return <ol key={i}>{b.items.map((t, j) => <li key={j}>{inline(t)}</li>)}</ol>;
        }
      })}
    </div>
  );
}
