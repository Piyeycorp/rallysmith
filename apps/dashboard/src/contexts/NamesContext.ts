import { createContext } from 'react';

/** Authorized workspace references mapped to names and titles. */
export const NamesContext = createContext<Map<string, string>>(new Map());
