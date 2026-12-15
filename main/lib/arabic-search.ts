/**
 * Shared Arabic-aware search normalization for the product catalog.
 * Mirrors `normalizeSearchText` in frontend/src/lib/search-normalize.ts and
 * `normalize_arabic` in crates/orderix-core/src/search.rs — keep all three in sync.
 */

const TASHKEEL = /[\u064B-\u0652\u0670]/g;
const TATWEEL = /\u0640/g;

export function normalizeSearchText(value: string | null | undefined): string {
  if (!value) return '';
  return value
    .replace(TASHKEEL, '')
    .replace(TATWEEL, '')
    .replace(/[\u0623\u0625\u0622]/g, '\u0627')
    .replace(/\u0629/g, '\u0647')
    .replace(/\u0649/g, '\u064a')
    .replace(/[\u0660-\u0669]/g, (ch) => String(ch.charCodeAt(0) - 0x0660))
    .replace(/[\u06F0-\u06F9]/g, (ch) => String(ch.charCodeAt(0) - 0x06F0))
    .toLowerCase()
    .trim()
    .replace(/\s+/g, ' ');
}

export function matchesNormalizedSearch(
  haystacks: Array<string | null | undefined>,
  normalizedQuery: string,
): boolean {
  if (!normalizedQuery) return true;
  return haystacks.some((h) => h != null && normalizeSearchText(h).includes(normalizedQuery));
}
