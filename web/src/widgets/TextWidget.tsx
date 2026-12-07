import { Fragment, useMemo, type CSSProperties } from 'react';
import type { WidgetEditorProps, WidgetProps } from './registry';
import { parseMarkdown, type Inline } from './lib/markdown';
import { optStr } from './lib/options';
import { Editor, SelectOpt, TextOpt } from './lib/editors';

function Inlines({ items }: { items: Inline[] }) {
  return (
    <>
      {items.map((x, i) => {
        switch (x.t) {
          case 'b':
            return <strong key={i}>{x.v}</strong>;
          case 'i':
            return <em key={i}>{x.v}</em>;
          case 'code':
            return <code key={i}>{x.v}</code>;
          case 'a':
            return (
              <a key={i} href={x.href} target="_blank" rel="noreferrer noopener">
                {x.v}
              </a>
            );
          default:
            return <Fragment key={i}>{x.v}</Fragment>;
        }
      })}
    </>
  );
}

/** Static note / heading for dashboards (no tags). options.text is markdown-ish, or plain text. */
export default function TextWidget({ def }: WidgetProps) {
  const o = def.options;
  const text = optStr(o, 'text', '');
  const format = optStr(o, 'format', 'markdown');
  const style: CSSProperties = {
    textAlign: optStr(o, 'align', 'left') as CSSProperties['textAlign'],
    fontSize: { small: '0.85rem', normal: '1rem', large: '1.35rem', huge: '2rem' }[optStr(o, 'size', 'normal')] ?? '1rem',
    color: optStr(o, 'color', '') || undefined,
  };
  const blocks = useMemo(() => (format === 'markdown' ? parseMarkdown(text) : []), [text, format]);
  if (!text) return <div className="hs-text muted">Empty note: edit the widget to add text.</div>;
  if (format !== 'markdown') {
    return (
      <div className="hs-text" style={{ ...style, whiteSpace: 'pre-wrap' }}>
        {text}
      </div>
    );
  }
  return (
    <div className="hs-text" style={style}>
      {blocks.map((b, i) => {
        if (b.t === 'h') {
          const H = (`h${b.level}` as 'h1' | 'h2' | 'h3');
          return (
            <H key={i}>
              <Inlines items={b.c} />
            </H>
          );
        }
        if (b.t === 'ul')
          return (
            <ul key={i}>
              {b.items.map((it, j) => (
                <li key={j}>
                  <Inlines items={it} />
                </li>
              ))}
            </ul>
          );
        return (
          <p key={i}>
            {b.lines.map((l, j) => (
              <Fragment key={j}>
                {j > 0 && <br />}
                <Inlines items={l} />
              </Fragment>
            ))}
          </p>
        );
      })}
    </div>
  );
}

export function TextEditor(p: WidgetEditorProps) {
  return (
    <Editor>
      <TextOpt {...p} k="text" label="Text (# heading, - list, **bold**, *italic*, `code`, [link](https://…))" multiline />
      <SelectOpt {...p} k="format" label="Format" dflt="markdown" choices={[['markdown', 'Markdown-ish'], ['plain', 'Plain text']]} />
      <SelectOpt {...p} k="size" label="Size" dflt="normal" choices={[['small', 'Small'], ['normal', 'Normal'], ['large', 'Large'], ['huge', 'Huge']]} />
      <SelectOpt {...p} k="align" label="Align" dflt="left" choices={[['left', 'Left'], ['center', 'Center'], ['right', 'Right']]} />
      <TextOpt {...p} k="color" label="Color" placeholder="e.g. var(--solar) or #f5b301" />
    </Editor>
  );
}
