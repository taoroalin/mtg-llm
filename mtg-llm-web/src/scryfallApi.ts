// Card data and art, served by our own backend out of the Scryfall bulk
// download rather than fetched from api.scryfall.com per card per render.
//
// The direct-to-Scryfall path is kept as a fallback for two reasons: a
// developer who has not run `python scryfall.py download` still gets a working
// UI, and a card the local index is missing (a brand new set, say) still shows
// up. Whichever path answers, the result is memoized for the session.

import { API_BASE } from './api';
import taoPreferredArtPrintings from './tao_preferred_art_printings.json';

type PreferredArtPrinting = {
  set: string;
  number: string;
};

type PreferredArtPrintings = {
  [cardName: string]: PreferredArtPrinting[];
};

const taoPreferredArtPrintingsTyped: PreferredArtPrintings = taoPreferredArtPrintings;

export type ImageSize = 'small' | 'normal' | 'large' | 'png' | 'art_crop';

export interface CardInfo {
  name: string;
  manaCost?: string;
  manaValue?: number;
  colors?: string[];
  types?: string[];
  subtypes?: string[];
  supertypes?: string[];
  power?: string | number;
  toughness?: string | number;
  loyalty?: string | number;
  text?: string;
  layout?: string;
  set?: string;
  number?: string;
  image_uris?: Partial<Record<ImageSize, string>>;
}

export interface Printing {
  set: string;
  set_name: string;
  number: string;
  artist: string;
  full_art: boolean;
  lang: string;
  price: number | null;
  image: string;
  image_small?: string;
}

export function createCache<T extends (...args: any[]) => any>(fn: T) {
  const cache = new Map<string, Promise<Awaited<ReturnType<T>>>>();
  return (...args: Parameters<T>): Promise<Awaited<ReturnType<T>>> => {
    const key = JSON.stringify(args);
    // The promise, not the resolved value, is cached: a board with four copies
    // of a card mounts four components in the same tick, and caching after the
    // await would let all four issue their own request.
    if (!cache.has(key)) {
      cache.set(
        key,
        (async () => fn(...args))().catch((error) => {
          cache.delete(key);
          throw error;
        }),
      );
    }
    return cache.get(key)!;
  };
}

/** Split and transform cards are named "Fire // Ice"; players say "Fire". */
function frontFace(cardName: string): string {
  return cardName.split('//')[0].trim();
}

// --------------------------------------------------------------------------
// card data
// --------------------------------------------------------------------------

async function getCardByNameUncached(cardName: string): Promise<CardInfo> {
  const local = await fetch(`${API_BASE}/api/cards/${encodeURIComponent(cardName)}`);
  if (local.ok) {
    return (await local.json()) as CardInfo;
  }

  const response = await fetch(
    `https://api.scryfall.com/cards/named?exact=${encodeURIComponent(frontFace(cardName))}`,
  );
  if (!response.ok) {
    throw new Error(`No card named ${cardName}`);
  }
  const card = await response.json();
  return {
    name: card.name,
    manaCost: card.mana_cost,
    manaValue: card.cmc,
    types: (card.type_line ?? '').split('—')[0].trim().split(' '),
    text: card.oracle_text,
    image_uris: card.image_uris,
  };
}
export const getCardByName = createCache(getCardByNameUncached);

/** Look several cards up in one request. Used when a whole board arrives. */
export async function getCards(names: string[]): Promise<Record<string, CardInfo>> {
  const response = await fetch(`${API_BASE}/api/cards`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ names }),
  });
  if (!response.ok) {
    return {};
  }
  const { cards } = await response.json();
  return cards as Record<string, CardInfo>;
}

// --------------------------------------------------------------------------
// images
// --------------------------------------------------------------------------

/**
 * URL for a card's art.
 *
 * Points at our server, which caches the bytes on disk and sends them with a
 * long max-age — so this is a plain `<img src>` with no fetch, no await and no
 * request to Scryfall after the first time anyone has seen the card.
 */
