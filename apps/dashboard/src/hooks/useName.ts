import { useContext } from 'react';
import { NamesContext } from '@/contexts/NamesContext';

/** A participant's display name, with a readable unavailable-name fallback. */
export function useName() {
  const names = useContext(NamesContext);
  return (id: string) => names.get(id) || 'Unknown member';
}
