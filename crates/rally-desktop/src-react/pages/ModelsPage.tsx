import { Link } from "@tanstack/react-router";

import { Badge, EmptyState, Page } from "../components/ui";
import { listModels, listProviders } from "../lib/api";
import { useRemote } from "../lib/hooks";

export default function ModelsPage() {
  const { data: models, loading } = useRemote(listModels, [], []);
  const { data: providers } = useRemote(listProviders, [], []);

  return (
    <Page
      eyebrow="Catalog"
      title="Models"
      description="Models available from the configured providers."
      actions={<Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Providers</Link>}
    >
      {loading && models.length === 0 ? (
        <p className="py-10 text-center text-sm text-muted">Loading models…</p>
      ) : models.length === 0 ? (
        <EmptyState
          icon="cube"
          title="No models available"
          description="Add a provider to see its models here."
          action={<Link to="/settings/$section" params={{ section: "providers" }} className="text-sm text-accent hover:underline">Add provider</Link>}
        />
      ) : (
        <div className="mx-auto max-w-4xl overflow-hidden rounded-lg border border-border">
          <table className="w-full text-left text-sm">
            <thead className="bg-surface text-muted">
              <tr>
                <th className="px-3 py-2 font-medium">Model</th>
                <th className="px-3 py-2 font-medium">ID</th>
                <th className="px-3 py-2 font-medium">Provider</th>
                <th className="px-3 py-2 font-medium">Context</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-border">
              {models.map((model) => (
                <tr key={model.id} className="hover:bg-surface">
                  <td className="px-3 py-2 text-foreground">{model.name ?? model.id}</td>
                  <td className="px-3 py-2 font-mono text-11 text-muted">{model.modelID ?? model.id}</td>
                  <td className="px-3 py-2 text-muted">{model.providerID}</td>
                  <td className="px-3 py-2 text-muted">{model.limit?.context ?? model.contextLength ?? "—"}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <p className="border-t border-border bg-surface px-3 py-2 text-11 text-muted">
            {providers.length} provider{providers.length === 1 ? "" : "s"} configured. <Badge tone="muted">live</Badge>
          </p>
        </div>
      )}
    </Page>
  );
}
