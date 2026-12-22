import { Component, type ReactNode } from "react";
import { Button, EmptyState } from "../ui";

// SectionBoundary keeps an error while drawing one section inside it, so the
// rest of the dashboard keeps working.
export class SectionBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state = { error: null as Error | null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <EmptyState tone="error" compact title="This section could not be shown" description={this.state.error.message}
        actions={<Button size="sm" onClick={() => this.setState({ error: null })}>Try again</Button>} />
    );
  }
}
