/** The shown page's title, focused so a screen reader says where the pick went. */
export function focusPageTitle() {
  const title = document.querySelector<HTMLElement>('[data-testid="page"] h1');
  if (!title) return;
  title.tabIndex = -1;
  title.focus();
}
