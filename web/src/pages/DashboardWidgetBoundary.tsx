// Unit 6: error boundary so one broken widget (or preview) cannot take down the whole page.
// (Error boundaries must be class components.)
import { Component, type ErrorInfo, type ReactNode } from 'react';

interface State {
  error?: string;
  key: string;
}

/** Shows the error in place of the widget; resets when `resetKey` (e.g. the serialised def) changes. */
export default class WidgetBoundary extends Component<{ resetKey: string; children: ReactNode }, State> {
  state: State = { key: this.props.resetKey };

  static getDerivedStateFromError(e: unknown): Partial<State> {
    return { error: e instanceof Error ? e.message : String(e) };
  }

  static getDerivedStateFromProps(p: { resetKey: string }, s: State): Partial<State> | null {
    return p.resetKey !== s.key ? { error: undefined, key: p.resetKey } : null;
  }

  componentDidCatch(e: unknown, info: ErrorInfo) {
    console.error('widget crashed', e, info.componentStack);
  }

  render() {
    return this.state.error ? <div className="hs-state error">Widget error: {this.state.error}</div> : this.props.children;
  }
}
