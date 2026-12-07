import type { CSSProperties, ReactNode } from 'react';
import './widgets.css';

export interface WidgetFrameProps {
  title?: ReactNode;
  /** Buttons or badges shown on the right of the title bar (e.g. edit / remove). */
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
  style?: CSSProperties;
  /** Hide the title bar entirely (e.g. for text widgets used as headings). */
  bare?: boolean;
}

/** Card with a title bar and a body that fills the remaining height; dashboards wrap widgets in it. */
export default function WidgetFrame({ title, actions, children, className, style, bare }: WidgetFrameProps) {
  return (
    <div className={`hs-frame${className ? ` ${className}` : ''}`} style={style}>
      {!bare && (title || actions) && (
        <div className="hs-frame-head">
          <div className="hs-frame-title">{title}</div>
          {actions && <div className="hs-frame-actions">{actions}</div>}
        </div>
      )}
      <div className="hs-frame-body">{children}</div>
    </div>
  );
}
