import { useContext } from 'react';
import { NamesContext } from '@/contexts/NamesContext';
import { displayText } from '@/data/names';

export function useText() {
  const names = useContext(NamesContext);
  return (value: string | null | undefined, fallback?: string) => displayText(value, fallback, names);
}
