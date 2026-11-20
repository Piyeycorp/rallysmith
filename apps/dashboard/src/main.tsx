import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { readEmbedded, readSession } from './data/api';
import { normalize } from './data/model';
import type { Workspace } from './data/types';
import { App } from './App';
import './index.css';

function ErrorPage({ message }: { message: string }) {
  return (
    <main className="error-page" role="alert">
      <h1>Snapshot unavailable</h1>
      <p>{message}</p>
    </main>
  );
}

async function start() {
  const root = createRoot(document.getElementById('root')!);
  const session = readSession();
  let raw: unknown = null;
  let previewMessageBodies: ReadonlyMap<string, string> | undefined;
  try { raw = readEmbedded('snapshot'); } catch { /* invalid JSON is reported below */ }
  if (import.meta.env.DEV && raw === null && !session) {
    const { fixture, messageBodies } = await import('./fixtures/workspace.fixture');
    raw = fixture;
    previewMessageBodies = messageBodies;
  }
  let data: Workspace;
  try {
    data = normalize(raw, session);
  } catch {
    root.render(<ErrorPage message="This snapshot could not be loaded. Regenerate it from the local mailer." />);
    return;
  }
  root.render(<StrictMode><App initial={data} session={session} previewMessageBodies={previewMessageBodies} /></StrictMode>);
}

void start();
