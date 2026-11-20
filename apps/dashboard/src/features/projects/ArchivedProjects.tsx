import { Button } from '@/components/ui/button';
import { displayText } from '@/data/names';
import type { ArchiveEntry } from '@/data/types';

interface Props {
  entries: ArchiveEntry[];
  administrationPending: boolean;
  onRestore?: (entry: ArchiveEntry) => void;
}

export function ArchivedProjects({ entries, administrationPending, onRestore }: Props) {
  const groups = [
    { title: 'Projects', entries: entries.filter(entry => !entry.team_id) },
    { title: 'Teams', entries: entries.filter(entry => entry.team_id) },
  ];

  return (
    <div className="content">
      <div className="page">
        <header className="page-head"><h1>Archived</h1></header>
        {!entries.length && <p className="empty">No archived projects or teams.</p>}
        {groups.filter(group => group.entries.length).map(group => (
          <section key={group.title} className="archive-group" aria-label={`Archived ${group.title.toLowerCase()}`}>
            <h2 className="section-title">{group.title}</h2>
            {group.entries.map(entry => {
              const project = displayText(entry.project_name, 'Unnamed project');
              const label = entry.team_id ? displayText(entry.team_name, 'Unnamed team') : project;
              return (
                <article key={`${entry.project_id}/${entry.team_id ?? ''}`} className="row-card">
                  <div className="row-head">
                    <div className="who"><strong>{label}</strong>{entry.team_id && <span>{project}</span>}</div>
                    {onRestore && <Button variant="secondary" type="button" disabled={administrationPending}
                      aria-label={`Restore ${label}`} onClick={() => onRestore(entry)}>Restore</Button>}
                  </div>
                </article>
              );
            })}
          </section>
        ))}
      </div>
    </div>
  );
}
