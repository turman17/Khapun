// Inline SVG icons (16x16, stroked). No emoji, no icon font.

const PATHS = {
  doc: '<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3M5.5 8h5M5.5 10.5h5"/>',
  star: '<path d="M8 1.5l1.9 4 4.4.5-3.3 3 .9 4.3L8 11.1l-3.9 2.2.9-4.3-3.3-3 4.4-.5z"/>',
  lock: '<rect x="3.5" y="7" width="9" height="6.5" rx="1"/><path d="M5.5 7V5a2.5 2.5 0 015 0v2"/>',
  eye: '<path d="M1.5 8s2.5-4.5 6.5-4.5S14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="2"/>',
  back: '<path d="M10 2.5L4.5 8l5.5 5.5"/>',
  chevronDown: '<path d="M4 6l4 4 4-4"/>',
  list: '<path d="M5.5 4h8M5.5 8h8M5.5 12h8M2.5 4h.01M2.5 8h.01M2.5 12h.01"/>',
  enter: '<path d="M12.5 3.5v5h-9M6 6L3.5 8.5 6 11"/>',
  check: '<path d="M3 8.5l3 3 7-7"/>',
  separator: '<path d="M3 5.5h10M3 10.5h6"/>',
  search: '<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5l3.5 3.5"/>',
  clipboard: '<rect x="3" y="2.5" width="10" height="12" rx="1.5"/><path d="M6 2.5h4v2H6zM5.5 8h5M5.5 10.5h3.5"/>',
  link: '<path d="M6.5 9.5l3-3"/><path d="M7 4.5l1-1a2.5 2.5 0 013.5 3.5l-1 1"/><path d="M9 11.5l-1 1a2.5 2.5 0 01-3.5-3.5l1-1"/>',
  file: '<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3"/>',
  image: '<rect x="2.5" y="3" width="11" height="10" rx="1"/><circle cx="6" cy="6.5" r="1.3"/><path d="M3.5 11.5l3-3 2.5 2.5 2-2 2 2"/>',
} as const;

export type IconName = keyof typeof PATHS;

export function svg(name: IconName): string {
  return `<svg class="svg" viewBox="0 0 16 16" aria-hidden="true">${PATHS[name]}</svg>`;
}
