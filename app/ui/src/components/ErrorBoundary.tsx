import { Component, type ErrorInfo, type ReactNode } from "react";
import { ErrorPanel } from "./states/AppStates";

interface ErrorBoundaryProps {
  children: ReactNode;
  context: string;
  /**
   * What to show if the subtree crashes. "none" (the default) hides a non-critical extra;
   * "panel" says something went wrong here and offers Try again, for whole pages.
   */
  fallback?: "none" | "panel";
  /** More ways forward on the panel, beside Try again (first run: start over, skip). */
  actions?: ReactNode;
  /** When it changes, a crashed subtree renders again; a healthy one is left alone. */
  resetKey?: unknown;
}

interface ErrorBoundaryState {
  failed: boolean;
}

/** Prevents a UI subtree from blanking the entire app. */
export class ErrorBoundary extends Component<
  ErrorBoundaryProps,
  ErrorBoundaryState
> {
  state: ErrorBoundaryState = { failed: false };

  static getDerivedStateFromError(): ErrorBoundaryState {
    return { failed: true };
  }

  componentDidCatch(error: Error, info: ErrorInfo): void {
    console.error(
      `Error rendering ${this.props.context}:`,
      error,
      info.componentStack,
    );
  }

  // Only a crash that was already showing: one that this very change caused isn't tried twice.
  componentDidUpdate(prev: ErrorBoundaryProps, was: ErrorBoundaryState): void {
    if (was.failed && this.state.failed && prev.resetKey !== this.props.resetKey) {
      this.retry();
    }
  }

  retry = () => this.setState({ failed: false });

  render(): ReactNode {
    if (!this.state.failed) return this.props.children;
    return this.props.fallback === "panel" ? (
      <ErrorPanel onRetry={this.retry} extra={this.props.actions} />
    ) : null;
  }
}

/**
 * The main window's page. Another section starts fresh. Asking for the shown one again (sidebar,
 * tray, a notice) renders it again only if it had crashed (vb-clapp-L1): remounting a healthy page
 * dropped the job a notice's click had just opened, and the page's own state.
 */
export const PageBoundary = ({
  section,
  ask,
  children,
}: {
  section: string;
  /** Changes with every ask for a section. */
  ask: string;
  children: ReactNode;
}) => (
  <ErrorBoundary
    key={section}
    resetKey={ask}
    context={`Settings: ${section}`}
    fallback="panel"
  >
    {children}
  </ErrorBoundary>
);
