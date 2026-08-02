import { useEffect, useState } from 'react';
import { API_BASE } from '../api';

interface DeckPickerProps {
  label: string;
  value: string;
  onChange: (deck: string) => void;
}

/**
 * Choose one of the server's decks by name.
 *
 * The list comes from the server rather than being hardcoded here, so dropping
 * a text file of card names into `decks/` is all it takes to make a new deck
 * playable — the server resolves the names against the card database.
 */
export const DeckPicker = ({ label, value, onChange }: DeckPickerProps) => {
  const [decks, setDecks] = useState<string[]>([]);

  useEffect(() => {
    fetch(`${API_BASE}/api/decks`)
      .then(res => res.json())
      .then(data => setDecks(data.decks ?? []))
      .catch(() => setDecks([]));
  }, []);

  return (
    <label style={{ display: 'flex', gap: '6px', alignItems: 'center' }}>
      {label}
      <select value={value} onChange={event => onChange(event.target.value)}>
        <option value="">Random</option>
        {decks.map(deck => (
          <option key={deck} value={deck}>
            {deck}
          </option>
        ))}
      </select>
    </label>
  );
};
