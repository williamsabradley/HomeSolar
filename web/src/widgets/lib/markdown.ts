// Tiny markdown-ish parser for the text widget. Produces a small AST rendered as React elements
// (never raw HTML). Supports # headings, - / * lists, paragraphs, **bold**, *italic*, `code`, [text](http…).

export type Inline =
  | { t: 'text'; v: string }
  | { t: 'b'; v: string }
  | { t: 'i'; v: string }
  | { t: 'code'; v: string }
  | { t: 'a'; v: string; href: string };

export type Block = { t: 'h'; level: 1 | 2 | 3; c: Inline[] } | { t: 'p'; lines: Inline[][] } | { t: 'ul'; items: Inline[][] };

const INLINE_RE = /\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)|\*([^*]+)\*/g;

export function parseInline(s: string): Inline[] {
  const out: Inline[] = [];
  let last = 0;
  for (const m of s.matchAll(INLINE_RE)) {
    const i = m.index ?? 0;
    if (i > last) out.push({ t: 'text', v: s.slice(last, i) });
    if (m[1] !== undefined) out.push({ t: 'b', v: m[1] });
    else if (m[2] !== undefined) out.push({ t: 'code', v: m[2] });
    else if (m[3] !== undefined) out.push({ t: 'a', v: m[3], href: m[4] });
    else out.push({ t: 'i', v: m[5] });
    last = i + m[0].length;
  }
  if (last < s.length) out.push({ t: 'text', v: s.slice(last) });
  return out;
}

export function parseMarkdown(src: string): Block[] {
  const blocks: Block[] = [];
  let para: Inline[][] | null = null;
  let list: Inline[][] | null = null;
  const flush = () => {
    if (para) blocks.push({ t: 'p', lines: para });
    if (list) blocks.push({ t: 'ul', items: list });
    para = null;
    list = null;
  };
  for (const raw of src.replace(/\r\n/g, '\n').split('\n')) {
    const line = raw.trimEnd();
    const h = /^(#{1,3})\s+(.*)$/.exec(line);
    const li = /^\s*[-*]\s+(.*)$/.exec(line);
    if (line.trim() === '') {
      flush();
    } else if (h) {
      flush();
      blocks.push({ t: 'h', level: h[1].length as 1 | 2 | 3, c: parseInline(h[2]) });
    } else if (li) {
      if (para) flush();
      (list ??= []).push(parseInline(li[1]));
    } else {
      if (list) flush();
      (para ??= []).push(parseInline(line));
    }
  }
  flush();
  return blocks;
}
