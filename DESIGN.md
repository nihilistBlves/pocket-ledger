# pocket-ledger — Design System

> Frosted glass over a neutral backdrop. White, grey and black do the work; one iOS blue says "here". Serious about numbers, easy on the eyes.

Built from the `apple` reference in the awesome-design-md library (single blue accent, near-black ink, pill actions, 600-weight headings, tight tracking, frosted bars), adapted to a **dense desktop data app**. Deviations from that reference are marked **[adapted]**. It replaces the earlier warm-paper system; the HTML in `design/mocks/` still shows that older look and is kept only as a layout reference.

## 1. Principles

1. **Glass needs something behind it.** Two large neutral orbs sit fixed behind the app. Panels blur them; gaps show them sharp.
2. **One accent.** Blue marks the primary action, the current selection, focus and the key chart line. Nothing else in the chrome is coloured.
3. **Numbers first.** Tabular figures, right alignment, explicit sign. Colour is a second cue, never the only one.
4. **Legible before translucent.** Contrast is measured on glass over the worst part of the backdrop, not on white.
5. **Quiet motion.** 120–150 ms state changes; buttons press to `scale(0.96)`; no decorative animation.

## 2. Colour

Values live in `src/styles/tokens.css`, each declared once with `light-dark()`. The theme follows the OS; `data-theme="light|dark"` on `<html>` forces one (no setting exposes it yet).

| Token | Use |
|---|---|
| `--bg*`, `--orb-*` | Backdrop gradient and orbs. Neutral only |
| `--surface` | Glass panels: cards, sidebar, month selector. Pair with `backdrop-filter: var(--glass-blur)` |
| `--surface-overlay` | Dialogs, nearly opaque. The scrim does the blurring |
| `--surface-head` | Sticky table header |
| `--surface-solid` | Opaque fallback, native option lists, focus-ring gap |
| `--field` | Inputs, selects, secondary buttons (translucent, no blur of their own) |
| `--surface-sunken` / `--surface-selected` | Hover, headers, tracks / blue-tinted selection |
| `--text`, `--text-body`, `--text-muted` | Text. `--text-muted` only on glass, never on the bare backdrop |
| `--accent` | iOS blue `#007aff` / `#0a84ff`. **Graphics only**: bars, rings, lines |
| `--accent-fill` | `#0071e3`, under white text (4.7:1). iOS blue with white is only 4.0:1 |
| `--accent-text` | Blue text and icons on glass |
| `--positive`, `--negative`, `--warning` | Money and status only **[adapted]** |
| `--badge-neutral`, `--badge-strong`, `--badge-accent` | Tag fills |

**Categories [adapted].** `--cat-1…8` are iOS-like hues (orange, red, violet, green, graphite, yellow, turquoise, pink) plus grey. Blue is left out so a category never reads as a selected item. They only fill dots and bars next to a label. Stored tokens (`cat-1`…) keep their hue family from the earlier palette.

**Charts.** Income `--cat-4`, expense `--text`, balance line `--accent`. Every chart ships a visually hidden data table.

## 3. Typography

- **Inter Variable**, latin subset, bundled from `@fontsource-variable/inter` (SF Pro is not licensed for Windows). No remote fonts.
- Weights: 400 body · 500 labels, buttons · 600 headings, key figures. Never 700 or above.

| Role | Size | Weight | Tracking |
|---|---|---|---|
| Page title | 28px | 600 | -0.6px |
| KPI value | 24px | 600 | -0.31px |
| Card title | 17px | 600 | -0.3px |
| Body | 14px | 400 | -0.14px |
| Table row | 13px | 400 | -0.14px |
| Caption, table header | 12px | 500 | 0, sentence case |

## 4. Number, date and text formatting (es-ES)

- Amounts: `1.234,56 €`, always grouped (`useGrouping: 'always'`). True minus sign `−` (U+2212); explicit `+` for income in lists.
- Dates: `dd/MM/yyyy` in tables; `15 nov 2026` in headers; `noviembre 2026` in month pickers.
- Percentages: `23,4 %`, with the space. All strings via `core/strings.ts`.

## 5. Shape, spacing, elevation

- **Radius:** 20px panels and dialogs · 12px inputs, nav items, banners · pill for buttons, search, segmented control, tags.
- **Spacing:** 4, 8, 12, 16, 20, 24, 32. Table row 36px, card padding 20px, section gap 24px. Table edge cells use 20px so they line up with the card title.
- **Elevation:** `--shadow-card` (1px top highlight plus one wide soft shadow), `--shadow-control`, `--shadow-button`, `--shadow-popover`.

## 6. Layout

- Floating sidebar, 232px (200px below 1100px), sticky at 16px from the window edge: name, nav with 16px outline icons, version at the bottom.
- Content up to 1440px wide. Page head: title, then month selector, search and one primary action.

## 7. Components

- **Primary button:** `--accent-fill`, white text, pill. One per view region.
- **Secondary button:** `--field` with `--border-strong`. **Icon button:** 32×32, transparent.
- **Banner:** set `--tone` (`--accent`, `--positive`, `--negative`); fill and border derive from it.
- **Segmented control:** grey track, raised thumb.
- **Table:** sentence-case header, row rules, no vertical lines. Selected row: blue tint plus a 2px bar.
- **Budget bar:** `--accent`; `--warning` near the limit; `--negative` with a label when over.
- **Empty state:** one line of text and one secondary action.

## 8. Accessibility

- Text ≥ 4.5:1 and graphics ≥ 3:1, measured on glass over the darkest (light theme) or lightest (dark theme) orb tone.
- Visible focus ring everywhere; full keyboard navigation; hit targets ≥ 32×32.
- `prefers-reduced-transparency` (Windows "Transparency effects" off) makes panels opaque and hides the orbs.
- `prefers-reduced-motion` removes transitions.

## 9. Pitfalls

- `backdrop-filter` makes an element the containing block for `position: fixed` children. Never put `<app-modal>` inside a `.card`.
- Clip cards with `overflow: clip`, not `hidden`, or sticky table headers stop working.
- No blur inside blur: a nested `backdrop-filter` only sees its parent panel, costs GPU time and adds nothing.
- No second accent colour, no coloured backdrop, no remote fonts, images or scripts (CSP, local-first).

## 10. App icon

A piggy bank seen from the front, with a euro coin dropping into the slot. Symmetrical and centred. The head and ears are translucent glass over a light aqua tile (`#74e6ea` to `#16a9c9`); details are `#0a7c94`. The coin is flat white with a rounded grey euro sign (`#7f98a3`), with equal margins on all four sides. The artwork keeps the same distance to the top and bottom of the tile. The aqua belongs to the icon only: the interface accent stays iOS blue.

- `assets/icon-source.svg` is the master. `assets/icon-source-small.svg` is a simplified drawing (plain coin, larger features, less transparency), used up to 32 px.
- After changing either, run `node scripts/build-icons.mjs`. It writes `src-tauri/icons` and `public/favicon.ico`.
