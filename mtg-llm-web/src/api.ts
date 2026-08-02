// Where the Python server lives. Overridable so the app can point at a
// deployed backend without a rebuild of every fetch call site.
export const API_BASE =
  process.env.REACT_APP_API_BASE ?? 'http://localhost:8000';

export const WS_BASE = API_BASE.replace(/^http/, 'ws');

export function apiUrl(path: string): string {
  return `${API_BASE}${path}`;
}
