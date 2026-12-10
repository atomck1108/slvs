/** Plural message: ru needs one/few/many, en — one/other; `{n}` is the number. */
export interface Plural {
  one: string;
  few?: string;
  many?: string;
  other?: string;
}

export type Msg = string | Plural;

/**
 * Dictionary of one area: `en` must have exactly the keys of `ru` (TypeScript checks it).
 * Keys are prefixed with the area name (`board.title`) so that areas never clash.
 */
export function dict<const R extends Record<string, Msg>>(ru: R, en: { [K in keyof R]: Msg }): { ru: R; en: { [K in keyof R]: Msg } } {
  return { ru, en };
}