export function cardImageUrl(
  cardName: string,
  size: ImageSize = 'normal',
  printing?: PreferredArtPrinting,
): string {
  const params = new URLSearchParams({ size });
  if (printing) {
    params.set('printing', `${printing.set}/${printing.number}`);
  }
  return `${API_BASE}/api/cards/${encodeURIComponent(cardName)}/image?${params}`;
}

interface PrintingsResult {
  printings: Printing[];
  /** True when our server answered, which is also when it can serve the art. */
  local: boolean;
}

async function getPrintingsUncached(cardName: string): Promise<PrintingsResult> {
  const local = await fetch(
    `${API_BASE}/api/cards/${encodeURIComponent(cardName)}/printings`,
  );
  if (local.ok) {
    const { printings } = await local.json();
    if (printings.length > 0) {
      return { printings: printings as Printing[], local: true };
    }
  }

  // The printings dump is optional locally, so fall back to Scryfall's search.
  // Basic lands need the separate full-art query: the plain search returns none
  // of their full-art printings.
  const name = frontFace(cardName);
  const [fullartResponse, normalResponse] = await Promise.all([
    fetch(
      `https://api.scryfall.com/cards/search?q=!"${encodeURIComponent(name)}"+include:extras+is:fullart&unique=art&order=usd&dir=desc`,
    ),
    fetch(
      `https://api.scryfall.com/cards/search?q=!"${encodeURIComponent(name)}"+include:extras&unique=art&order=usd&dir=desc`,
    ),
  ]);
  const [fullartData, normalData] = await Promise.all([
    fullartResponse.json(),
    normalResponse.json(),
  ]);
  const data =
    fullartResponse.status === 404 || !fullartData.data?.length
      ? normalData.data ?? []
      : fullartData.data;

  const printings = data
    .map((card: any) => ({
      set: card.set,
      set_name: card.set_name,
      number: card.collector_number,
      artist: card.artist,
      full_art: card.full_art,
      lang: card.lang,
      price: card.prices?.usd ? Number(card.prices.usd) : null,
      image: card.image_uris?.normal,
      image_small: card.image_uris?.small,
      flavor_name: card.flavor_name,
    }))
    .filter((p: any) => !p.flavor_name && p.image);
  return { printings, local: false };
}
const getPrintings = createCache(getPrintingsUncached);

export async function getAllPrintsByName(cardName: string): Promise<Printing[]> {
  return (await getPrintings(cardName)).printings;
}

const PREFERRED_ARTISTS = [
  'Richard Kane Ferguson',
  'Kev Walker',
  'Johannes Voss',
  'Chris Rahn',
  'Raymond Swanland',
  'Magali Villeneuve',
  'Volkan Baga',
  'Ron Spencer',
  'Wayne Reynolds',
  'Mark Tedin',
  'Christopher Rush',
  'Terese Nielsen',
  'Rebecca Guay',
  'Seb McKinnon',
];

export function sortPrintingsByTaoPreference(printings: Printing[]): Printing[] {
  const score = (printing: Printing) =>
    PREFERRED_ARTISTS.indexOf(printing.artist) +
    (printing.full_art ? 20 : 0) +
    (printing.lang === 'en' ? 20 : 0) +
    (printing.price ?? 0);

  return [...printings].sort((a, b) => score(b) - score(a));
}

async function getPreferredPrintingUncached(cardName: string): Promise<string> {
  const pinned = taoPreferredArtPrintingsTyped[cardName]?.[0];
  if (pinned) {
    return cardImageUrl(cardName, 'normal', pinned);
  }

  const { printings, local } = await getPrintings(cardName);
  const best = sortPrintingsByTaoPreference(printings)[0];
  if (!best) {
    return cardImageUrl(cardName, 'normal');
  }
  // Only our server can serve a specific printing, and only when it has the
  // printings index. When the list came from Scryfall, so must the image —
  // otherwise asking our server for that art would quietly return a different
  // printing than the one we just chose.
  return local
    ? cardImageUrl(cardName, 'normal', { set: best.set, number: best.number })
    : best.image;
}
export const getPreferredPrinting = createCache(getPreferredPrintingUncached);
