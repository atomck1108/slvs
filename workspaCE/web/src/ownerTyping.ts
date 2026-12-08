// Владелец печатает в поле ввода панели: черновик есть или нет, сообщение ушло. Слушают части
// сборки (`ext.ts`) — нативное поле ввода нажатий странице не шлёт.
export type OwnerTyping = { draft: boolean } | { sent: true };

const listeners = new Set<(e: OwnerTyping) => void>();

export const ownerTyping = {
  draft(has: boolean) {
    for (const l of [...listeners]) l({ draft: has });
  },
  sent() {
    for (const l of [...listeners]) l({ sent: true });
  },
  /** Подписка; возвращает отписку. */
  listen(l: (e: OwnerTyping) => void): () => void {
    listeners.add(l);
    return () => listeners.delete(l);
  },
};
