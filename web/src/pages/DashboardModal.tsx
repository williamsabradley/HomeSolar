// Unit 6: minimal modal dialog (overlay, Escape to close, title bar, scrolling body, footer).
import { type ReactNode, useEffect } from 'react';

export function DashboardModal({ title, onClose, footer, wide, children }: { title: ReactNode; onClose: () => void; footer?: ReactNode; wide?: boolean; children: ReactNode }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);
  return (
    <div className="hs-modal-back" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`hs-modal${wide ? ' wide' : ''}`} role="dialog" aria-modal="true">
        <div className="hs-modal-head">
          <h2>{title}</h2>
          <button className="link" onClick={onClose} aria-label="Close">
            ✕
          </button>
        </div>
        <div className="hs-modal-body">{children}</div>
        {footer && <div className="hs-modal-foot">{footer}</div>}
      </div>
    </div>
  );
}
