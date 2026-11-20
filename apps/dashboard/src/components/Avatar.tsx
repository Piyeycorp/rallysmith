import { hue, initials } from '@/data/model';
import { useName } from '@/hooks/useName';

export function Avatar({ id, large }: { id: string; large?: boolean }) {
  const name = useName()(id);
  const emoji = name.match(/^\p{Extended_Pictographic}\uFE0F?/u)?.[0];
  return <span className={large ? 'avatar lg' : 'avatar'} data-hue={hue(id)} aria-hidden="true">{emoji ?? initials(name)}</span>;
}
